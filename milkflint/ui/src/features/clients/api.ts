// Every device the router knows of, from what it already keeps: DHCP leases
// (IPv4 and DHCPv6), the neighbour table, the host hints, the Wi-Fi stations,
// the ports the wired ones are on and the DHCP host sections (names and
// fixed addresses, one per network).
// And the networks it has an address on (the main one, guest networks,
// subnets), which of them it hands addresses out on, and devices that have
// left forgotten.
import {
  clientMac,
  getDhcpLeases,
  getHostHints,
  getNeighbors,
  globalIpv6,
  type HostHints,
  hintName,
  ifaceAddress,
  ipToInt,
  isReachable,
  type Lease,
  type Lease6,
  prefixLength,
  validClientMac,
} from '@/lib/api/network';
import { emptyIfMissing, getConfig, list, type Section, str } from '@/lib/api/uci';
import { isPrivateIpv4 } from '@/lib/schemas';
import { call } from '@/lib/ubus';
import type { MilkflintReply } from '@/lib/ubus-schema.generated';
import { bandOf, getAccessPoints, stationSnr } from '@/lib/api/wireless';
import { extraLabels, isExtraNetwork, networkLabel } from '../networks';
import { type DeviceLimit, hwOffloadOn, readLimits } from './limits';
import { addressLines, localPool, networkOf, reservedIp } from './reservations';

export { networkOf } from './reservations';

/** The cable a wired device is on: the router's port, how fast its link runs (Mbit/s), and whether others are on it too. */
export type WiredLink = MilkflintReply<'milkflint.devices', 'links'>['devices'][string];

export interface Device {
  mac: string;
  name: string | undefined;
  /**
   * The IPv4 address to show for it: the one it has now; an offline one's
   * fixed address on the network it was last on, else its first fixed one,
   * else the one it had last.
   */
  ip: string | undefined;
  /** the IPv4 address it has now, or had last (where it answers, else its newest lease's): never just a fixed one */
  now: string | undefined;
  /** the IPv4 addresses its DHCP leases hold, newest first (one that moved network can hold two) */
  leases: string[];
  /** its IPv6 addresses (leased or picked itself), global ones first; never link-local */
  ipv6: string[];
  /** the DUIDs of its DHCPv6 leases */
  duids: string[];
  wifi:
    | {
        band: string | undefined;
        ssid: string | undefined;
        signal: number | undefined;
        snr: number | undefined;
        rate: number | undefined;
        connected: number | undefined;
        /** the subnet an extra Wi-Fi password put it on, as the pages call it */
        subnet?: string | undefined;
      }
    | undefined;
  /** the port it's on; undefined on Wi-Fi, offline, or when the router hasn't heard it on one lately */
  wired: WiredLink | undefined;
  online: boolean;
  /** A missing live reading is not evidence that a device went away. */
  unknown?: boolean;
  /** Interface for a user-requested check of this local address. */
  checkVia?: string;
  /** The MAC actually answering for the address displayed on this row. */
  otherMac?: string;
  /** The Wi-Fi repeater it's behind, which answers for it with its own MAC. */
  behind?: { mac: string; name: string | undefined; band: string | undefined };
  /** seconds left on the DHCP lease of the address it has now */
  leaseExpires: number | undefined;
  /** its dhcp host sections (its name; its fixed addresses, one each), in the config's order */
  hosts: Section[];
  /** its fixed addresses, the main network's first */
  fixed: string[];
}

/** A network the router has an address on: its interface's name, the router's address on it, its size and what the pages call it. */
export interface Network {
  gateway?: string | undefined;
  name: string;
  ip: string;
  prefix: number;
  /** "Main network", a guest network's or subnet's label, else (one made in LuCI) the interface's name */
  label: string;
}

export interface ClientsData {
  lanDhcp?: boolean;
  devices: Device[];
  /** the main network first, then the guest networks and subnets with DHCP on */
  networks: Network[];
  /** the router's other networks with an address of its own: DHCP is off on them */
  unserved: Network[];
  /** every dhcp host section, in the config's order (each device has its own in `hosts`) */
  hosts: Section[];
}

/**
 * The networks the router has an address on: those it hands addresses out
 * on, the main one (LAN) always first, as the page has always taken it,
 * then every other interface with an IPv4 address of its own and a DHCP
 * pool that isn't switched off (guest networks, Subnets & VLANs' subnets,
 * LuCI's), in their pools' order; and the others, with DHCP off, where a
 * fixed address does nothing. dnsmasq gives a fixed address on whichever
 * served one the device joins.
 */
