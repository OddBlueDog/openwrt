// Shared active-uplink resolver across MilkFlint.
//
// Single-WAN routers have `wan` / `wan6`, but Multi-WAN routers may put a
// secondary port (`mfwan_lan1`, `mfwan_lan3`, `wan2`, `wan_usb_4`, ...) ahead
// of `wan`, reorder tiers under `custom` strategy, or fail over softly (netifd
// keeps a stale lease `up: true` while mwan3 marks the link `offline`).
// Every feature that needs "the current internet connection" calls
// `resolveUplinks()` instead of hardcoding `interfaces.find(i => i.interface === 'wan')`.
import { globalIpv6, getInterfaces, type NetworkInterface } from './network';
import { bool, getConfig, list, type Section, str } from './uci';
import { type Health, readInterfaceHealth } from '@/features/multi-wan/api';
import { customConfig, priority, readPlan, type Config as MultiWanConfig } from '@/features/multi-wan/model';
import { isWanPort, wanZone } from '@/features/multi-wan/sections';
import { BACKUP, BACKUP_LINKS } from '@/features/usb-internet/backup';

export type UplinkHealth = 'online' | 'offline' | 'unknown';
export type UplinkStrategy = 'backup' | 'balance' | 'custom';
export type Mwan3HealthMap = Readonly<Record<string, Pick<Health, 'status' | 'up'>>>;

export interface ResolvedUplink {
  /** netifd interface name (e.g. 'mfwan_lan1', 'wan', 'wan6', 'wan_4'). */
  name: string;
  family: 'ipv4' | 'ipv6';
  /** Live netifd interface status, if present. */
  iface: NetworkInterface | undefined;
  /** Effective priority tier (lower = higher priority). */
  tier: number;
  /** mwan3 tracking status when mwan3 is active and answered; 'unknown' otherwise. */
  health: UplinkHealth;
  /** True when netifd reports the interface up and mwan3 does not mark it offline. */
  usable: boolean;
  /** First IPv4 address without prefix length, if any. */
  ipv4: string | undefined;
  /** First global IPv6 address without prefix length, if any. */
  ipv6: string | undefined;
  /** First delegated IPv6 prefix ("addr/mask"), if any. */
  ipv6Prefix: string | undefined;
  /** Default IPv4 gateway from netifd routes, if any. */
  gateway: string | undefined;
  /** Underlying L3 or L2 Linux device, if known. */
  device: string | undefined;
  /** netifd protocol (e.g. 'dhcp', 'pppoe', 'static'). */
  proto: string | undefined;
  /** True when this uplink comes from an enabled mwan3 plan. */
  managedByMwan3: boolean;
}

export interface ResolvedUplinks {
  /** True when mwan3 is enabled with at least two links in one address family. */
  multiWan: boolean;
  /** Active Multi-WAN strategy when `multiWan` is true. */
  strategy: UplinkStrategy | undefined;
  /** True when mwan3 splits new IPv4 connections across multiple top-tier links. */
  ipv4Shared: boolean;
  /** True when mwan3 splits new IPv6 connections across multiple top-tier links. */
  ipv6Shared: boolean;
  /** Ordered IPv4 uplinks: active/usable highest priority first, down/offline after. */
  ipv4: ResolvedUplink[];
  /** Ordered IPv6 uplinks: active/usable highest priority first, down/offline after. */
  ipv6: ResolvedUplink[];
  /** Active primary IPv4 uplink (first usable, else highest-priority configured). */
  primaryV4: ResolvedUplink | undefined;
  /** Active primary IPv6 uplink (first usable, else highest-priority configured). */
  primaryV6: ResolvedUplink | undefined;
  /** Best primary uplink overall (`primaryV4 ?? primaryV6`). */
  primary: ResolvedUplink | undefined;
  /** Active live netifd interfaces in priority order (for IPv6/DNS helpers). */
  interfaces: NetworkInterface[];
}

export interface UplinkSources {
  mwan3: Section[];
  network: Section[];
  firewall: Section[];
  health: Mwan3HealthMap | null;
}

