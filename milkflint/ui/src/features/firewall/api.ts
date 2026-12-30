import { tx } from '@/i18n/core';
// What the Firewall page reads. The settings are OpenWrt's own (UCI through
// rpcd, as LuCI's firewall pages use them); the live figures come from the
// running ruleset, `nft --json list ruleset`, which LuCI's status page also
// runs through rpcd's file object, and fw4's own check of the config says
// what it skips (both read-only; this feature's acl.json allows them).
import { z } from 'zod';
import {
  getHostHints,
  getInterfaces,
  getLeases,
  type HostHints,
  inSubnet,
  type Lease,
  type NetworkInterface,
} from '@/lib/api/network';
import { bool, emptyIfMissing, getConfig, list, type Section, str } from '@/lib/api/uci';
import { call } from '@/lib/ubus';
import type { Network as HomeNetwork } from '../clients/api';
import { fixedAddresses, fixedOnNetworkOf, givenName, localPool, networkOf, reservedBy } from '../clients/reservations';
import { type FirewallConfig, fw4Warnings, isInternetZone, type Names, parseFirewall } from './model';

export interface Device {
  /** lower case */
  mac: string;
  name: string | undefined;
  /**
   * The address a rule or forward takes for it: its fixed address on the
   * network it's on now, else the address it has now, else its fixed
   * address on the main network, else its first
   */
  ip: string | undefined;
  /** the address it has now (a lease, or the router's hint), fixed or not */
  now: string | undefined;
  /** its dhcp host sections: its name, and a fixed address on each network it has one on */
  hosts: Section[];
  /** its fixed addresses, the main network's first */
  reserved: string[];
}

export interface Network {
  localDhcp?: boolean;
  name: string;
  up: boolean;
  device: string | undefined;
  /** its IPv4 address and prefix, while up */
  ipv4: { address: string; prefix: number } | undefined;
}

export interface FirewallData {
  sections: Section[];
  /** MilkFlint's own config: the guest networks' labels, Device control's people */
  milkflint: Section[];
  cfg: FirewallConfig;
  networks: Network[];
  devices: Device[];
  names: Names;
  /** the router's own address on the home network */
  routerIp: string;
  /** the internet zone's IPv4 address, while it has one */
  wanAddress: string | undefined;
  upnp: boolean | undefined;
  /** every dhcp host section: whose fixed address an address is */
  hosts: Section[];
}

export async function loadFirewall(): Promise<FirewallData> {
  const [sections, milkflint, network, dhcp, upnpd, interfaces, leases, hints] = await Promise.all([
    getConfig('firewall'),
    // the guest networks' labels, for their zones' titles
    getConfig('milkflint').catch(emptyIfMissing),
    getConfig('network'),
    getConfig('dhcp').catch(emptyIfMissing),
    getConfig('upnpd').catch(emptyIfMissing),
    getInterfaces().catch((): NetworkInterface[] => []),
    getLeases().catch(() => []),
    getHostHints().catch(() => ({})),
  ]);
  const cfg = parseFirewall(sections, milkflint);
  const live = new Map(interfaces.map((i) => [i.interface, i]));
  const networks = network
    .filter((s) => s['.type'] === 'interface' && s['.name'] !== 'loopback')
    .map((s): Network => {
      const i = live.get(s['.name']);
      const a = i?.['ipv4-address']?.[0];
      return {
        name: s['.name'],
        localDhcp: dhcp.some((pool) => localPool(pool) && (str(pool, 'interface') ?? pool['.name']) === s['.name']),
        up: i?.up === true,
        device: i?.l3_device ?? i?.device,
        ipv4: a === undefined ? undefined : { address: a.address, prefix: a.mask },
      };
    });
  const lan = networks.find((n) => n.name === 'lan');
  const lanSection = network.find((s) => s['.name'] === 'lan');
  const routerIp = lan?.ipv4?.address ?? str(lanSection, 'ipaddr')?.split('/')[0] ?? '192.168.1.1';

  const wanNets = cfg.zones.filter((z) => z.enabled && isInternetZone(z)).flatMap((z) => z.networks);
  const homeNets = homeNetworks(networks, wanNets);
  const sorted = firewallDevices(hints, leases, dhcp, homeNets).sort((a, b) =>
    (a.name ?? a.ip ?? a.mac).localeCompare(b.name ?? b.ip ?? b.mac),
  );
  const byMac = new Map<string, string>();
  const byIp = new Map<string, string>();
  for (const d of sorted) {
    if (d.name === undefined) continue;
    byMac.set(d.mac, d.name);
    // each of its addresses: the one it has now and each fixed one
    for (const ip of [d.ip, d.now, ...d.reserved]) if (ip !== undefined && !byIp.has(ip)) byIp.set(ip, d.name);
  }
  byIp.set(routerIp, tx('firewall', 'names.router'));

  const wanAddress = networks.find((n) => wanNets.includes(n.name) && n.ipv4 !== undefined)?.ipv4?.address;
  // the devices a forward or block can be for: on the home side, not the router itself
  const own = new Set(networks.flatMap((n) => (n.ipv4 === undefined ? [] : [n.ipv4.address])));
  const atHome = (ip: string): boolean => !own.has(ip) && networkOf(ip, homeNets) !== undefined;
  const upnpSection = upnpd.find((s) => s['.type'] === 'upnpd');
  return {
    sections,
    milkflint,
    cfg,
    networks,
    devices: sorted.filter((d) => (d.ip === undefined ? d.name !== undefined : atHome(d.ip))),
    names: { byMac, byIp },
    routerIp,
    wanAddress,
    upnp: upnpSection === undefined ? undefined : bool(upnpSection, 'enabled'),
    hosts: dhcp.filter((s) => s['.type'] === 'host'),
  };
}