export function routerNetworks(
  network: readonly Section[],
  dhcp: readonly Section[],
  milkflint: readonly Section[] = [],
): { served: Network[]; unserved: Network[] } {
  const labels = extraLabels(milkflint);
  const lan = network.find((s) => s['.name'] === 'lan');
  const lanAddr = list(lan, 'ipaddr')[0];
  const main: Network = {
    name: 'lan',
    ...(str(lan, 'gateway') !== undefined ? { gateway: str(lan, 'gateway') } : {}),
    ip: lanAddr?.split('/')[0] ?? '192.168.1.1',
    prefix: lanAddr?.includes('/') === true ? Number(lanAddr.split('/')[1]) : prefixLength(str(lan, 'netmask')),
    label: networkLabel('lan', labels),
  };
  const pools = dhcp.filter(localPool).map((p) => str(p, 'interface') ?? p['.name']);
  const others = network.flatMap((iface): Network[] => {
    const name = iface['.name'];
    if (iface['.type'] !== 'interface' || ['lan', 'loopback', 'wan', 'wan6'].includes(name)) return [];
    if (str(iface, 'proto') !== 'static') return [];
    const a = ifaceAddress(list(iface, 'ipaddr')[0], str(iface, 'netmask'));
    if (a === undefined || ipToInt(a.ip) === undefined || !(a.prefix >= 8 && a.prefix <= 30)) return [];
    return [{ name, ip: a.ip, prefix: a.prefix, label: networkLabel(name, labels) }];
  });
  const served = others.filter((n) => pools.includes(n.name)).sort((a, b) => pools.indexOf(a.name) - pools.indexOf(b.name));
  return { served: [main, ...served], unserved: others.filter((n) => !pools.includes(n.name)) };
}

/** The networks the router hands addresses out on (routerNetworks' served), the main one first. */
export function servedNetworks(
  network: readonly Section[],
  dhcp: readonly Section[],
  milkflint: readonly Section[] = [],
): Network[] {
  return routerNetworks(network, dhcp, milkflint).served;
}

/**
 * The address a device has now, from what the router saw: of its leases
 * (newest first), the one on a network where it answers now; else where it
 * answers; else its newest lease's; else where it was seen last. One that
 * moved network keeps its old lease until it runs out: where it answers
 * says which is current.
 */
export function currentAddress(
  leases: readonly string[],
  answering: readonly string[],
  seen: string | undefined,
  networks: readonly Network[],
): string | undefined {
  const on = (ip: string): string | undefined => networkOf(ip, networks)?.name;
  const where = new Set(answering.map(on));
  return leases.find((ip) => where.has(on(ip))) ?? answering[0] ?? leases[0] ?? seen;
}

/**
 * The address to show for a device: the one it has now while it's online;
 * an offline one's fixed address on the network it was last on, else its
 * first fixed one (it comes back to one of those), else the one it had.
 */
export function shownAddress(d: Pick<Device, 'online' | 'now' | 'fixed'>, networks: readonly Network[]): string | undefined {
  const last = networkOf(d.now, networks)?.name;
  const there = last === undefined ? undefined : d.fixed.find((ip) => networkOf(ip, networks)?.name === last);
  if (d.online) return d.now ?? there ?? d.fixed[0];
  return there ?? d.fixed[0] ?? d.now;
}

/** How long a device behind a repeater counts as online after its address last answered, seconds. */
const BEHIND_FRESH = 300;

/** What the neighbour table says of an address on one of the router's networks. */
interface Answer {
  /** the MAC it was last seen with */
  mac: string;
  /** it answers with it now */
  active: boolean;
  /** seconds since it answered itself, whatever else is heard from that MAC */
  answered: number | null | undefined;
}

/** Whose an address is. */
interface Holder {
  mac: string;
  /** the MAC of the repeater that answers for it */
  through?: string;
  /** it's there now */
  live: boolean;
}

/**
 * Whose each address is, settled for each on its own before any device is
 * changed: one device's, whichever order the router lists them in.
 *
 * It's that of the MAC that answers for it. But many Wi-Fi repeaters put
 * their own MAC on what's behind them, whose lease still has the device's:
 * such an address is the device's (the newest lease's, should two have it),
 * not the repeater's, whose row would take it over otherwise. Only for one
 * that's on Wi-Fi, and a device not seen itself: any other is an address
 * somebody gave to a second device, which the page warns about. (One given to
 * a device on Wi-Fi looks the same, until the lease ends.) The repeater being
 * there doesn't say that the device is: its own address has to have answered
 * lately.
 *
 * The router's restart loses the leases. A fixed address nobody has a lease of
 * says the same then, if it's one device's alone and the other MAC has more
 * addresses than this one, as a repeater does: with this one alone it's a
 * device somebody gave it to.
 */