interface LinkSpec {
  name: string;
  family: 'ipv4' | 'ipv6';
  tier: number;
  order: number;
  managed: boolean;
}

const OFFLINE_STATUSES = new Set(['offline', 'disabled', 'disconnecting', 'error']);

function healthOf(name: string, health: Mwan3HealthMap | null | undefined): UplinkHealth {
  const entry = health?.[name];
  if (entry === undefined) return 'unknown';
  const s = entry.status.toLowerCase();
  if (s === 'online') return 'online';
  if (OFFLINE_STATUSES.has(s)) return 'offline';
  return 'unknown';
}

function gatewayOf(iface: NetworkInterface | undefined): string | undefined {
  const gw = iface?.route?.find((r) => r.target === '0.0.0.0' && r.mask === 0)?.nexthop;
  return gw === undefined || gw === '0.0.0.0' ? undefined : gw;
}

function globalV6Of(iface: NetworkInterface | undefined): string | undefined {
  return iface?.['ipv6-address']?.find((a) => globalIpv6([a.address]).length > 0)?.address;
}

function prefixV6Of(iface: NetworkInterface | undefined): string | undefined {
  const p = iface?.['ipv6-prefix']?.[0];
  return p === undefined ? undefined : `${p.address}/${String(p.mask)}`;
}

/**
 * Look up the live netifd interface for `name`, also checking netifd's dynamic
 * virtual modem/PPPoE children (`<name>_4` for IPv4, `<name>_6` for IPv6) when
 * the parent carries no address for that family.
 */
function findLive(
  interfaces: readonly NetworkInterface[],
  name: string,
  family: 'ipv4' | 'ipv6',
): { primary: NetworkInterface | undefined; addrSource: NetworkInterface | undefined } {
  const direct = interfaces.find((i) => i.interface === name);
  if (family === 'ipv4') {
    if (direct !== undefined && (direct['ipv4-address']?.length ?? 0) > 0) return { primary: direct, addrSource: direct };
    const v4Child = interfaces.find((i) => i.interface === `${name}_4`);
    if (v4Child !== undefined) return { primary: direct ?? v4Child, addrSource: v4Child };
    return { primary: direct, addrSource: direct };
  }
  if (direct !== undefined && (globalV6Of(direct) !== undefined || prefixV6Of(direct) !== undefined)) {
    return { primary: direct, addrSource: direct };
  }
  const v6Child = interfaces.find((i) => i.interface === `${name}_6`);
  if (v6Child !== undefined && (globalV6Of(v6Child) !== undefined || prefixV6Of(v6Child) !== undefined)) {
    return { primary: v6Child, addrSource: v6Child };
  }
  return { primary: direct ?? v6Child, addrSource: direct ?? v6Child };
}

function toResolved(
  spec: LinkSpec,
  interfaces: readonly NetworkInterface[],
  healthMap: Mwan3HealthMap | null | undefined,
): ResolvedUplink {
  const { primary, addrSource } = findLive(interfaces, spec.name, spec.family);
  const up = primary?.up === true || addrSource?.up === true;
  const health = spec.managed ? healthOf(spec.name, healthMap) : 'unknown';
  const usable = up && health !== 'offline';
  const ipv4 = addrSource?.['ipv4-address']?.[0]?.address ?? primary?.['ipv4-address']?.[0]?.address;
  const ipv6 = globalV6Of(addrSource) ?? globalV6Of(primary);
  const ipv6Prefix = prefixV6Of(addrSource) ?? prefixV6Of(primary);
  return {
    name: spec.name,
    family: spec.family,
    iface: addrSource ?? primary,
    tier: spec.tier,
    health,
    usable,
    ipv4,
    ipv6,
    ipv6Prefix,
    gateway: gatewayOf(addrSource) ?? gatewayOf(primary),
    device: addrSource?.l3_device ?? addrSource?.device ?? primary?.l3_device ?? primary?.device,
    proto: primary?.proto ?? addrSource?.proto,
    managedByMwan3: spec.managed,
  };
}

