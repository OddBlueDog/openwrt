import { tx } from '@/i18n/core';
// Dynamic DNS model: OpenWrt's ddns-scripts service sections (/etc/config/ddns),
// mapped cleanly to five curated providers (deSEC, DuckDNS, Dynu, Cloudflare,
// and Custom / other) while preserving any extra UCI options set in LuCI.
import { z } from 'zod';
import { globalIpv6, ipToInt, type NetworkInterface, wanInterfaces } from '@/lib/api/network';
import { type Mwan3HealthMap, plannedLinks, resolveUplinks, sharesLinks } from '@/lib/api/uplinks';
import { bool, type Change, type Section, str } from '@/lib/api/uci';
import { isPrivateIpv4 } from '@/lib/schemas';
import { isMainLink } from '../multi-wan/link-name';
import { candidates, type Config, label } from '../multi-wan/model';

export const DDNS_PROVIDERS = ['desec', 'duckdns', 'dynu', 'cloudflare', 'custom'] as const;
export type DdnsProvider = (typeof DDNS_PROVIDERS)[number];

export type CustomMode = 'url' | 'service';
export type IpVersion = 'ipv4' | 'ipv6';
export type IpSource = 'network' | 'web';

export interface ProviderMeta {
  id: DdnsProvider;
  label: string;
  hint: string;
  serviceName?: string;
}

export const PROVIDERS: readonly ProviderMeta[] = [
  {
    id: 'desec',
    label: 'deSEC',
    get hint(): string {
      return tx('ddns', 'model.freeDedynIoOrOwnDomain');
    },
    serviceName: 'desec.io',
  },
  {
    id: 'duckdns',
    label: 'DuckDNS',
    get hint(): string {
      return tx('ddns', 'model.freeDuckdnsOrgSubdomain');
    },
    serviceName: 'duckdns.org',
  },
  {
    id: 'dynu',
    label: 'Dynu',
    get hint(): string {
      return tx('ddns', 'model.freeSubdomainOrOwnDomain');
    },
    serviceName: 'dynu.com',
  },
  {
    id: 'cloudflare',
    label: 'Cloudflare',
    get hint(): string {
      return tx('ddns', 'model.ownDomainWithAnAPIToken');
    },
    serviceName: 'cloudflare.com-v4',
  },
  {
    id: 'custom',
    get label(): string {
      return tx('ddns', 'model.customOrOther');
    },
    get hint(): string {
      return tx('ddns', 'model.updateURLOrAnotherOpenWrtProvider');
    },
  },
];

export const SERVICE_NAME_BY_PROVIDER: Readonly<Partial<Record<DdnsProvider, string>>> = {
  desec: 'desec.io',
  duckdns: 'duckdns.org',
  dynu: 'dynu.com',
  cloudflare: 'cloudflare.com-v4',
};

export const CURATED_SERVICE_NAMES = new Set<string>(['desec.io', 'duckdns.org', 'dynu.com', 'cloudflare.com-v4']);

export function providerMeta(id: DdnsProvider): ProviderMeta {
  return (
    PROVIDERS.find((p) => p.id === id) ?? {
      id: 'custom',
      label: tx('ddns', 'model.customOrOther'),
      hint: tx('ddns', 'model.updateURLOrAnotherOpenWrtProvider'),
    }
  );
}

/** One service section from /etc/config/ddns. */
export interface DdnsEntry {
  section: string;
  enabled: boolean;
  provider: DdnsProvider;
  customMode: CustomMode;
  serviceName: string;
  hostname: string;
  duckSubdomain: string;
  cfZone: string;
  cfSubdomain: string;
  /** Non-empty only when an existing Cloudflare section uses a legacy Global API Key email instead of Bearer. */
  cfAuthEmail: string;
  username: string;
  password: string;
  updateUrl: string;
  ipVersion: IpVersion;
  ipSource: IpSource;
  /** the connection whose address it reads, when it doesn't ask the internet */
  interfaceName: string;
  checkMinutes: string;
  forceHours: string;
  useHttps: boolean;
}