function holdersOf(
  answers: ReadonlyMap<string, Answer>,
  /** the newest first */
  leases: readonly Lease[],
  hosts: readonly Section[],
  isWifi: (mac: string) => boolean,
  seenItself: (mac: string) => boolean,
): Map<string, Holder> {
  const leased = leases.flatMap((l) => (l.ipaddr === undefined ? [] : [{ mac: clientMac(l.macaddr), ip: l.ipaddr }]));
  const held = [...[...answers].map(([ip, a]) => ({ mac: a.mac, ip })), ...leased];
  const fixedFor = (ip: string, by: string): string | undefined => {
    const [mac, ...more] = new Set(hosts.filter((h) => reservedIp(h) === ip).flatMap((h) => list(h, 'mac').map(clientMac)));
    // a lease elsewhere says more than the fixed address, which it gets at its next renewal
    if (mac === undefined || more.length > 0 || leased.some((l) => l.mac === mac)) return undefined;
    return held.some((h) => h.mac === by && h.ip !== ip) ? mac : undefined;
  };
  return new Map(
    [...answers].map(([ip, a]): [string, Holder] => {
      const lease = leased.find((l) => l.ip === ip);
      const mac = lease === undefined ? fixedFor(ip, a.mac) : lease.mac;
      if (mac === undefined || mac === a.mac || !isWifi(a.mac) || seenItself(mac)) return [ip, { mac: a.mac, live: a.active }];
      return [ip, { mac, through: a.mac, live: typeof a.answered === 'number' && a.answered < BEHIND_FRESH }];
    }),
  );
}

/** What `forget` did: neighbour entries deleted, leases dnsmasq dropped, and the MACs it left (answering now) or whose lease dnsmasq kept. */
export interface Forgot {
  neighbors: number;
  released: number;
  online: string[];
  kept: string[];
}

/**
 * Forgets devices that have left (milkflint.devices forget): their entries
 * in the neighbour table and their DHCP leases (released to dnsmasq), so
 * the list stops showing them. One that answers now is left alone. Their
 * names and fixed addresses are UCI's (forgetChanges).
 */
export function forgetDevices(macs: readonly string[]): Promise<Forgot> {
  return call('milkflint.devices', 'forget', { macs: [...macs] });
}

/**
 * Gives the devices their IPv6 addresses and DUIDs: their DHCPv6 leases'
 * and the addresses the router has seen them use (SLAAC), link-local ones
 * left out. A lease goes to the device the neighbour table saw with one of
 * its addresses (the MAC it uses now), else to the MAC luci-rpc gave it; a
 * lease for neither adds no device. A repeater's MAC is the one seen for what's
 * behind it (or that of one it was behind before), whose leases say whose they
 * are; the addresses it made itself don't, and stay with the repeater.
 */
export function addIpv6(devices: ReadonlyMap<string, Device>, v6: readonly Lease6[], hints: HostHints): void {
  const add = (d: Device, addrs: readonly string[]): void => {
    for (const a of addrs) {
      const lower = a.toLowerCase();
      if (!/^fe[89ab]/.test(lower) && !d.ipv6.includes(lower)) d.ipv6.push(lower);
    }
  };
  const macOf = new Map<string, string>();
  for (const [mac, h] of Object.entries(hints)) for (const a of h.ip6addrs ?? []) macOf.set(a.toLowerCase(), clientMac(mac));
  const behind = new Set<string>();
  for (const l of v6) {
    const seenAs = l.ip6addrs.map((a) => macOf.get(a.toLowerCase())).find((m) => m !== undefined);
    const own = l.macaddr === undefined ? undefined : devices.get(clientMac(l.macaddr));
    const through = own?.behind !== undefined;
    const d = through || seenAs === undefined ? own : devices.get(seenAs);
    if (d === undefined) continue;
    if (through) for (const a of l.ip6addrs) behind.add(a.toLowerCase());
    add(d, l.ip6addrs);
    const duid = l.duid?.toLowerCase();
    if (duid !== undefined && duid !== '' && !d.duids.includes(duid)) d.duids.push(duid);
  }
  for (const [mac, h] of Object.entries(hints)) {
    const d = devices.get(clientMac(mac));
    if (d === undefined) continue;
    add(
      d,
      (h.ip6addrs ?? []).filter((a) => !behind.has(a.toLowerCase())),
    );
  }
  for (const d of devices.values()) {
    const global = new Set(globalIpv6(d.ipv6));
    d.ipv6 = [...d.ipv6.filter((a) => global.has(a)), ...d.ipv6.filter((a) => !global.has(a))];
  }
}

