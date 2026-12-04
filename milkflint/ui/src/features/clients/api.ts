// Every device the router knows of, from what it already keeps: DHCP leases
// (IPv4 and DHCPv6), the neighbour table, the host hints, the Wi-Fi stations
// and the DHCP host sections (names and reserved addresses).
import {
  getDhcpLeases,
  getHostHints,
  getNeighbors,
  globalIpv6,
  type HostHints,
  hintName,
  inSubnet,
  ipToInt,
  isReachable,
  type Lease6,
  prefixLength,
} from '@/lib/api/network';
import { getConfig, list, type Section, str } from '@/lib/api/uci';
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

export interface ClientsData {
  devices: Device[];
  routerIp: string;
  prefix: number;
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
  const lan = network.find((s) => s['.name'] === 'lan');
  const routerIp = str(lan, 'ipaddr')?.split('/')[0] ?? '192.168.1.1';
  const prefix =
    str(lan, 'ipaddr')?.includes('/') === true ? Number(str(lan, 'ipaddr')?.split('/')[1]) : prefixLength(str(lan, 'netmask'));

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

  // Devices that answered recently on the LAN. (The router's own addresses
  // and anything outside the LAN, like the WAN gateway, aren't clients.)
  for (const n of neighbors) {
    if (!inSubnet(n.ip, routerIp, prefix) || n.ip === routerIp) continue;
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
      d.ip = str(host, 'ip') ?? d.ip;
    }
  }
  addIpv6(devices, leases.v6, hints);

  const sorted = [...devices.values()].sort((a, b) => {
    if (a.online !== b.online) return a.online ? -1 : 1;
    return (ipToInt(a.ip ?? '') ?? 1e10) - (ipToInt(b.ip ?? '') ?? 1e10);
  });
  return { devices: sorted, routerIp, prefix };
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