/** Live runtime status for one section, from milkflint.ddns status. */
export interface DdnsServiceRuntime {
  running: boolean;
  registered_ip: string | null;
  last_update: number | null;
  last_error: string | null;
}

export interface DdnsStatus {
  installed: boolean;
  now: number;
  running: boolean;
  services: Readonly<Record<string, DdnsServiceRuntime>>;
  available_services: readonly string[];
}

/** The internet connections a hostname's address can come from. */
export interface Connections {
  /** Multi-WAN's links while it's on, else the main connection, as netifd names them */
  links: readonly { name: string; family: IpVersion }[];
  /** the IP versions whose new connections go over several links at once */
  shared: readonly IpVersion[];
}

const NONE: Connections = { links: [], shared: [] };

export function connectionsOf(config: Config | null): Connections {
  if (config === null) return NONE;
  const planned = plannedLinks(config);
  if (planned.length === 0) return { links: candidates(config).filter((l) => isMainLink(l.name)), shared: [] };
  // sort keeps the order of equal ones
  const links = [...planned].sort((x, y) => x.tier - y.tier).map(({ name, family }) => ({ name, family }));
  return { links, shared: (['ipv4', 'ipv6'] as const).filter((family) => sharesLinks(planned, family)) };
}

/** Whether an entry pinned to an interface names one that no longer exists on the router. */
export function isMissingInterface(
  entry: Pick<DdnsEntry, 'ipSource' | 'interfaceName'>,
  knownInterfaces: readonly string[] | undefined,
): boolean {
  if (entry.ipSource !== 'network' || knownInterfaces === undefined || knownInterfaces.length === 0) return false;
  const name = entry.interfaceName.trim();
  if (name === '') return false;
  if (knownInterfaces.includes(name)) return false;
  const stem = name.replace(/_[46]$/, '');
  return !knownInterfaces.includes(stem);
}

/** A connection's name now: another than was saved once it went to or from a modem. */
const linkNow = (
  { ipVersion, interfaceName: name }: Pick<DdnsEntry, 'ipVersion' | 'interfaceName'>,
  { links }: Connections,
): string => links.find((l) => l.family === ipVersion && label(l) === label({ name }))?.name ?? name;

/** The connections a hostname of this IP version can be kept to: the one it has first, then the others. */
export function linkOptions(
  version: IpVersion,
  entry: Pick<DdnsEntry, 'ipVersion' | 'interfaceName'> | undefined,
  connections: Connections,
): [string, ...string[]] {
  const names = connections.links.filter((l) => l.family === version).map((l) => l.name);
  const [first = version === 'ipv6' ? 'wan6' : 'wan', ...rest] = names;
  if (entry?.ipVersion !== version) return [first, ...rest];
  const own = linkNow(entry, connections);
  return [own, ...[first, ...rest].filter((n) => n !== own)];
}

/**
 * Whether asking the internet follows Multi-WAN from one link to the next.
 * Not over IPv6: what the router sends keeps its first link's address, which
 * the next one's provider refuses.
 */
export const followsLinks = (version: IpVersion, { links }: Connections): boolean =>
  version === 'ipv4' && links.filter((l) => l.family === 'ipv4').length > 1;

export type WanReach = 'public' | 'private' | 'cgnat' | 'none';

export interface WanSummary {
  ipv4?: string | undefined;
  ipv6?: string | undefined;
  reach: WanReach;
}

