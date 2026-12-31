import { tx } from '@/i18n/core';
// The DNS page's settings and the UCI changes that make them: what dnsmasq
// and dnsproxy forward to, the devices' DNS server, the redirects that
// catch devices with their own DNS, and the rule that blocks their own DNS
// over TLS and QUIC.
import { z } from 'zod';
import { ipToInt, isIpv6 } from '@/lib/api/network';
import { formErrors } from '@/lib/form/errors';
import type { Change, Section } from '@/lib/api/uci';
import {
  addressListError,
  ipv4Error,
  isIpv4,
  leadingZerosError,
  looksLikeIpv4,
  withoutLeadingZeros,
  writeWithoutZeros,
} from '@/lib/schemas';
import { type DeviceDns, deviceDnsChanges, validateDeviceDns } from './device-dns';
import { addBlockDot, addIntercept, BLOCK_DOT, type InterceptZone, interceptSection } from './intercept';
import { isProviderId, protoOf, type ProviderId } from './providers';
import { exceptionEntries, parseExceptions } from './rebind';
import {
  type BackupUse,
  MAX_SERVERS,
  type Pair,
  plainServers,
  type ProxyServers,
  proxyServers,
  type ServerPick,
  serverOf,
  TIMEOUT_S,
} from './upstreams';

/** How lookups are sent: 'static' is plain DNS (the stock firmware's name for it, kept in milkflint.dns.mode). */
export type Mode = 'auto' | 'static' | 'encrypted';

/** Where dnsproxy listens for dnsmasq (the stock firmware's port). */
const PROXY = '127.0.0.1#5453';

/** dnsproxy's cache size when reusing expired answers, in bytes (its default, 64 KB, holds only a few hundred names). */
const CACHE_BYTES = '4194304';

/** How many answers dnsmasq keeps unless told otherwise on this page. */
export const DEFAULT_CACHE_SIZE = '1000';

/** UCI identifiers shared by the record editor and its help text. */
export const localNameSection = { config: 'dhcp', type: 'domain' } as const;
const MAX_CACHE_SIZE = 100_000;

/** The record types in dnsmasq's cache_rr list, whose entries may be comma lists. */
export const cacheRrTypes = (values: readonly string[]): string[] => values.flatMap((v) => v.split(',')).filter((t) => t !== '');
export const isHttpsRr = (type: string): boolean => type.toLowerCase() === 'https' || type === '65';

const dnsRecordFields = z.object({
  key: z.string(),
  section: z.union([z.string(), z.undefined()]),
  name: z.string(),
  ip: z.string(),
});

export type DnsRecord = z.infer<typeof dnsRecordFields>;

const providerOrCustom = z.custom<ProviderId | 'custom'>((v) => v === 'custom' || (typeof v === 'string' && isProviderId(v)));

/** A server after the first: a provider's (by name) or a custom address, keyed for the page's list. */
const otherFields = z.object({
  key: z.string(),
  provider: providerOrCustom,
  server: z.string(),
  custom: z.string(),
});
export type OtherServer = z.infer<typeof otherFields>;

const dnsFields = z.object({
  mode: z.enum(['auto', 'static', 'encrypted']),
  provider: providerOrCustom,
  server: z.string(),
  proto: z.enum(['doh', 'doh3', 'dot', 'doq']),
  custom: z.string(),
  /** One server, or several and how they're used (milkflint.dns.backup 'none', else backup_use). */
  pair: z.enum(['one', 'parallel', 'fallback']),
  /**
   * The servers after the first, up to MAX_SERVERS in all: other providers',
   * or custom (milkflint.dns.backup… for the second, milkflint.dns.more for
   * the rest). While there's one server, the first is a suggestion.
   */
  others: z.array(otherFields),
  /** Whether the router caches at all: off is dnsmasq's size 0, and no dnsproxy cache. */
  cacheOn: z.boolean(),
  /** dnsmasq's cache, in answers; empty for the default. */
  cacheSize: z.string(),
  /** Whether dnsmasq keeps HTTPS records too (cache_rr). */
  cacheHttps: z.boolean(),
  /** Expired answers given out at once and refreshed behind: dnsproxy's optimistic cache for encrypted DNS, dnsmasq's use_stale_cache otherwise. */
  quick: z.boolean(),
  /** how long after expiring an answer may still be given out, in hours (optimistic_max_age; use_stale_cache is in seconds) */
  keepHours: z.string(),
  intercept: z.boolean(),
  /** Devices' DNS over TLS and QUIC (port 853) to the internet is refused (the firewall rule milkflint_dns_block_dot). */
  blockDot: z.boolean(),
  rebind: z.boolean(),
  /** The domains rebinding protection leaves alone, with commas between them. */
  rebindExceptions: z.string(),
  domain: z.string(),
  records: z.array(dnsRecordFields),
  /** The DNS server the home network's devices are told to use. */
  devices: z.object({ own: z.boolean(), ipv4: z.string(), ipv6: z.string() }) satisfies z.ZodType<DeviceDns>,
});