const hasAddress = (u: ResolvedUplink): boolean =>
  u.family === 'ipv4' ? u.ipv4 !== undefined : u.ipv6 !== undefined || u.ipv6Prefix !== undefined;

/**
 * Bucket rank for sorting uplinks within one address family:
 * 0: usable (up and not mwan3-offline) with an address/prefix for its family
 * 1: usable (up and not mwan3-offline) without an address yet
 * 2: netifd up, but mwan3 reports offline (soft-failover fallback if every link is offline)
 * 3: netifd down or missing
 */
function bucketOf(u: ResolvedUplink): number {
  if (u.usable && hasAddress(u)) return 0;
  if (u.usable) return 1;
  if (u.iface?.up === true) return 2;
  return 3;
}

function sortUplinks(items: readonly { uplink: ResolvedUplink; order: number }[]): ResolvedUplink[] {
  return [...items]
    .sort((a, b) => {
      const ba = bucketOf(a.uplink);
      const bb = bucketOf(b.uplink);
      if (ba !== bb) return ba - bb;
      if (a.uplink.tier !== b.uplink.tier) return a.uplink.tier - b.uplink.tier;
      return a.order - b.order;
    })
    .map((x) => x.uplink);
}

/** A connection Multi-WAN uses; the lowest `tier` of its family goes first, equal ones share. */
export interface PlannedLink {
  name: string;
  family: 'ipv4' | 'ipv6';
  tier: number;
}

const FAMILIES = ['ipv4', 'ipv6'] as const;

/** Whether an mwan3 rule takes all of a family's connections. The package's own default names 0.0.0.0/0. */
function takesAll(rule: Section, family: 'ipv4' | 'ipv6'): boolean {
  const all = ['', family === 'ipv4' ? '0.0.0.0/0' : '::/0'];
  return (
    ['any', family].includes(str(rule, 'family') ?? 'any') &&
    (str(rule, 'proto') ?? 'all') === 'all' &&
    ['src_ip', 'dest_ip'].every((k) => all.includes(str(rule, k) ?? '')) &&
    ['src_iface', 'ipset'].every((k) => (str(rule, k) ?? '') === '')
  );
}

/**
 * A setup made in LuCI or by hand, one family's connections: in the order of
 * the policy its first rule for everything uses, then those only other rules
 * send anything over. Without such a rule, by their lowest metric anywhere.
 */
function customLinks(mwan3: readonly Section[], family: 'ipv4' | 'ipv6'): PlannedLink[] {
  const names = mwan3
    .filter((s) => s['.type'] === 'interface' && bool(s, 'enabled', false) && (str(s, 'family') ?? 'ipv4') === family)
    .map((s) => s['.name']);
  const members = mwan3.filter((s) => s['.type'] === 'member');
  const main = mwan3.find((s) => s['.type'] === 'rule' && takesAll(s, family));
  const policy = mwan3.find((s) => s['.type'] === 'policy' && s['.name'] === str(main, 'use_policy'));
  const used = list(policy, 'use_member');
  const metric = (name: string, among: readonly Section[]): number | undefined => {
    const all = among.filter((m) => str(m, 'interface') === name).map((m) => Number(str(m, 'metric') ?? '1'));
    return all.length === 0 ? undefined : Math.min(...all.map((n) => (n > 0 ? n : 1)));
  };
  const first = names.map((name) =>
    metric(
      name,
      members.filter((m) => used.includes(m['.name'])),
    ),
  );
  const last = Math.max(0, ...first.map((n) => n ?? 0));
  // mwan3 uses no metric over 256: one without a member goes after them all
  return names.map((name, i) => ({ name, family, tier: first[i] ?? last + (metric(name, members) ?? 257 + i) }));
}