const HOSTNAME_RE = /^(?=.{1,253}$)([a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)(?:\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)+$/i;
const DUCK_SUB_RE = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/i;
const SUBDOMAIN_RE = /^([a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)(?:\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)*$/i;
const SECTION_SAFE_RE = /[^a-z0-9]+/g;

export function isValidHostname(v: string): boolean {
  return HOSTNAME_RE.test(v.trim());
}

/** Normalise DuckDNS input: accepts either "myhome" or "myhome.duckdns.org". */
export function normaliseDuckSubdomain(raw: string): string {
  const s = raw.trim().toLowerCase().replace(/\.+$/, '');
  return s.endsWith('.duckdns.org') ? s.slice(0, -'.duckdns.org'.length) : s;
}

/** Split OpenWrt's Cloudflare domain format ("sub@example.com", "@example.com", or "example.com"). */
export function splitCloudflareDomain(domain: string, lookupHost: string): { zone: string; subdomain: string } {
  const d = domain.trim().toLowerCase();
  if (d.includes('@')) {
    const at = d.indexOf('@');
    return { subdomain: d.slice(0, at), zone: d.slice(at + 1) };
  }
  const host = lookupHost.trim().toLowerCase();
  if (d !== '' && host !== '' && host !== d && host.endsWith(`.${d}`)) {
    return { subdomain: host.slice(0, -(d.length + 1)), zone: d };
  }
  return { subdomain: '', zone: d !== '' ? d : host };
}

/** Convert ddns-scripts check_interval + check_unit to minutes (default 10). */
function readCheckMinutes(s: Section): string {
  const raw = str(s, 'check_interval');
  const n = raw === undefined ? NaN : Number(raw);
  if (!Number.isFinite(n) || n <= 0) return '10';
  const unit = (str(s, 'check_unit') ?? 'minutes').toLowerCase();
  if (unit === 'hours') return String(Math.round(n * 60));
  if (unit === 'days') return String(Math.round(n * 1440));
  if (unit === 'seconds') return String(Math.max(1, Math.round(n / 60)));
  return String(Math.round(n));
}

/** Convert ddns-scripts force_interval + force_unit to hours (default 72). */
function readForceHours(s: Section): string {
  const raw = str(s, 'force_interval');
  const n = raw === undefined ? NaN : Number(raw);
  if (!Number.isFinite(n) || n < 0) return '72';
  if (n === 0) return '0';
  const unit = (str(s, 'force_unit') ?? 'hours').toLowerCase();
  if (unit === 'days') return String(Math.round(n * 24));
  if (unit === 'minutes') return String(Math.max(1, Math.round(n / 60)));
  return String(Math.round(n));
}

function detectProvider(serviceName: string): { provider: DdnsProvider; customMode: CustomMode } {
  const svc = serviceName.trim().toLowerCase();
  if (svc === 'desec.io') return { provider: 'desec', customMode: 'service' };
  if (svc === 'duckdns.org') return { provider: 'duckdns', customMode: 'service' };
  if (svc === 'dynu.com') return { provider: 'dynu', customMode: 'service' };
  if (svc === 'cloudflare.com-v4') return { provider: 'cloudflare', customMode: 'service' };
  if (svc !== '') return { provider: 'custom', customMode: 'service' };
  return { provider: 'custom', customMode: 'url' };
}

export function entryFromSection(s: Section): DdnsEntry {
  const serviceName = str(s, 'service_name') ?? '';
  const updateUrl = str(s, 'update_url') ?? '';
  const { provider, customMode } = detectProvider(serviceName);
  const lookupHost = str(s, 'lookup_host') ?? '';
  const domain = str(s, 'domain') ?? '';
  const username = str(s, 'username') ?? '';
  const password = str(s, 'password') ?? '';
  const useIpv6 = bool(s, 'use_ipv6');
  const ipVersion: IpVersion = useIpv6 ? 'ipv6' : 'ipv4';
  const ipSource: IpSource = str(s, 'ip_source') === 'web' ? 'web' : 'network';
  const defaultIface = useIpv6 ? 'wan6' : 'wan';
  // asking the internet, some set loopback here in LuCI so the updater never stops: that's no connection
  const interfaceName =
    [str(s, 'ip_network'), str(s, 'interface')].find((n) => n !== 'loopback' && n !== undefined) ?? defaultIface;

  const duckSubdomain = provider === 'duckdns' ? normaliseDuckSubdomain(domain !== '' ? domain : lookupHost) : '';
  const cf = provider === 'cloudflare' ? splitCloudflareDomain(domain, lookupHost) : { zone: '', subdomain: '' };
  const cfAuthEmail = provider === 'cloudflare' && username !== '' && username.toLowerCase() !== 'bearer' ? username : '';

  const hostname =
    provider === 'duckdns'
      ? duckSubdomain !== ''
        ? `${duckSubdomain}.duckdns.org`
        : lookupHost
      : provider === 'cloudflare'
        ? cf.zone !== ''
          ? cf.subdomain !== ''
            ? `${cf.subdomain}.${cf.zone}`
            : cf.zone
          : lookupHost
        : lookupHost !== ''
          ? lookupHost
          : domain;

  return {
    section: s['.name'],
    enabled: bool(s, 'enabled'),
    provider,
    customMode,
    serviceName,
    hostname,
    duckSubdomain,
    cfZone: cf.zone,
    cfSubdomain: cf.subdomain,
    cfAuthEmail,
    username: provider === 'cloudflare' ? '' : username,
    password,
    updateUrl,
    ipVersion,
    ipSource,
    interfaceName,
    checkMinutes: readCheckMinutes(s),
    forceHours: readForceHours(s),
    useHttps: bool(s, 'use_https', true),
  };
}

/** All DDNS service entries from /etc/config/ddns, in config order. */
export function entriesFrom(sections: readonly Section[]): DdnsEntry[] {
  return sections.filter((s) => s['.type'] === 'service').map(entryFromSection);
}

export const ddnsFormSchema = z
  .object({
    enabled: z.boolean(),
    provider: z.enum(DDNS_PROVIDERS),
    customMode: z.enum(['url', 'service']),
    serviceName: z.string(),
    hostname: z.string(),
    duckSubdomain: z.string(),
    cfZone: z.string(),
    cfSubdomain: z.string(),
    cfAuthEmail: z.string(),
    username: z.string(),
    password: z.string(),
    updateUrl: z.string(),
    ipVersion: z.enum(['ipv4', 'ipv6']),
    ipSource: z.enum(['network', 'web']),
    interfaceName: z.string(),
    checkMinutes: z.string(),
    forceHours: z.string(),
    useHttps: z.boolean(),
  })
  .superRefine((f, ctx) => {
    const issue = (path: keyof typeof f, message: string): void => {
      ctx.addIssue({ code: 'custom', path: [path], message });
    };

    if (f.provider === 'desec') {
      if (f.hostname.trim() === '') issue('hostname', tx('ddns', 'model.enterYourDeSECHostname'));
      else if (!isValidHostname(f.hostname)) issue('hostname', tx('ddns', 'model.enterAHostnameLikeHomeDedynIo'));
      if (f.password.trim() === '') issue('password', tx('ddns', 'model.enterYourDeSECToken'));
    } else if (f.provider === 'duckdns') {
      const sub = normaliseDuckSubdomain(f.duckSubdomain);
      if (sub === '') issue('duckSubdomain', tx('ddns', 'model.enterYourDuckDNSSubdomain'));
      else if (!DUCK_SUB_RE.test(sub)) issue('duckSubdomain', tx('ddns', 'model.useLettersNumbersAndHyphensOnly'));
      if (f.password.trim() === '') issue('password', tx('ddns', 'model.enterYourDuckDNSToken'));
    } else if (f.provider === 'dynu') {
      if (f.hostname.trim() === '') issue('hostname', tx('ddns', 'model.enterYourDynuHostname'));
      else if (!isValidHostname(f.hostname)) issue('hostname', tx('ddns', 'model.enterAHostnameLikeHomeFreeddnsOrg'));
      if (f.username.trim() === '') issue('username', tx('ddns', 'model.enterYourDynuUsername'));
      if (f.password.trim() === '') issue('password', tx('ddns', 'model.enterYourDynuPassword'));
    } else if (f.provider === 'cloudflare') {
      const zone = f.cfZone.trim().toLowerCase();
      const sub = f.cfSubdomain.trim().toLowerCase();
      if (zone === '') issue('cfZone', tx('ddns', 'model.enterYourCloudflareDomain'));
      else if (!isValidHostname(zone)) issue('cfZone', tx('ddns', 'model.enterADomainLikeExampleCom'));
      if (sub !== '' && !SUBDOMAIN_RE.test(sub)) issue('cfSubdomain', tx('ddns', 'model.useLettersNumbersHyphensAndDotsOnly'));
      if (f.password.trim() === '') issue('password', tx('ddns', 'model.enterYourCloudflareAPIToken'));
    } else {
      if (f.hostname.trim() === '') issue('hostname', tx('ddns', 'model.enterTheHostnameToUpdate'));
      else if (!isValidHostname(f.hostname)) issue('hostname', tx('ddns', 'model.enterAHostnameLikeHomeExampleCom'));
      if (f.customMode === 'url') {
        const u = f.updateUrl.trim();
        if (u === '') issue('updateUrl', tx('ddns', 'model.enterTheProvidersUpdateURL'));
        else if (!/^https?:\/\/\S+$/i.test(u)) issue('updateUrl', tx('ddns', 'model.startWithHttpsOrHttpWithNo'));
      } else if (f.serviceName.trim() === '') {
        issue('serviceName', tx('ddns', 'model.chooseOrEnterAnOpenWrtDDNSProvider'));
      }
    }

    const check = Number(f.checkMinutes.trim());
    // dynamic_dns_updater.sh clamps check_interval below 5 minutes (300 s) to check_interval_min.
    if (!/^\d+$/.test(f.checkMinutes.trim()) || check < 5 || check > 1440) {
      issue('checkMinutes', tx('ddns', 'model.useAWholeNumberFrom5To'));
    }
    const force = Number(f.forceHours.trim());
    // force_interval=0 puts ddns-scripts into one-shot cron mode (exits after 1 run), which procd respawns in a loop.
    if (!/^\d+$/.test(f.forceHours.trim()) || force < 1 || force > 720) {
      issue('forceHours', tx('ddns', 'model.useAWholeNumberFrom1To'));
    }
  });

export type DdnsForm = z.infer<typeof ddnsFormSchema>;

export function emptyForm(provider: DdnsProvider = 'desec', connections: Connections = NONE): DdnsForm {
  const follows = followsLinks('ipv4', connections) && !connections.shared.includes('ipv4');
  return {
    enabled: true,
    provider,
    customMode: 'url',
    serviceName: '',
    hostname: '',
    duckSubdomain: '',
    cfZone: '',
    cfSubdomain: '',
    cfAuthEmail: '',
    username: '',
    password: '',
    updateUrl: '',
    ipVersion: 'ipv4',
    ipSource: follows ? 'web' : 'network',
    interfaceName: linkOptions('ipv4', undefined, connections)[0],
    checkMinutes: '10',
    forceHours: '72',
    useHttps: true,
  };
}

export function formOf(entry: DdnsEntry, connections: Connections = NONE): DdnsForm {
  return {
    enabled: entry.enabled,
    provider: entry.provider,
    customMode: entry.customMode,
    serviceName: entry.serviceName,
    hostname: entry.hostname,
    duckSubdomain: entry.duckSubdomain,
    cfZone: entry.cfZone,
    cfSubdomain: entry.cfSubdomain,
    cfAuthEmail: entry.cfAuthEmail,
    username: entry.username,
    password: entry.password,
    updateUrl: entry.updateUrl,
    ipVersion: entry.ipVersion,
    ipSource: entry.ipSource,
    interfaceName: entry.ipSource === 'network' ? linkNow(entry, connections) : entry.interfaceName,
    checkMinutes: entry.checkMinutes,
    forceHours: entry.forceHours,
    useHttps: entry.useHttps,
  };
}

/** The public FQDN a form will update, for previews and section names. */
export function resolvedHostname(form: DdnsForm): string {
  if (form.provider === 'duckdns') {
    const sub = normaliseDuckSubdomain(form.duckSubdomain);
    return sub === '' ? '' : `${sub}.duckdns.org`;
  }
  if (form.provider === 'cloudflare') {
    const zone = form.cfZone.trim().toLowerCase();
    const sub = form.cfSubdomain.trim().toLowerCase();
    if (zone === '') return '';
    return sub === '' ? zone : `${sub}.${zone}`;
  }
  return form.hostname.trim().toLowerCase();
}

/** Human-readable provider name for tables and cards. */
export function providerLabel(entry: Pick<DdnsEntry, 'provider' | 'customMode' | 'serviceName'>): string {
  if (entry.provider !== 'custom') return providerMeta(entry.provider).label;
  if (entry.customMode === 'service' && entry.serviceName.trim() !== '') return entry.serviceName.trim();
  return tx('ddns', 'ddnsSheet.customURL');
}

/** Generate a readable, valid UCI section name unique within /etc/config/ddns. */
export function newSectionName(form: DdnsForm, existingSections: readonly Section[]): string {
  const taken = new Set(existingSections.map((s) => s['.name']));
  const host = resolvedHostname(form);
  const firstLabel = host.split('.')[0] ?? '';
  const slug = firstLabel
    .toLowerCase()
    .replace(SECTION_SAFE_RE, '_')
    .replace(/^_+|_+$/g, '')
    .slice(0, 18);
  const prefix = form.provider === 'custom' ? 'ddns' : form.provider;
  const v6 = form.ipVersion === 'ipv6' ? '_v6' : '';
  const base = `${prefix}${slug !== '' ? `_${slug}` : ''}${v6}`;
  if (!taken.has(base)) return base;
  for (let i = 2; ; i++) {
    const candidate = `${base}_${String(i)}`;
    if (!taken.has(candidate)) return candidate;
  }
}

/**
 * Where ddns-scripts reads the address (ip_source, ip_network), the interface
 * it starts and stops with, and the one it sends through (bind_network: with
 * none, the one it reads from, or any when it asks the internet). As LuCI set
 * them until one of the page's own choices changes.
 */
function addressOptions(form: DdnsForm, entry: DdnsEntry | undefined): Record<string, string | undefined> {
  if ((['ipVersion', 'ipSource', 'interfaceName'] as const).every((k) => form[k] === entry?.[k])) return {};
  return {
    interface: form.interfaceName,
    ip_source: form.ipSource,
    ip_network: form.ipSource === 'network' ? form.interfaceName : undefined,
    bind_network: undefined,
  };
}

/** Build the desired UCI option map for one ddns service section (undefined means unset). */
function desiredOptions(form: DdnsForm, entry: DdnsEntry | undefined): Record<string, string | undefined> {
  const host = resolvedHostname(form);

  const opts: Record<string, string | undefined> = {
    enabled: form.enabled ? '1' : '0',
    lookup_host: host,
    use_ipv6: form.ipVersion === 'ipv6' ? '1' : '0',
    ...addressOptions(form, entry),
    check_interval: form.checkMinutes.trim(),
    check_unit: 'minutes',
    force_interval: form.forceHours.trim(),
    force_unit: 'hours',
    use_https: form.provider === 'custom' && form.customMode === 'url' ? (form.useHttps ? '1' : '0') : '1',
    service_name: undefined,
    update_url: undefined,
    domain: undefined,
    username: undefined,
    password: undefined,
  };

  if (form.provider === 'desec') {
    opts['service_name'] = 'desec.io';
    opts['domain'] = host;
    opts['username'] = host;
    opts['password'] = form.password.trim();
  } else if (form.provider === 'duckdns') {
    const sub = normaliseDuckSubdomain(form.duckSubdomain);
    opts['service_name'] = 'duckdns.org';
    opts['domain'] = sub;
    opts['password'] = form.password.trim();
  } else if (form.provider === 'dynu') {
    opts['service_name'] = 'dynu.com';
    opts['domain'] = host;
    opts['username'] = form.username.trim();
    opts['password'] = form.password.trim();
  } else if (form.provider === 'cloudflare') {
    const zone = form.cfZone.trim().toLowerCase();
    const sub = form.cfSubdomain.trim().toLowerCase();
    opts['service_name'] = 'cloudflare.com-v4';
    opts['domain'] = sub === '' ? `@${zone}` : `${sub}@${zone}`;
    opts['username'] = form.cfAuthEmail.trim() !== '' ? form.cfAuthEmail.trim() : 'Bearer';
    opts['password'] = form.password.trim();
  } else {
    opts['domain'] = host;
    if (form.customMode === 'url') {
      opts['update_url'] = form.updateUrl.trim();
    } else {
      opts['service_name'] = form.serviceName.trim();
    }
    if (form.username.trim() !== '') opts['username'] = form.username.trim();
    if (form.password.trim() !== '') opts['password'] = form.password.trim();
  }

  return opts;
}

/** Minimal UCI changes to add or update one DDNS service section, preserving unknown options. */
export function toSaveChanges(form: DdnsForm, existing: DdnsEntry | undefined, sections: readonly Section[]): Change[] {
  const existingSection = existing === undefined ? undefined : sections.find((s) => s['.name'] === existing.section);
  const desired = desiredOptions(form, existing);

  if (existingSection === undefined) {
    const name = newSectionName(form, sections);
    const values: Record<string, string> = {};
    for (const [k, v] of Object.entries(desired)) {
      if (v !== undefined) values[k] = v;
    }
    return [{ op: 'add', config: 'ddns', type: 'service', name, values }];
  }

  const values: Record<string, string> = {};
  const unset: string[] = [];
  for (const [k, v] of Object.entries(desired)) {
    if (v === undefined) {
      if (existingSection[k] !== undefined) unset.push(k);
    } else if (str(existingSection, k) !== v) {
      values[k] = v;
    }
  }
  const changes: Change[] = [];
  if (Object.keys(values).length > 0) {
    changes.push({ op: 'set', config: 'ddns', section: existingSection['.name'], values });
  }
  if (unset.length > 0) {
    changes.push({ op: 'unset', config: 'ddns', section: existingSection['.name'], options: unset });
  }
  return changes;
}

export function toToggleChanges(entry: DdnsEntry, enabled: boolean): Change[] {
  return [{ op: 'set', config: 'ddns', section: entry.section, values: { enabled: enabled ? '1' : '0' } }];
}

export function toDeleteChanges(entry: DdnsEntry): Change[] {
  return [{ op: 'delete', config: 'ddns', section: entry.section }];
}

export type EntryTone = 'off' | 'ok' | 'error' | 'waiting' | 'stopped';

export interface EntryState {
  tone: EntryTone;
  label: string;
  ip?: string | undefined;
  ageSeconds?: number | undefined;
  error?: string | undefined;
}

export function entryState(entry: Pick<DdnsEntry, 'section' | 'enabled'>, status: DdnsStatus | undefined): EntryState {
  if (!entry.enabled) return { tone: 'off', label: tx('ddns', 'model.off') };
  const rt = status?.services[entry.section];
  if (rt === undefined) return { tone: 'waiting', label: tx('ddns', 'model.starting') };
  const ip = rt.registered_ip ?? undefined;
  const ageSeconds = rt.last_update !== null && status !== undefined ? Math.max(0, status.now - rt.last_update) : undefined;
  if (rt.last_error !== null && rt.last_error !== '') {
    return { tone: 'error', label: tx('ddns', 'model.error'), ip, ageSeconds, error: rt.last_error };
  }
  if (rt.running && rt.last_update !== null) {
    return { tone: 'ok', label: tx('ddns', 'model.updated'), ip, ageSeconds };
  }
  if (rt.running) {
    return { tone: 'waiting', label: tx('ddns', 'model.updating'), ip };
  }
  if (rt.last_update !== null) {
    return { tone: 'stopped', label: tx('ddns', 'model.stopped'), ip, ageSeconds };
  }
  return { tone: 'stopped', label: tx('ddns', 'model.stopped') };
}

/** Summarise non-default choices tucked under More settings. */
export function moreSettingsSummary(form: DdnsForm): string {
  const parts: string[] = [];
  if (form.ipVersion === 'ipv6') parts.push('IPv6');
  if (form.ipSource === 'web') parts.push(tx('ddns', 'ddnsSheet.askTheInternet'));
  else if (!isMainLink(form.interfaceName) && form.interfaceName !== 'wan6') parts.push(label({ name: form.interfaceName }));
  if (form.checkMinutes.trim() !== '10') parts.push(tx('ddns', 'model.checkEveryMin', { value: form.checkMinutes.trim() }));
  if (form.forceHours.trim() !== '72') {
    parts.push(tx('ddns', 'model.forceEveryH', { value: form.forceHours.trim() }));
  }
  if (form.provider === 'custom' && form.customMode === 'url' && !form.useHttps) parts.push('HTTP');
  return parts.length > 0 ? parts.join(' · ') : tx('ddns', 'model.iPv4InternetPortEvery10Min');
}

function classifyReach(ipv4: string | undefined): WanReach {
  const n = ipv4 === undefined ? undefined : ipToInt(ipv4);
  return n === undefined ? 'none' : isPrivateIpv4(n) ? 'private' : Math.floor(n / 2 ** 22) === 401 ? 'cgnat' : 'public';
}

/**
 * The internet connections' IPv4 and IPv6 now, active primary uplink first
 * (separated by address family), and how reachable that IPv4 address is.
 */
export function wanSummary(
  interfaces: readonly NetworkInterface[],
  { links }: Connections,
  mwan3Config?: Config | null,
  mwan3Health?: Mwan3HealthMap | null,
): WanSummary {
  if (mwan3Config !== undefined) {
    const uplinks = resolveUplinks(interfaces, mwan3Config, mwan3Health);
    const ipv4 = uplinks.primaryV4?.ipv4;
    const ipv6 = uplinks.primaryV6?.ipv6 ?? uplinks.primaryV4?.ipv6;
    return { ipv4, ipv6, reach: classifyReach(ipv4) };
  }
  const v4Order: string[] = [];
  const addV4 = (name: string): void => {
    if (!v4Order.includes(name)) v4Order.push(name);
  };
  for (const l of links) if (l.family === 'ipv4') addV4(l.name);
  addV4('wan');

  const v6Order: string[] = [];
  const addV6 = (name: string): void => {
    if (!v6Order.includes(name)) v6Order.push(name);
  };
  for (const l of links) if (l.family === 'ipv6') addV6(l.name);
  for (const name of v4Order) addV6(name.replace(/_4$/, ''));

  const upV4 = v4Order.flatMap((name) => interfaces.filter((i) => i.up && i.interface === name));
  const upV6 = wanInterfaces(interfaces, v6Order).filter((i) => i.up);
  const ipv4 = upV4.flatMap((i) => i['ipv4-address'] ?? [])[0]?.address;
  const ipv6 = upV6.flatMap((i) => i['ipv6-address'] ?? []).find((a) => globalIpv6([a.address]).length > 0)?.address;
  return { ipv4, ipv6, reach: classifyReach(ipv4) };
}