export type DnsForm = z.infer<typeof dnsFields>;

/** The form's top-level fields, for setting several at once. */
export const dnsFormKeys = dnsFields.keyof().options;

export interface DnsData {
  form: DnsForm;
  dnsmasq: string | undefined;
  servers: string[];
  /** What dnsmasq's cache_rr holds now: any others, set in LuCI, are kept. */
  cacheRr: string[];
  /** The exceptions in force, dnsmasq's rebind_domain list: entries made by Tailscale or by hand are kept. */
  rebindDomains: string[];
  /** rebind_domain written as an option, not a list, which the router ignores: only new exceptions replace it. */
  rebindUnused: string | undefined;
  managed: string[];
  hasMilkflintDns: boolean;
  hasProxyCache: boolean;
  /** Whether dnsmasq has use_stale_cache now, so turning it off knows to take it out. */
  hasStaleCache: boolean;
  /** The intercept redirects there are (any zone's), and whether each is on. */
  intercepts: { section: string; enabled: boolean }[];
  /** Where the switch catches devices: the home network and each guest network's zone. */
  interceptZones: InterceptZone[];
  /** The rule blocking devices' own DNS over TLS and QUIC, if there is one: whether it's on, and the zone it blocks into. */
  blockDotRule: { enabled: boolean; dest: string | undefined } | undefined;
  /** The internet zone's name: 'wan', unless renamed (the zone holding wan or wan6). */
  wanZone: string;
  proxyInstalled: boolean;
  proxyEnabled: boolean;
  /** The home network's DHCP section, where the devices' DNS server is set. */
  lanDhcp: Section | undefined;
  routerIp: string;
  prefix: number;
}

export const mainPick = (f: DnsForm): ServerPick => ({ provider: f.provider, server: f.server, custom: f.custom });

/** The servers after the first that lookups go to: none with one server. */
export const otherPicks = (f: DnsForm): ServerPick[] =>
  f.pair === 'one' ? [] : f.others.map(({ provider, server, custom }) => ({ provider, server, custom }));

/** Every server lookups go to, the main one first. */
export const serverPicks = (f: DnsForm): ServerPick[] => [mainPick(f), ...otherPicks(f)];

/** A server for milkflint.dns.more: "quad9|Recommended", "custom|https://dns.example/dns-query". */
export const encodeServer = (p: ServerPick): string =>
  `${p.provider}|${p.provider === 'custom' ? p.custom.trim() : (serverOf(p)?.name ?? p.server)}`;

/** One of milkflint.dns.more's servers; undefined when it isn't one (a provider this firmware doesn't know). */
export function decodeServer(v: string): ServerPick | undefined {
  const i = v.indexOf('|');
  if (i < 0) return undefined;
  const provider = v.slice(0, i);
  const rest = v.slice(i + 1);
  if (provider === 'custom') return { provider, server: '', custom: rest };
  return isProviderId(provider) ? { provider, server: rest, custom: '' } : undefined;
}

export const backupUseOf = (pair: Pair): BackupUse => (pair === 'fallback' ? 'fallback' : 'parallel');

export const splitList = (v: string): string[] => v.split(/[\s,]+/).filter((s) => s !== '');
/**
 * An encrypted DNS address with something after its scheme (dnsproxy won't
 * start on a bare "https://"); a host written as an IPv4 address has no
 * leading zeros, as dnsproxy would look 192.0.2.053 up as a name.
 */