/**
 * The devices the router knows: from its host hints and leases (the address
 * each has now) and the dhcp host sections (the name you gave it, and a
 * fixed address on each network it has one on), by MAC.
 */
export function firewallDevices(
  hints: HostHints,
  leases: readonly Lease[],
  dhcp: readonly Section[],
  homeNets: readonly HomeNetwork[],
): Device[] {
  const devices = new Map<string, Device>();
  const get = (mac: string): Device => {
    const key = mac.toLowerCase();
    let d = devices.get(key);
    if (d === undefined) {
      d = { mac: key, name: undefined, ip: undefined, now: undefined, hosts: [], reserved: [] };
      devices.set(key, d);
    }
    return d;
  };
  for (const [mac, h] of Object.entries(hints)) {
    const d = get(mac);
    d.name = h.name ?? d.name;
    d.now = h.ipaddrs?.[0] ?? d.now;
  }
  for (const l of leases) {
    const d = get(l.macaddr);
    d.name = l.hostname ?? d.name;
    d.now = l.ipaddr ?? d.now;
  }
  for (const host of dhcp.filter((s) => s['.type'] === 'host')) {
    for (const mac of list(host, 'mac')) get(mac).hosts.push(host);
  }
  for (const d of devices.values()) {
    d.name = givenName(d.hosts) ?? d.name;
    d.reserved = fixedAddresses(d.hosts, homeNets);
    d.ip = (d.now === undefined ? undefined : fixedOnNetworkOf(d.now, d.hosts, homeNets)) ?? d.now ?? d.reserved[0];
  }
  return [...devices.values()];
}

/**
 * The networks on the home side (not the internet zone's) with an IPv4 address now, as All devices' fixed
 * addresses take them: the main one first, so a device's first fixed address is the main network's here too.
 */
function homeNetworks(networks: readonly Network[], wanNets: readonly string[]): HomeNetwork[] {
  return networks
    .flatMap((n) =>
      n.ipv4 === undefined || wanNets.includes(n.name)
        ? []
        : [{ name: n.name, ip: n.ipv4.address, prefix: n.ipv4.prefix, label: n.name }],
    )
    .sort((a, b) => Number(b.name === 'lan') - Number(a.name === 'lan'));
}

/** The home side's networks of `data`: where a device's fixed addresses can be. */
export function homeNetworksOf(data: Pick<FirewallData, 'networks' | 'cfg'>): HomeNetwork[] {
  return homeNetworks(
    data.networks,
    data.cfg.zones.filter((z) => z.enabled && isInternetZone(z)).flatMap((z) => z.networks),
  );
}

/**
 * The addresses a forward can go to, as devices: each fixed address a
 * device has (one per network), and the one it has now on a network where
 * it has none; a device with one is itself. They're on the home side, not
 * the router's own.
 */
export function forwardTargets(data: FirewallData): Device[] {
  const nets = homeNetworksOf(data);
  return data.devices.flatMap((d) => {
    const now = d.now !== undefined && fixedOnNetworkOf(d.now, d.hosts, nets) === undefined ? [d.now] : [];
    const all = [...new Set([...d.reserved, ...now])].filter((ip) => networkOf(ip, nets) !== undefined);
    return all.length <= 1 ? [d] : all.map((ip) => ({ ...d, ip }));
  });
}

/** The zone a device's address is in, by the live subnets of the zones' networks. */
export function zoneForIp(data: FirewallData, ip: string): string | undefined {
  const net = data.networks.find((n) => n.ipv4 !== undefined && inSubnet(ip, n.ipv4.address, n.ipv4.prefix));
  if (net === undefined) return undefined;
  return data.cfg.zones.find((z) => z.enabled && z.networks.includes(net.name))?.name;
}

/**
 * The device with this address, when the router knows it and nothing has
 * the address reserved: a device that has it reserved, or any other host
 * section, means it isn't free (the device using it now may be another).
 */
