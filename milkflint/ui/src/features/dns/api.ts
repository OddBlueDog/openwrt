import { prefixLength } from '@/lib/api/network';
import { bool, getConfig, list, emptyIfMissing, str } from '@/lib/api/uci';
import { activeZone, fw4Enabled } from '@/lib/api/zones';
import { call } from '@/lib/ubus';
import type { MilkflintReply } from '@/lib/ubus-schema.generated';
import { type AdGuardStatus, getAdGuardStatus } from '../adguardhome/api';
import { OVPN, SERVER } from '../remote-access/sections';
import { type ExtraId, isExtraNetwork } from '../networks';
import { homeDhcp, readDeviceDns } from './device-dns';
import { BLOCK_DOT, INTERCEPT_SECTIONS, interceptOn } from './intercept';
import { cacheRrTypes, decodeServer, DEFAULT_CACHE_SIZE, type DnsData, isHttpsRr, type OtherServer } from './model';
import { isProviderId } from './providers';
import { exceptionsText } from './rebind';
import { keepHoursOf, MAX_SERVERS, staleHoursOf, suggestBackup } from './upstreams';
import type { OutsideDns } from './programs';

type WireDnsStatus = MilkflintReply<'milkflint.dns', 'status'>;

/** Whether the encrypted-DNS proxy (AdGuard's dnsproxy) is installed and running, and a DNS program from outside MilkFlint. */
export type DnsStatus = Omit<WireDnsStatus, 'outside'> & {
  outside?: OutsideDns | undefined;
};

export async function getDnsStatus(): Promise<DnsStatus> {
  const r = await call('milkflint.dns', 'status', {});
  return r.outside === undefined || r.outside === null
    ? { installed: r.installed, running: r.running }
    : { installed: r.installed, running: r.running, outside: r.outside };
}

/** AdGuard Home on the router, filtering in front of these settings (a firmware without it: undefined). */
/** AdGuard Home's status; null when it isn't there to ask (a query can't hold undefined). */
export const loadAdGuard = (): Promise<AdGuardStatus | null> => getAdGuardStatus().catch(() => null);