/** Multi-WAN's connections, the pages' plan or a setup of the user's own; none while it's off or has no two of a family. */
export function plannedLinks(config: MultiWanConfig): PlannedLink[] {
  let links: PlannedLink[] = [];
  if (customConfig(config)) {
    const globals = config.mwan3.find((s) => s['.name'] === 'globals');
    // mwan3 runs unless it says 0
    if (str(globals, 'enabled') !== '0') links = FAMILIES.flatMap((family) => customLinks(config.mwan3, family));
  } else {
    const plan = readPlan(config);
    if (plan.enabled) links = plan.links.map((l) => ({ name: l.name, family: l.family, tier: priority(plan, l) }));
  }
  return FAMILIES.some((family) => links.filter((l) => l.family === family).length > 1) ? links : [];
}

/** Whether a family's new connections go over several links at once. */
export function sharesLinks(links: readonly PlannedLink[], family: 'ipv4' | 'ipv6'): boolean {
  const tiers = links.filter((l) => l.family === family).map((l) => l.tier);
  return tiers.filter((t) => t === Math.min(...tiers)).length > 1;
}

/** Whether mwan3 runs, so that it has checks to read. */
export function mwan3IsEnabled(mwan3: readonly Section[]): boolean {
  if (mwan3.length === 0) return false;
  const g = mwan3.find((s) => s['.name'] === 'globals');
  if (g === undefined) return false;
  if (str(g, 'enabled') === '0') return false;
  return bool(g, 'enabled') || mwan3.some((s) => s['.type'] === 'interface' && bool(s, 'enabled', false));
}

function isIpv6OnlyName(name: string, network: readonly Section[], interfaces: readonly NetworkInterface[]): boolean {
  const sec = network.find((s) => s['.type'] === 'interface' && s['.name'] === name);
  const proto = str(sec, 'proto') ?? interfaces.find((i) => i.interface === name)?.proto;
  if (proto === 'dhcpv6' || proto === '6in4' || proto === '6rd' || proto === 'dslite') return true;
  return (
    name === 'wan6' ||
    name.endsWith('_6') ||
    (name.endsWith('6') && !isWanPort(name) && proto !== 'dhcp' && proto !== 'static' && proto !== 'pppoe')
  );
}

/** What a VPN client's or an unmanaged interface runs: never an internet connection, whatever its routes say. */
const TUNNEL_PROTOS = ['none', 'wireguard', 'amneziawg'];

const hasDefaultRoute = (iface: NetworkInterface, family: 'ipv4' | 'ipv6'): boolean =>
  iface.route?.some((r) => r.mask === 0 && r.target === (family === 'ipv4' ? '0.0.0.0' : '::')) === true;

/**
 * Whether a network in the wan zone other than wan is an internet connection
 * in this family. The zone can hold a VPN client or an address to reach the
 * modem at too, and those stay up while the line is down: up, it needs a
 * default route. One that's down counts, as a line that's down.
 */
export function isInternetLink(
  name: string,
  proto: string | undefined,
  family: 'ipv4' | 'ipv6',
  interfaces: readonly NetworkInterface[],
): boolean {
  if (proto !== undefined && TUNNEL_PROTOS.includes(proto)) return false;
  const { primary, addrSource } = findLive(interfaces, name, family);
  const up = [primary, addrSource].filter((i) => i?.up === true);
  return up.length === 0 || up.some((i) => i !== undefined && hasDefaultRoute(i, family));
}

/**
 * Fallback candidate uplink names when mwan3 is absent, disabled, or has no links
 * for an address family. Never returns `lan`, `loopback`, VLAN/guest subnets, or VPN tunnels.
 */