export const isEncryptedUrl = (v: string): boolean => {
  const t = v.trim();
  if (protoOf(t) === undefined || !/^[a-z0-9]+:\/\/[^\s/?#]+/i.test(t) || /\s/.test(t)) return false;
  const host = urlAddress(t);
  return host === undefined || !looksLikeIpv4(host) || isIpv4(host);
};
/** A plain DNS server's address as dnsmasq takes it. */
export const isAddress = (v: string): boolean => isIpv4(v) || isIpv6(v);

/** A server typed with leading zeros (192.0.2.053, tls://192.0.2.053): how to write it; undefined for anything else. */
export function serverZerosError(mode: Mode, v: string): string | undefined {
  const t = v.trim();
  if (mode !== 'encrypted') return leadingZerosError(t);
  const host = urlAddress(t);
  const plain = host === undefined ? undefined : withoutLeadingZeros(host);
  if (host === undefined || plain === undefined) return undefined;
  const fixed = t.replace(host, plain);
  return isEncryptedUrl(fixed) ? writeWithoutZeros(fixed) : undefined;
}

/** A custom server's problem as typed: plain, a list of addresses; encrypted, one address. */
function customError(mode: 'static' | 'encrypted', v: string): string | undefined {
  if (mode === 'encrypted') return isEncryptedUrl(v) ? undefined : (serverZerosError(mode, v) ?? encryptedUrlText());
  const ips = splitList(v);
  return ips.length === 0 ? addressListText() : addressListError(ips, isAddress, addressListText());
}

/** A private address: on your own network (RFC 1918, link-local, unique-local IPv6). */
function isPrivate(ip: string): boolean {
  const n = ipToInt(ip);
  if (n !== undefined) {
    const a = Math.floor(n / 2 ** 24);
    const b = Math.floor(n / 2 ** 16) % 256;
    return a === 10 || (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168) || (a === 169 && b === 254);
  }
  return isIpv6(ip) && /^(f[cd]|fe[89ab])/i.test(ip);
}

/** An encrypted address's host when it's written as an address: tls://192.168.1.53:853, https://[fd00::53]/dns-query. */
function urlAddress(url: string): string | undefined {
  const m = /^[a-z0-9]+:\/\/(?:\[([^\]]+)\]|([^/:?#\s]+))/i.exec(url.trim());
  return m?.[1] ?? m?.[2];
}

/**
 * The servers the router asks that are on your own network (a Pi-hole, an
 * Unbound box): blocking port 853 would block that server's own encrypted
 * lookups, and so everyone's.
 */
export function localServers(f: DnsForm): string[] {
  if (f.mode === 'auto') return [];
  const addresses =
    f.mode === 'static'
      ? plan(f).dnsmasq
      : serverPicks(f).flatMap((p) => {
          const a = p.provider === 'custom' ? urlAddress(p.custom) : undefined;
          return a === undefined ? [] : [a];
        });
  return [...new Set(addresses.filter(isPrivate))];
}

/** Whether devices' own DNS over TLS and QUIC is blocked: switched on, and no DNS server of the network's own would be caught too. */
export const blockDotOn = (f: DnsForm): boolean => f.blockDot && !f.devices.own && localServers(f).length === 0;

/** What dnsmasq forwards to (plain: the servers; encrypted: dnsproxy), and what dnsproxy uses. */
export function plan(f: DnsForm): { dnsmasq: string[]; proxy: ProxyServers | undefined } {
  if (f.mode === 'static') return { dnsmasq: plainServers(serverPicks(f)), proxy: undefined };
  if (f.mode === 'encrypted') return { dnsmasq: [PROXY], proxy: proxyServers(serverPicks(f), f.proto, backupUseOf(f.pair)) };
  return { dnsmasq: [], proxy: undefined };
}

const NAME = /^(?=.{1,253}$)([A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?)(\.[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?)*$/;

type FormErrors = Partial<
  Record<'custom' | 'others' | 'rebindExceptions' | 'domain' | 'cacheSize' | 'ownIpv4' | 'ownIpv6', string>
>;

const addressListText = (): string => tx('dns', 'validate.addressList');
const encryptedUrlText = (): string => tx('dns', 'model.anAddressStartingHttpsH3TlsQuic');

/** The form's checks against the settings as loaded (the router's address and network, for your own DNS server). */
export function dnsFormSchema(data: DnsData): z.ZodType<DnsForm, DnsForm> {
  return dnsFields.superRefine((f, ctx) => {
    const issue = (path: (string | number)[], message: string): void => {
      ctx.addIssue({ code: 'custom', path, message });
    };
    const own = validateDeviceDns(f.devices, data.routerIp, data.prefix);
    if (own.ipv4 !== undefined) issue(['devices', 'ipv4'], own.ipv4);
    if (own.ipv6 !== undefined) issue(['devices', 'ipv6'], own.ipv6);
    if (f.mode !== 'auto') {
      const mode = f.mode;
      const custom = f.provider === 'custom' ? customError(mode, f.custom) : undefined;
      if (custom !== undefined) issue(['custom'], custom);
      if (f.pair !== 'one') {
        if (f.others.length + 1 > MAX_SERVERS)
          issue(['others'], tx('dns', 'model.upToServers', { MAX_SERVERS: String(MAX_SERVERS) }));
        // each provider once, each custom address once
        const providersSeen: string[] = f.provider === 'custom' ? [] : [f.provider];
        const customsSeen = f.provider === 'custom' ? [splitList(f.custom).join(',')] : [];
        f.others.forEach((o, i) => {
          if (o.provider === 'custom') {
            const same = splitList(o.custom).join(',');
            const bad = customError(mode, o.custom);
            if (bad !== undefined) issue(['others', i], bad);
            else if (customsSeen.includes(same)) issue(['others', i], tx('dns', 'model.thisServerIsInTheListAlready'));
            customsSeen.push(same);
          } else {
            if (providersSeen.includes(o.provider)) issue(['others', i], tx('dns', 'validate.sameProvider'));
            providersSeen.push(o.provider);
          }
        });
      }
    }
    if (f.rebind) {
      const { bad } = parseExceptions(f.rebindExceptions);
      if (bad.length > 0) issue(['rebindExceptions'], tx('dns', 'validate.rebindExceptions', { value: bad.join(', ') }));
    }
    if (!NAME.test(f.domain)) issue(['domain'], tx('dns', 'model.enterALocalDomainEGLan'));
    if (
      f.cacheOn &&
      f.cacheSize !== '' &&
      (!/^\d+$/.test(f.cacheSize) || Number(f.cacheSize) < 1 || Number(f.cacheSize) > MAX_CACHE_SIZE)
    ) {
      issue(
        ['cacheSize'],
        tx('dns', 'model.aWholeNumberFrom1ToOr', { MAX_CACHE_SIZE: String(MAX_CACHE_SIZE), DEFAULT_CACHE_SIZE }),
      );
    }
    f.records.forEach((r, i) => {
      if (!NAME.test(r.name)) issue(['records', i], tx('dns', 'validate.recordName'));
      else {
        const bad = ipv4Error(r.ip, tx('dns', 'validate.recordIp'));
        if (bad !== undefined) issue(['records', i], bad);
      }
    });
  });
}

/** The schema's verdict as the page shows it: the form's fields by name, each server after the first and each custom name by its key. */
export function dnsErrors(
  f: DnsForm,
  data: DnsData,
): { form: FormErrors; others: Record<string, string>; records: Record<string, string> } {
  const e = formErrors(dnsFormSchema(data), f);
  const form: FormErrors = {};
  for (const key of ['custom', 'others', 'rebindExceptions', 'domain', 'cacheSize'] as const) {
    const message = e[key];
    if (message !== undefined) form[key] = message;
  }
  const own4 = e['devices.ipv4'];
  const own6 = e['devices.ipv6'];
  if (own4 !== undefined) form.ownIpv4 = own4;
  if (own6 !== undefined) form.ownIpv6 = own6;
  const others: Record<string, string> = {};
  f.others.forEach((o, i) => {
    const message = e[`others[${String(i)}]`];
    if (message !== undefined) others[o.key] = message;
  });
  const records: Record<string, string> = {};
  f.records.forEach((r, i) => {
    const message = e[`records[${String(i)}]`];
    if (message !== undefined) records[r.key] = message;
  });
  return { form, others, records };
}

export function toChanges(f: DnsForm, data: DnsData): Change[] {
  const changes: Change[] = [];
  const p = plan(f);
  // the second server where it always was (backup…), the rest in a list
  const [second, ...more] = otherPicks(f);
  const rf = {
    mode: f.mode,
    provider: f.provider,
    server: serverOf(mainPick(f))?.name ?? '',
    proto: f.proto,
    custom: f.custom.trim(),
    backup: second === undefined ? 'none' : second.provider,
    backup_server: second === undefined || second.provider === 'custom' ? '' : (serverOf(second)?.name ?? ''),
    backup_custom: second?.provider === 'custom' ? second.custom.trim() : '',
    backup_use: backupUseOf(f.pair),
    // (an empty list can't be set: rpcd rejects it, so it's unset below)
    ...(more.length > 0 ? { more: more.map(encodeServer) } : {}),
    // the dnsmasq servers this page added, so it can take them out again
    ...(p.dnsmasq.length > 0 ? { managed: p.dnsmasq } : {}),
  };
  changes.push(
    data.hasMilkflintDns
      ? { op: 'set', config: 'milkflint', section: 'dns', values: rf }
      : { op: 'add', config: 'milkflint', type: 'dns', name: 'dns', values: rf },
  );
  const unsetRf = [...(more.length === 0 ? ['more'] : []), ...(p.dnsmasq.length === 0 ? ['managed'] : [])];
  if (unsetRf.length > 0) changes.push({ op: 'unset', config: 'milkflint', section: 'dns', options: unsetRf });

  if (data.dnsmasq !== undefined) {
    const others = data.servers.filter((s) => !data.managed.includes(s));
    const servers = [...others, ...p.dnsmasq];
    // plain DNS with several servers: dnsmasq asks them all at once
    // (allservers) or strictly in order, the backups after the main one (strictorder)
    const two = f.mode === 'static' && f.pair !== 'one';
    const hadTwo = data.form.mode === 'static' && data.form.pair !== 'one';
    const cacheRr = [...data.cacheRr.filter((t) => !isHttpsRr(t)), ...(f.cacheHttps ? ['HTTPS'] : [])];
    // with encrypted DNS, dnsproxy reuses expired answers (below); dnsmasq doing it too would answer from older ones still
    const stale = f.cacheOn && f.quick && f.mode !== 'encrypted';
    // with the protection off they aren't in use, or on the page: they stay as they are
    const exceptions = f.rebind
      ? exceptionEntries({ entries: data.rebindDomains, servers: data.servers }, f.rebindExceptions)
      : data.rebindDomains;
    const newExceptions = exceptions.join('\n') !== data.rebindDomains.join('\n');
    changes.push({
      op: 'set',
      config: 'dhcp',
      section: data.dnsmasq,
      values: {
        rebind_protection: f.rebind ? '1' : '0',
        ...(newExceptions && exceptions.length > 0 ? { rebind_domain: exceptions } : {}),
        domain: f.domain,
        local: `/${f.domain}/`,
        cachesize: !f.cacheOn ? '0' : f.cacheSize === '' ? DEFAULT_CACHE_SIZE : String(Number(f.cacheSize)),
        ...(cacheRr.length > 0 ? { cache_rr: cacheRr } : {}),
        ...(stale ? { use_stale_cache: String(Number(f.keepHours) * 3600) } : {}),
        ...(servers.length > 0 ? { server: servers } : {}),
        ...(f.mode === 'auto' ? {} : { noresolv: '1' }),
        ...(two ? (f.pair === 'parallel' ? { allservers: '1' } : { strictorder: '1' }) : {}),
      },
    });
    const unset = [
      ...(servers.length === 0 ? ['server'] : []),
      ...(newExceptions && exceptions.length === 0 ? ['rebind_domain'] : []),
      ...(cacheRr.length === 0 && data.cacheRr.length > 0 ? ['cache_rr'] : []),
      ...(!stale && data.hasStaleCache ? ['use_stale_cache'] : []),
      ...(f.mode === 'auto' && data.form.mode !== 'auto' ? ['noresolv'] : []),
      ...(two ? [f.pair === 'parallel' ? 'strictorder' : 'allservers'] : hadTwo ? ['allservers', 'strictorder'] : []),
    ];
    if (unset.length > 0) changes.push({ op: 'unset', config: 'dhcp', section: data.dnsmasq, options: unset });
  }

  if (data.proxyInstalled) {
    const proxy = p.proxy;
    if (proxy !== undefined && proxy.upstream.length > 0) {
      changes.push({
        op: 'set',
        config: 'dnsproxy',
        section: 'global',
        values: {
          enabled: '1',
          listen_addr: ['127.0.0.1'],
          listen_port: ['5453'],
          // dnsproxy's default is 10 s: a connection the server dropped held lookups that long
          timeout: `${String(TIMEOUT_S)}s`,
          ...(proxy.mode === undefined ? {} : { upstream_mode: proxy.mode }),
        },
      });
      if (proxy.mode === undefined)
        changes.push({ op: 'unset', config: 'dnsproxy', section: 'global', options: ['upstream_mode'] });
      changes.push({
        op: 'set',
        config: 'dnsproxy',
        section: 'servers',
        values: {
          upstream: proxy.upstream,
          bootstrap: proxy.bootstrap,
          ...(proxy.fallback.length > 0 ? { fallback: proxy.fallback } : {}),
        },
      });
      // a fallback only when the backup is set to be one (any other, say from LuCI, would send lookups elsewhere)
      if (proxy.fallback.length === 0)
        changes.push({ op: 'unset', config: 'dnsproxy', section: 'servers', options: ['fallback'] });
      const quick = f.cacheOn && f.quick;
      const cache = {
        enabled: quick ? '1' : '0',
        cache_optimistic: quick ? '1' : '0',
        ...(quick ? { size: CACHE_BYTES, optimistic_max_age: `${f.keepHours}h` } : {}),
      };
      changes.push(
        data.hasProxyCache
          ? { op: 'set', config: 'dnsproxy', section: 'cache', values: cache }
          : { op: 'add', config: 'dnsproxy', type: 'dnsproxy', name: 'cache', values: cache },
      );
    } else if (data.proxyEnabled) {
      changes.push({ op: 'set', config: 'dnsproxy', section: 'global', values: { enabled: '0' } });
    }
  }

  if (data.lanDhcp !== undefined) changes.push(...deviceDnsChanges(data.lanDhcp['.name'], data.lanDhcp, f.devices));

  // one redirect per zone: the home network's and each guest network's; none
  // while devices use another server, whose own lookups it would catch too
  const wanted = f.intercept && !f.devices.own ? data.interceptZones : [];
  for (const zone of wanted) {
    const s = data.intercepts.find((x) => x.section === interceptSection(zone));
    if (s === undefined) changes.push(addIntercept(zone));
    else if (!s.enabled) changes.push({ op: 'set', config: 'firewall', section: s.section, values: { enabled: '1' } });
  }
  // turned off, or its guest network is gone
  const keep = new Set(wanted.map(interceptSection));
  for (const s of data.intercepts)
    if (!keep.has(s.section)) changes.push({ op: 'delete', config: 'firewall', section: s.section });

  // devices' own DNS over TLS and QUIC refused: off, like the intercept, while
  // devices or the router use a server on the network, whose own encrypted lookups it would block
  const block = blockDotOn(f);
  const rule = data.blockDotRule;
  if (block && rule === undefined) changes.push(addBlockDot(data.wanZone));
  else if (block && (rule?.enabled !== true || rule.dest !== data.wanZone))
    changes.push({ op: 'set', config: 'firewall', section: BLOCK_DOT, values: { enabled: '1', dest: data.wanZone } });
  else if (!block && rule !== undefined) changes.push({ op: 'delete', config: 'firewall', section: BLOCK_DOT });

  const kept = new Set(f.records.flatMap((r) => (r.section === undefined ? [] : [r.section])));
  for (const r of data.form.records)
    if (r.section !== undefined && !kept.has(r.section)) changes.push({ op: 'delete', config: 'dhcp', section: r.section });
  for (const r of f.records) {
    changes.push(
      r.section === undefined
        ? { op: 'add', ...localNameSection, values: { name: r.name, ip: r.ip } }
        : { op: 'set', config: 'dhcp', section: r.section, values: { name: r.name, ip: r.ip } },
    );
  }
  return changes;
}