export async function loadClients(): Promise<ClientsData> {
  const [leases, hints, neighbors, aps, wired, dhcp, network, milkflint] = await Promise.all([
    getDhcpLeases().catch(() => ({ v4: [], v6: [] })),
    getHostHints().catch(() => ({})),
    getNeighbors().catch(() => undefined),
    getAccessPoints().catch(() => undefined),
    call('milkflint.devices', 'links', {}).catch(() => undefined),
    getConfig('dhcp'),
    getConfig('network'),
    // the guest networks' and subnets' labels
    getConfig('milkflint').catch((): Section[] => []),
  ]);
  const { served: networks, unserved } = routerNetworks(network, dhcp, milkflint);
  const labels = extraLabels(milkflint);
  const hosts = dhcp.filter((s) => s['.type'] === 'host');

  const devices = new Map<string, Device>();
  const get = (mac: string): Device => {
    const key = clientMac(mac);
    let d = devices.get(key);
    if (d === undefined) {
      d = {
        mac: key,
        name: undefined,
        ip: undefined,
        now: undefined,
        leases: [],
        ipv6: [],
        duids: [],
        wifi: undefined,
        wired: undefined,
        online: false,
        leaseExpires: undefined,
        hosts: [],
        fixed: [],
      };
      devices.set(key, d);
    }
    return d;
  };

  // Devices that answered recently on the router's networks. (The router's
  // own addresses and anything outside them, like the WAN gateway, aren't
  // clients.)
  const answers = new Map<string, Answer>();
  // A static client on a MilkFlint subnet can be active with DHCP off.
  const inside = [...networks, ...unserved.filter((n) => isExtraNetwork(n.name))];
  const viaWifi = new Set<string>();
  const checkVia = new Map(
    network.filter((s) => s['.type'] === 'interface' && str(s, 'proto') === 'static').map((s) => [s['.name'], str(s, 'device')]),
  );
  for (const n of neighbors ?? []) {
    if (networkOf(n.ip, inside) === undefined || !validClientMac(clientMac(n.mac))) continue;
    const d = get(n.mac);
    const active = isReachable(n);
    if (active) {
      d.online = true;
      if (n.via_wifi === true) viaWifi.add(d.mac);
    }
    // one that was on another network before may still be listed there
    if (active || answers.get(n.ip)?.active !== true) answers.set(n.ip, { mac: d.mac, active, answered: n.answered });
  }
  for (const [mac, h] of Object.entries(hints)) {
    const d = devices.get(clientMac(mac));
    if (d !== undefined) d.name = hintName(h) ?? d.name;
  }
  // the newest first: one that never runs out, then the most time left
  const left = (e: number | false | undefined): number => (e === false ? Infinity : (e ?? 0));
  const expires = new Map<string, number | undefined>();
  const newest = [...leases.v4].sort((a, b) => left(b.expires) - left(a.expires));
  for (const l of newest) {
    const d = get(l.macaddr);
    d.name = l.hostname ?? d.name;
    if (l.ipaddr === undefined) continue;
    d.leases.push(l.ipaddr);
    if (!expires.has(`${d.mac} ${l.ipaddr}`)) expires.set(`${d.mac} ${l.ipaddr}`, l.expires === false ? undefined : l.expires);
  }
  const wifiIncomplete = aps === undefined || aps.some((ap) => ap.incomplete === true);
  for (const ap of aps ?? []) {
    for (const s of ap.stations) {
      const d = get(s.mac);
      d.online = true;
      d.wifi = {
        band: bandOf(ap.info?.frequency),
        ssid: ap.ssid,
        signal: s.signal_avg ?? s.signal,
        snr: stationSnr(s, ap.info?.noise),
        rate: s.tx?.rate === undefined ? undefined : s.tx.rate * 1000,
        connected: s.connected_time,
        subnet: s.network === undefined ? undefined : networkLabel(s.network, labels),
      };
    }
  }
  for (const host of hosts) {
    for (const mac of list(host, 'mac')) {
      const d = get(mac);
      if (!d.hosts.includes(host)) d.hosts.push(host);
    }
  }
  const itself = new Set([...answers.values()].filter((a) => a.active).map((a) => a.mac));
  const holders = holdersOf(
    answers,
    newest,
    hosts,
    (mac) => devices.get(mac)?.wifi !== undefined || viaWifi.has(mac),
    (mac) => devices.get(mac)?.wifi !== undefined || itself.has(mac) || wired?.devices[mac]?.recent === true,
  );
  // a name the router only looked up by an address behind a repeater is that device's as well
  for (const { mac, through } of holders.values()) {
    if (through === undefined) continue;
    const own = newest.some((l) => clientMac(l.macaddr) === through && l.hostname !== undefined);
    const names = [get(mac).name, ...get(mac).hosts.map((h) => str(h, 'name'))].map((n) => n?.toLowerCase());
    const repeater = get(through);
    if (!own && names.includes(repeater.name?.toLowerCase())) repeater.name = undefined;
  }
  for (const d of devices.values()) {
    const its = [...holders].filter(([, h]) => h.mac === d.mac);
    const live = its.filter(([, h]) => h.live).map(([ip]) => ip);
    if (live.length > 0) d.online = true;
    // A learned port can outlive a client by minutes. Only recent source
    // traffic counts, and association always wins when a device moves to Wi-Fi.
    const link = wired?.devices[d.mac];
    if (link?.recent === true) d.online = true;
    // A lease can outlive an IP change. Never attribute another live
    // device's address to this MAC just because its lease hasn't expired.
    const other = (ip: string): string | undefined => {
      const h = holders.get(ip);
      return h?.live === true && h.mac !== d.mac ? h.mac : undefined;
    };
    // Behind a repeater only the address that answered itself says anything.
    const through = live.some((ip) => holders.get(ip)?.through !== undefined);
    d.now = currentAddress(
      d.leases.filter((ip) => (through ? live.includes(ip) : other(ip) === undefined)),
      live,
      its.at(-1)?.[0],
      inside,
    );
    d.leaseExpires = d.now === undefined ? undefined : expires.get(`${d.mac} ${d.now}`);
    d.fixed = addressLines(d.hosts, networks).map((l) => l.ip);
    // one online keeps the address it has now (it moves at its next renewal, or on another network not at all)
    d.ip = shownAddress(d, networks);
    const by = [d.now, d.ip].map((ip) => its.find(([x]) => x === ip)?.[1].through).find((mac) => mac !== undefined);
    if (by !== undefined) d.behind = { mac: by, name: undefined, band: devices.get(by)?.wifi?.band };
    if (
      (!d.online && (neighbors === undefined || d.behind !== undefined)) ||
      ((wifiIncomplete || viaWifi.has(d.mac)) && d.wifi === undefined && d.behind === undefined && link?.recent !== true)
    )
      d.unknown = true;
    d.wired = d.online && d.wifi === undefined && d.behind === undefined && d.unknown !== true ? link : undefined;
    // the name you gave it wins
    for (const h of d.hosts) {
      const given = str(h, 'name');
      if (given !== undefined && given !== '') {
        d.name = given;
        break;
      }
    }
    if (d.ip !== undefined) {
      const taken = other(d.ip);
      if (taken !== undefined) d.otherMac = taken;
      const local = networkOf(d.ip, inside);
      if (local !== undefined && local.gateway !== d.ip && isPrivateIpv4(ipToInt(d.ip) ?? 0)) {
        const via = checkVia.get(local.name);
        if (via !== undefined && via !== '') d.checkVia = via;
      }
    }
  }
  for (const d of devices.values()) if (d.behind !== undefined) d.behind.name = devices.get(d.behind.mac)?.name;
  addIpv6(devices, leases.v6, hints);

  const sorted = [...devices.values()].sort((a, b) => {
    if (a.online !== b.online) return a.online ? -1 : 1;
    return (ipToInt(a.ip ?? '') ?? 1e10) - (ipToInt(b.ip ?? '') ?? 1e10);
  });
  const lanDhcp = dhcp.some((s) => localPool(s) && (str(s, 'interface') ?? s['.name']) === 'lan');
  return { devices: sorted, networks, unserved, hosts, lanDhcp };
}

/** The devices' speed limits, and what the sheet says beside them: the configs a subnet's limit and hardware offloading are in. */
export interface LimitsData {
  limits: Map<string, DeviceLimit>;
  network: Section[];
  sqm: Section[];
  milkflint: Section[];
  firewall: Section[];
  /** the firewall's hardware flow offloading is on */
  hwOffload: boolean;
}

export async function loadLimits(): Promise<LimitsData> {
  const [milkflint, network, sqm, firewall] = await Promise.all([
    getConfig('milkflint').catch(emptyIfMissing),
    getConfig('network'),
    // a firmware without SQM has no config
    getConfig('sqm').catch(emptyIfMissing),
    getConfig('firewall'),
  ]);
  return { limits: readLimits(milkflint), network, sqm, milkflint, firewall, hwOffload: hwOffloadOn(firewall) };
}
