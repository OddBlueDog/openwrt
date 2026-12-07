// Every device the router knows of, from what it already keeps: DHCP leases
// (IPv4 and DHCPv6), the neighbour table, the host hints, the Wi-Fi stations
// and the DHCP host sections (names and reserved addresses). And the
// networks it hands addresses out on (the main one, guest networks,
// subnets), and devices that have left forgotten.
import {
  getDhcpLeases,
  getHostHints,
  getNeighbors,
  globalIpv6,
  type HostHints,
  hintName,
  ifaceAddress,
  inSubnet,
  ipToInt,
  isReachable,
  type Lease6,
  prefixLength,
} from '@/lib/api/network';
import { bool, getConfig, list, type Section, str } from '@/lib/api/uci';
import { call } from '@/lib/ubus';
import { bandOf, getAccessPoints, stationSnr } from '@/lib/api/wireless';
import { type DeviceLimit, hwOffloadOn, readLimits } from './limits';

export interface Device {
  mac: string;
  name: string | undefined;
  ip: string | undefined;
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
      }
    | undefined;
  online: boolean;
  /** seconds left on its DHCP lease */
  leaseExpires: number | undefined;
  reservation: Section | undefined;
}

/** A network the router hands addresses out on: its name (the interface), the router's address on it, and its size. */
export interface Network {
  name: string;
  ip: string;
  prefix: number;
}

export interface ClientsData {
  devices: Device[];
  /** the main network first, then the guest networks and subnets with DHCP on */
  networks: Network[];
}

/**
 * The networks the router hands addresses out on: the main one (LAN) always
 * first, as the page has always taken it, then every other interface with
 * an IPv4 address of its own and a DHCP pool that isn't switched off
 * (guest networks, Subnets & VLANs' subnets, LuCI's). dnsmasq gives a
 * reserved address on whichever of them the device joins.
 */
export function servedNetworks(network: readonly Section[], dhcp: readonly Section[]): Network[] {
  const lan = network.find((s) => s['.name'] === 'lan');
  const lanAddr = str(lan, 'ipaddr');
  const main: Network = {
    name: 'lan',
    ip: lanAddr?.split('/')[0] ?? '192.168.1.1',
    prefix: lanAddr?.includes('/') === true ? Number(lanAddr.split('/')[1]) : prefixLength(str(lan, 'netmask')),
  };
  const others = dhcp.flatMap((pool): Network[] => {
    const name = str(pool, 'interface');
    if (pool['.type'] !== 'dhcp' || name === undefined || name === 'lan' || bool(pool, 'ignore')) return [];
    const iface = network.find((s) => s['.type'] === 'interface' && s['.name'] === name);
    if (str(iface, 'proto') !== 'static') return [];
    const a = ifaceAddress(list(iface, 'ipaddr')[0], str(iface, 'netmask'));
    if (a === undefined || ipToInt(a.ip) === undefined || !(a.prefix >= 8 && a.prefix <= 30)) return [];
    return [{ name, ip: a.ip, prefix: a.prefix }];
  });
  return [main, ...others];
}