/** The DNS settings as saved, with what the page needs beside them. */
export async function loadDns(): Promise<DnsData> {
  const [dhcp, milkflint, firewall, proxy, network] = await Promise.all([
    getConfig('dhcp'),
    getConfig('milkflint').catch(emptyIfMissing),
    getConfig('firewall'),
    getConfig('dnsproxy').catch(emptyIfMissing),
    getConfig('network'),
  ]);
  const lanDhcp = homeDhcp(dhcp);
  const zones = firewall.filter(activeZone);
  const lan = network.find((s) => s['.name'] === 'lan');
  const ipaddr = str(lan, 'ipaddr');
  const dnsmasq = dhcp.find((s) => s['.type'] === 'dnsmasq');
  const rf = milkflint.find((s) => s['.name'] === 'dns');
  const mode = str(rf, 'mode');
  const stored = str(rf, 'provider') ?? 'cloudflare';
  const provider = stored === 'custom' || isProviderId(stored) ? stored : 'cloudflare';
  const proto = str(rf, 'proto');
  const backup = str(rf, 'backup');
  const hasBackup = backup === 'custom' || (backup !== undefined && isProviderId(backup));
  // with one server, the second slot starts on a good partner for the first
  const suggestion = suggestBackup({ provider, server: str(rf, 'server') ?? '', custom: '' });
  const second: OtherServer = {
    key: 's2',
    provider: hasBackup ? backup : suggestion.provider,
    server: hasBackup ? (str(rf, 'backup_server') ?? '') : suggestion.server,
    custom: str(rf, 'backup_custom') ?? '',
  };
  // the third server on (milkflint.dns.more), only beside a second one
  const more = hasBackup
    ? list(rf, 'more')
        .flatMap((v) => {
          const p = decodeServer(v);
          return p === undefined ? [] : [p];
        })
        .slice(0, MAX_SERVERS - 2)
        .map((p, i): OtherServer => ({ key: `s${String(i + 3)}`, ...p }))
    : [];
  const blockDot = firewall.find((s) => s['.name'] === BLOCK_DOT && s['.type'] === 'rule');
  const cache = proxy.find((s) => s['.name'] === 'cache');
  const cacheRr = cacheRrTypes(list(dnsmasq, 'cache_rr'));
  const stale = str(dnsmasq, 'use_stale_cache');
  const servers = list(dnsmasq, 'server');
  // only a list is in force: dnsmasq's init script passes over one written as an option
  const exceptions = dnsmasq?.['rebind_domain'];
  const rebindDomains = Array.isArray(exceptions) ? exceptions : [];
  return {
    form: {
      mode: mode === 'static' || mode === 'encrypted' ? mode : 'auto',
      provider,
      server: str(rf, 'server') ?? '',
      proto: proto === 'doh3' || proto === 'dot' || proto === 'doq' ? proto : 'doh',
      custom: str(rf, 'custom') ?? '',
      pair: hasBackup ? (str(rf, 'backup_use') === 'fallback' ? 'fallback' : 'parallel') : 'one',
      others: [second, ...more],
      cacheOn: str(dnsmasq, 'cachesize') !== '0',
      // off is a size of 0: turning it back on starts from the default
      cacheSize:
        (str(dnsmasq, 'cachesize') ?? '0') === '0' ? DEFAULT_CACHE_SIZE : (str(dnsmasq, 'cachesize') ?? DEFAULT_CACHE_SIZE),
      cacheHttps: cacheRr.some(isHttpsRr),
      // dnsproxy reuses expired answers for encrypted DNS, dnsmasq for the others
      quick: mode === 'encrypted' ? bool(cache, 'enabled') && bool(cache, 'cache_optimistic') : stale !== undefined,
      keepHours: mode === 'encrypted' ? keepHoursOf(str(cache, 'optimistic_max_age')) : staleHoursOf(stale),
      intercept: interceptOn(firewall),
      blockDot: blockDot !== undefined && fw4Enabled(blockDot),
      rebind: bool(dnsmasq, 'rebind_protection', true),
      rebindExceptions: exceptionsText({ entries: rebindDomains, servers }),
      domain: str(dnsmasq, 'domain') ?? 'lan',
      records: dhcp
        .filter((s) => s['.type'] === 'domain')
        .map((s) => ({ key: s['.name'], section: s['.name'], name: str(s, 'name') ?? '', ip: str(s, 'ip') ?? '' })),
      devices: readDeviceDns(lanDhcp),
    },
    dnsmasq: dnsmasq?.['.name'],
    servers,
    cacheRr,
    rebindDomains,
    rebindUnused: str(dnsmasq, 'rebind_domain'),
    managed: list(rf, 'managed'),
    hasMilkflintDns: rf !== undefined,
    hasProxyCache: cache !== undefined,
    hasStaleCache: stale !== undefined,
    intercepts: firewall
      .filter((s) => s['.type'] === 'redirect' && INTERCEPT_SECTIONS.includes(s['.name']))
      .map((s) => ({ section: s['.name'], enabled: fw4Enabled(s) })),
    interceptZones: [
      'lan',
      ...firewall.flatMap((s): ExtraId[] => {
        const name = str(s, 'name');
        return s['.type'] === 'zone' && isExtraNetwork(name) ? [name] : [];
      }),
      // Remote access's zones while they're on (off, the page turns its redirects off with the rest)
      ...zones.flatMap(({ name }): (typeof SERVER | typeof OVPN)[] => (name === SERVER || name === OVPN ? [name] : [])),
    ],
    blockDotRule: blockDot === undefined ? undefined : { enabled: fw4Enabled(blockDot), dest: str(blockDot, 'dest') },
    // the zone named wan, else one holding wan or wan6 (as the Firewall page finds it)
    wanZone:
      zones.find((z) => z.name === 'wan')?.name ??
      zones.find((z) => list(z, 'network').some((n) => n === 'wan' || n === 'wan6'))?.name ??
      'wan',
    proxyInstalled: proxy.some((s) => s['.name'] === 'global'),
    proxyEnabled: bool(
      proxy.find((s) => s['.name'] === 'global'),
      'enabled',
    ),
    lanDhcp,
    routerIp: ipaddr?.split('/')[0] ?? '192.168.1.1',
    prefix: ipaddr?.includes('/') === true ? Number(ipaddr.split('/')[1]) : prefixLength(str(lan, 'netmask')),
  };
}