function fallbackSpecs(
  family: 'ipv4' | 'ipv6',
  interfaces: readonly NetworkInterface[],
  network: readonly Section[],
  firewall: readonly Section[],
  preferredIpv4Names: readonly string[],
): LinkSpec[] {
  const names: string[] = [];
  const push = (name: string): void => {
    if (name !== '' && !names.includes(name)) names.push(name);
  };
  const zone = wanZone(firewall);
  const zoneNets = zone === undefined ? [] : list(zone, 'network');
  const protoOf = (name: string): string | undefined =>
    str(
      network.find((s) => s['.type'] === 'interface' && s['.name'] === name),
      'proto',
    ) ?? interfaces.find((i) => i.interface === name)?.proto;
  const isLink = (name: string): boolean => isInternetLink(name, protoOf(name), family, interfaces);

  if (family === 'ipv4') {
    // Default single-WAN first, then any additional WAN-zone / mfwan_lan* / USB backup interfaces.
    if (
      interfaces.some((i) => i.interface === 'wan' || i.interface === 'wan_4') ||
      network.some((s) => s['.type'] === 'interface' && s['.name'] === 'wan')
    ) {
      push('wan');
    }
    for (const n of zoneNets) {
      if (n === 'wan' || isIpv6OnlyName(n, network, interfaces)) continue;
      if (['lan', 'loopback', 'globals'].includes(n) || !isLink(n)) continue;
      push(n);
    }
    for (const i of interfaces) {
      if (isWanPort(i.interface) || i.interface === BACKUP || BACKUP_LINKS.includes(i.interface)) {
        if (!i.interface.endsWith('_6')) push(i.interface);
      }
    }
    return names.map((name, order) => ({ name, family: 'ipv4', tier: order + 1, order, managed: false }));
  }

  // IPv6 fallback: active IPv4 uplinks' IPv6 siblings first, then standard wan6 / wan_6 / wan.
  for (const base of preferredIpv4Names) {
    const stem = base.replace(/_4$/, '');
    if (interfaces.some((i) => i.interface === `${stem}6`)) push(`${stem}6`);
    if (interfaces.some((i) => i.interface === `${stem}_6`)) push(`${stem}_6`);
    if (interfaces.some((i) => i.interface === stem)) push(stem);
  }
  for (const std of ['wan6', 'wan_6', 'wan']) {
    if (interfaces.some((i) => i.interface === std) || network.some((s) => s['.type'] === 'interface' && s['.name'] === std)) {
      push(std);
    }
  }
  for (const n of zoneNets) {
    if (['lan', 'loopback', 'globals'].includes(n) || !isLink(n)) continue;
    // any other name can be a line with IPv6 only, once its route says so
    if (isIpv6OnlyName(n, network, interfaces) || findLive(interfaces, n, 'ipv6').primary?.up === true) push(n);
  }
  return names.map((name, order) => ({ name, family: 'ipv6', tier: order + 1, order, managed: false }));
}

/**
 * Resolve the router's ordered active uplinks from live netifd interfaces,
 * optional Multi-WAN UCI config, and optional live `mwan3` interface health.
 *
 * Handles:
 * - Single-WAN routers (no `mwan3` or `mwan3` disabled)
 * - Inverted Dual-WAN (`mfwan_lan1` / `mfwan_lan3` primary, `wan` secondary)
 * - `custom` strategy tier sorting (lowest tier first, config order on ties)
 * - Soft failover (netifd `up: true` with stale lease while mwan3 reports `offline`)
 * - Hard failover (netifd `up: false`)
 * - IPv6 under IPv4-only Multi-WAN
 * - All uplinks down (returns highest-priority uplink as down; never falls back to `lan`/`loopback`/VPNs)
 */