export function unreservedDevice(data: Pick<FirewallData, 'devices' | 'hosts' | 'networks'>, ip: string): Device | undefined {
  if (data.networks.some((n) => n.localDhcp === false && n.ipv4 !== undefined && inSubnet(ip, n.ipv4.address, n.ipv4.prefix)))
    return undefined;
  if (data.devices.some((x) => x.reserved.includes(ip))) return undefined;
  const d = data.devices.find((x) => x.ip === ip || x.now === ip);
  if (d === undefined) return undefined;
  return reservedBy(ip, d.mac, data.hosts, (m) => data.devices.find((x) => x.mac === m)?.name) === undefined ? d : undefined;
}

/**
 * Who has `ip` reserved, other than the device `mac` itself (as its name,
 * else its MAC): "Keep this address" must not write a second section with
 * it, as dnsmasq won't start with one address reserved twice.
 */
export function reservedOther(data: Pick<FirewallData, 'devices' | 'hosts'>, ip: string, mac: string): string | undefined {
  return reservedBy(ip, mac, data.hosts, (m) => data.devices.find((x) => x.mac === m)?.name);
}

/** Why port forwards can't work from the internet: the router's own internet address is private. */
export function wanBehindNat(address: string | undefined): 'private' | 'cgnat' | undefined {
  if (address === undefined) return undefined;
  const [a = 0, b = 0] = address.split('.').map(Number);
  if (a === 10 || (a === 172 && b >= 16 && b < 32) || (a === 192 && b === 168)) return 'private';
  if (a === 100 && b >= 64 && b < 128) return 'cgnat';
  return undefined;
}

// ---- Live figures ----

export interface Counters {
  /** packets each filter rule matched, by fw4's name for it */
  rules: ReadonlyMap<string, number>;
  /** connections each port forward or NAT rule handled (NAT sees a connection's first packet only) */
  nat: ReadonlyMap<string, number>;
}

const nftRule = z.object({
  rule: z
    .object({
      table: z.string(),
      chain: z.string(),
      comment: z.string().optional(),
      expr: z.array(z.unknown()).optional(),
    })
    .loose(),
});
const counterExpr = z.object({ counter: z.object({ packets: z.number(), bytes: z.number() }) });

const execResult = z.object({ code: z.number(), stdout: z.string().optional(), stderr: z.string().optional() }).loose();

function add(map: Map<string, number>, key: string, n: number): void {
  map.set(key, (map.get(key) ?? 0) + n);
}

/** The counters since fw4 last loaded the ruleset (every firewall change reloads it). */
export async function getCounters(): Promise<Counters> {
  const res = await call(
    'file',
    'exec',
    { command: '/usr/sbin/nft', params: ['--terse', '--json', 'list', 'ruleset'] },
    execResult,
  );
  const rules = new Map<string, number>();
  const nat = new Map<string, number>();
  const parsed = z.object({ nftables: z.array(z.unknown()) }).safeParse(JSON.parse(res.stdout ?? '{}'));
  for (const item of parsed.success ? parsed.data.nftables : []) {
    const r = nftRule.safeParse(item);
    if (!r.success || r.data.rule.table !== 'fw4') continue;
    const { chain, comment, expr } = r.data.rule;
    let packets: number | undefined;
    for (const e of expr ?? []) {
      const c = counterExpr.safeParse(e);
      if (c.success) packets = c.data.counter.packets;
    }
    if (packets === undefined) continue;
    if (comment?.startsWith('!fw4: ') !== true) continue;
    const name = comment.slice(6);
    add(chain.startsWith('dstnat') || chain.startsWith('srcnat') ? nat : rules, name, packets);
  }
  return { rules, nat };
}

/**
 * What fw4 says about the config (`fw4 check`, which changes nothing): the
 * sections it skips and why, as "@nat[0] (Name) option 'src_ip' must not be a
 * list" (see fw4Warnings).
 */
export async function getWarnings(): Promise<string[]> {
  const [res, sections] = await Promise.all([
    call('file', 'exec', { command: '/sbin/fw4', params: ['check'] }, execResult),
    getConfig('firewall').catch((): Section[] => []),
  ]);
  return fw4Warnings(`${res.stderr ?? ''}\n${res.stdout ?? ''}`, res.code, sections);
}

const mappingSchema = z.object({
  proto: z.string(),
  ext_port: z.number(),
  int_addr: z.string(),
  int_port: z.number(),
  remaining: z.number().nullable(),
  description: z.string(),
});
export type UpnpMapping = z.output<typeof mappingSchema>;

/** The ports devices opened themselves (the UPnP feature's rpcd plugin). */
export async function getUpnpMappings(): Promise<UpnpMapping[]> {
  return (await call('milkflint.upnp', 'mappings', {}, z.object({ mappings: z.array(mappingSchema) }))).mappings;
}