/** The network `ip` is a device's address on, if any (the router's own addresses aren't). */
export function networkOf(ip: string | undefined, networks: readonly Network[]): Network | undefined {
  if (ip === undefined) return undefined;
  return networks.find((n) => inSubnet(ip, n.ip, n.prefix) && ip !== n.ip);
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
 * names and reservations are UCI's (editChanges, forgetChanges).
 */
export function forgetDevices(macs: readonly string[]): Promise<Forgot> {
  return call('milkflint.devices', 'forget', { macs: [...macs] });
}

/**
 * Gives the devices their IPv6 addresses and DUIDs: their DHCPv6 leases'
 * and the addresses the router has seen them use (SLAAC), link-local ones
 * left out. A lease goes to the device the neighbour table saw with one of
 * its addresses (the MAC it uses now), else to the MAC luci-rpc gave it; a
 * lease for neither adds no device.
 */
export function addIpv6(devices: ReadonlyMap<string, Device>, v6: readonly Lease6[], hints: HostHints): void {
  const add = (d: Device, addrs: readonly string[]): void => {
    for (const a of addrs) {
      const lower = a.toLowerCase();
      if (!/^fe[89ab]/.test(lower) && !d.ipv6.includes(lower)) d.ipv6.push(lower);
    }
  };
  const macOf = new Map<string, string>();
  for (const [mac, h] of Object.entries(hints)) for (const a of h.ip6addrs ?? []) macOf.set(a.toLowerCase(), mac.toLowerCase());
  for (const l of v6) {
    const mac = l.ip6addrs.map((a) => macOf.get(a.toLowerCase())).find((m) => m !== undefined) ?? l.macaddr?.toLowerCase();
    const d = mac === undefined ? undefined : devices.get(mac);
    if (d === undefined) continue;
    add(d, l.ip6addrs);
    const duid = l.duid?.toLowerCase();
    if (duid !== undefined && duid !== '' && !d.duids.includes(duid)) d.duids.push(duid);
  }
  for (const [mac, h] of Object.entries(hints)) {
    const d = devices.get(mac.toLowerCase());
    if (d !== undefined) add(d, h.ip6addrs ?? []);
  }
  for (const d of devices.values()) {
    const global = new Set(globalIpv6(d.ipv6));
    d.ipv6 = [...d.ipv6.filter((a) => global.has(a)), ...d.ipv6.filter((a) => !global.has(a))];
  }
}

export async function loadClients(): Promise<ClientsData> {
  const [leases, hints, neighbors, aps, dhcp, network] = await Promise.all([
    getDhcpLeases().catch(() => ({ v4: [], v6: [] })),
    getHostHints().catch(() => ({})),
    getNeighbors().catch(() => []),
    getAccessPoints().catch(() => []),
    getConfig('dhcp'),
    getConfig('network'),
  ]);
  const networks = servedNetworks(network, dhcp);

  const devices = new Map<string, Device>();
  const get = (mac: string): Device => {
    const key = mac.toLowerCase();
    let d = devices.get(key);
    if (d === undefined) {
      d = {
        mac: key,
        name: undefined,
        ip: undefined,
        ipv6: [],
        duids: [],
        wifi: undefined,
        online: false,
        leaseExpires: undefined,
        reservation: undefined,
      };
      devices.set(key, d);
    }
    return d;
  };

  // Devices that answered recently on the router's networks. (The router's
  // own addresses and anything outside them, like the WAN gateway, aren't
  // clients.)
  for (const n of neighbors) {
    if (networkOf(n.ip, networks) === undefined) continue;
    const d = get(n.mac);
    d.ip = n.ip;
    if (isReachable(n)) d.online = true;
  }
  for (const [mac, h] of Object.entries(hints)) {
    const d = devices.get(mac.toLowerCase());
    if (d !== undefined) d.name = hintName(h) ?? d.name;
  }
  for (const l of leases.v4) {
    const d = get(l.macaddr);
    d.name = l.hostname ?? d.name;
    d.ip = l.ipaddr ?? d.ip;
    d.leaseExpires = l.expires === false ? undefined : l.expires;
  }
  for (const ap of aps) {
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
      };
    }
  }
  for (const host of dhcp.filter((s) => s['.type'] === 'host')) {
    for (const mac of list(host, 'mac')) {
      const d = get(mac);
      d.reservation = host;
      d.name = str(host, 'name') ?? d.name;
      // one online keeps the address it has now (it moves at its next renewal, or on another network not at all)
      if (!d.online || d.ip === undefined) d.ip = str(host, 'ip') ?? d.ip;
    }
  }
  addIpv6(devices, leases.v6, hints);

  const sorted = [...devices.values()].sort((a, b) => {
    if (a.online !== b.online) return a.online ? -1 : 1;
    return (ipToInt(a.ip ?? '') ?? 1e10) - (ipToInt(b.ip ?? '') ?? 1e10);
  });
  return { devices: sorted, networks };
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
    getConfig('milkflint').catch(() => []),
    getConfig('network'),
    // a firmware without SQM has no config
    getConfig('sqm').catch(() => []),
    getConfig('firewall'),
  ]);
  return { limits: readLimits(milkflint), network, sqm, milkflint, firewall, hwOffload: hwOffloadOn(firewall) };
}