export function resolveUplinks(
  interfaces: readonly NetworkInterface[],
  mwan3Config?: Pick<MultiWanConfig, 'mwan3' | 'network' | 'firewall'> | MultiWanConfig | null,
  mwan3Health?: Mwan3HealthMap | null,
): ResolvedUplinks {
  const mwan3 = mwan3Config?.mwan3 ?? [];
  const network = mwan3Config?.network ?? [];
  const firewall = mwan3Config?.firewall ?? [];

  let multiWan = false;
  let strategy: UplinkStrategy | undefined;
  let ipv4Shared = false;
  let ipv6Shared = false;
  let managedSpecs: LinkSpec[] = [];

  if (mwan3.length > 0) {
    const cfg: MultiWanConfig = { mwan3, network, firewall, ports: [] };
    const links = plannedLinks(cfg);
    if (links.length > 0) {
      multiWan = true;
      strategy = customConfig(cfg) ? 'custom' : readPlan(cfg).strategy;
      managedSpecs = links.map((l, order) => ({ ...l, order, managed: true }));
      ipv4Shared = sharesLinks(links, 'ipv4');
      ipv6Shared = sharesLinks(links, 'ipv6');
    }
  }

  const v4Specs = managedSpecs.some((s) => s.family === 'ipv4')
    ? managedSpecs.filter((s) => s.family === 'ipv4')
    : fallbackSpecs('ipv4', interfaces, network, firewall, []);

  const ipv4 = sortUplinks(v4Specs.map((spec) => ({ uplink: toResolved(spec, interfaces, mwan3Health), order: spec.order })));

  const v6Specs = managedSpecs.some((s) => s.family === 'ipv6')
    ? managedSpecs.filter((s) => s.family === 'ipv6')
    : fallbackSpecs(
        'ipv6',
        interfaces,
        network,
        firewall,
        ipv4.map((u) => u.name),
      );

  const ipv6 = sortUplinks(v6Specs.map((spec) => ({ uplink: toResolved(spec, interfaces, mwan3Health), order: spec.order })));

  const primaryV4 = ipv4[0];
  const primaryV6 = ipv6[0];
  const primary = primaryV4 ?? primaryV6;

  // Ordered live netifd interfaces for IPv6 / DNS helpers: active IPv6 uplinks first, then active IPv4 uplinks.
  const seen = new Set<string>();
  const orderedIfaces: NetworkInterface[] = [];
  for (const u of [...ipv6, ...ipv4]) {
    if (u.iface !== undefined && !seen.has(u.iface.interface)) {
      seen.add(u.iface.interface);
      orderedIfaces.push(u.iface);
    }
  }

  return {
    multiWan,
    strategy,
    ipv4Shared,
    ipv6Shared,
    ipv4,
    ipv6,
    primaryV4,
    primaryV6,
    primary,
    interfaces: orderedIfaces,
  };
}

/**
 * The link that says whether the router is online, for Home and MilkGlance:
 * the first that works over either address family, else the preferred one,
 * down. Undefined while netifd has none.
 */
export function internetLink({ multiWan, ipv4, ipv6 }: ResolvedUplinks): ResolvedUplink | undefined {
  const all = [...ipv4, ...ipv6];
  // An unmanaged fallback can contain the same stale lease as a failed
  // managed line. Count that line only once, with its probe verdict.
  const counted = multiWan
    ? all.filter((l) => l.managedByMwan3 || (hasAddress(l) && !all.some((m) => m.managedByMwan3 && m.name === l.name)))
    : all;
  return counted.find((l) => l.usable) ?? counted.find((l) => l.iface !== undefined);
}

/**
 * Load mwan3 / network / firewall config and (only when mwan3 is enabled) live
 * per-interface health. Fails gracefully when mwan3 is not installed or stopped.
 */
export async function loadUplinkSources(existing?: { network?: Section[]; firewall?: Section[] }): Promise<UplinkSources> {
  const [mwan3, network, firewall] = await Promise.all([
    getConfig('mwan3').catch((): Section[] => []),
    existing?.network !== undefined ? Promise.resolve(existing.network) : getConfig('network').catch((): Section[] => []),
    existing?.firewall !== undefined ? Promise.resolve(existing.firewall) : getConfig('firewall').catch((): Section[] => []),
  ]);
  const health = mwan3IsEnabled(mwan3) ? await readInterfaceHealth().catch(() => null) : null;
  return { mwan3, network, firewall, health };
}

/** Load live interfaces + Multi-WAN state and resolve the router's active uplinks. */
export async function loadUplinks(
  interfaces?: readonly NetworkInterface[],
  existing?: { network?: Section[]; firewall?: Section[] },
): Promise<ResolvedUplinks> {
  const [ifaces, sources] = await Promise.all([
    interfaces !== undefined ? Promise.resolve(interfaces) : getInterfaces().catch((): NetworkInterface[] => []),
    loadUplinkSources(existing),
  ]);
  return resolveUplinks(ifaces, sources, sources.health);
}
