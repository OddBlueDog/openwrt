import { deviceName } from '@/features/clients/model';
import { getConfig, list, type Section, str } from '@/lib/api/uci';
import {
  clientMac,
  getDhcpLeases,
  getHostHints,
  getNeighbors,
  type HostHints,
  isReachable,
  type Lease,
  type Lease6,
  type Neighbor,
} from '@/lib/api/network';

/** Device names by MAC (lower case): its dhcp host entry's, else its lease's, else the hint's (clients/model.ts, deviceName). */
export function namesFrom(
  given: Map<string, string | undefined>,
  leased: Map<string, string | undefined>,
  hinted: Map<string, string | undefined>,
): Map<string, string> {
  const lower = (m: Map<string, string | undefined>) => new Map([...m].map(([k, v]) => [clientMac(k), v] as const));
  const g = lower(given);
  const l = lower(leased);
  const h = lower(hinted);
  const names = new Map<string, string>();
  for (const mac of new Set([...g.keys(), ...l.keys(), ...h.keys()])) {
    const name = deviceName(g.get(mac), l.get(mac), h.get(mac));
    if (name !== undefined) names.set(mac, name);
  }
  return names;
}

/** Lease hostnames by MAC: IPv6 first, so an IPv4 name wins, and a lease with no name never erases one. */
export function leasedNames(v4: readonly Lease[], v6: readonly Lease6[]): Map<string, string | undefined> {
  const leased = new Map<string, string | undefined>();
  for (const l of [...v6, ...v4]) {
    if (l.hostname !== undefined && l.hostname !== '' && l.macaddr !== undefined) leased.set(clientMac(l.macaddr), l.hostname);
  }
  return leased;
}

/**
 * The names you gave devices, by MAC (lower case): a device's first host
 * section with one (it has a section on each network it has a fixed
 * address on, and one without a name never erases another's).
 */
export function givenNames(dhcp: readonly Section[]): Map<string, string> {
  const given = new Map<string, string>();
  for (const h of dhcp) {
    const name = str(h, 'name');
    if (h['.type'] !== 'host' || name === undefined || name === '') continue;
    for (const mac of list(h, 'mac').map(clientMac)) if (!given.has(mac)) given.set(mac, name);
  }
  return given;
}

/** The names from what the router said: its leases, host hints and dhcp config. */
export function namesFromRouter(
  leases: { v4: readonly Lease[]; v6: readonly Lease6[] },
  hints: HostHints,
  dhcp: readonly Section[],
): Map<string, string> {
  const given = new Map<string, string | undefined>(givenNames(dhcp));
  const hinted = new Map(Object.entries(hints).map(([mac, h]) => [mac, h.name] as const));
  return namesFrom(given, leasedNames(leases.v4, leases.v6), hinted);
}

/** Device names by MAC (lower case), as All devices finds them. */
export async function loadNames(): Promise<Map<string, string>> {
  const [leases, hints, dhcp] = await Promise.all([
    getDhcpLeases().catch(() => ({ v4: [] as Lease[], v6: [] as Lease6[] })),
    getHostHints().catch((): HostHints => ({})),
    getConfig('dhcp').catch(() => []),
  ]);
  return namesFromRouter(leases, hints, dhcp);
}

/** Who an address belongs to: the device's MAC and its name, where known. */
export interface AddressName {
  mac?: string;
  name?: string;
  /** another device's, which has its lease: `mac` is the Wi-Fi repeater's that answers for it (frameAddressNamesFrom) */
  leasedTo?: { mac: string; name?: string };
}

/** Canonical address (IPv6 lower case, compressed) -> its device, from hints first, then leases, then neighbours. */
export function addressNamesFrom(
  hints: HostHints,
  v4: Lease[],
  v6: Lease6[],
  neighbors: Neighbor[],
  names: Map<string, string>,
): Map<string, AddressName> {
  const out = new Map<string, AddressName>();
  const add = (addr: string | undefined, rawMac: string | undefined) => {
    if (addr === undefined || addr === '' || rawMac === undefined || rawMac === '' || out.has(addr)) return;
    const mac = clientMac(rawMac);
    const name = names.get(mac);
    out.set(addr, name === undefined ? { mac } : { mac, name });
  };
  for (const [mac, h] of Object.entries(hints)) {
    for (const a of [...(h.ipaddrs ?? []), ...(h.ip6addrs ?? [])]) add(a, mac);
  }
  for (const l of v4) add(l.ipaddr, l.macaddr);
  for (const l of v6) for (const a of l.ip6addrs) add(a, l.macaddr);
  for (const n of neighbors) add(n.ip, n.mac);
  return out;
}

/**
 * As addressNamesFrom, for when the MAC is matched against the frames a
 * device sends (a firewall or priority rule by MAC) and not only shown: the
 * MAC of the address in the neighbour table first, as that is who answers for
 * it on the wire, then a DHCPv4 lease's and a hint's IPv4 addresses (the
 * hardware address the device asked with).
 *
 * A DHCPv6 lease has no hardware address. Its MAC is worked out from the
 * client's identifier (DUID), which a computer makes once from one of its
 * adapters and uses on all of them: a laptop on Wi-Fi can lease under its
 * Ethernet port's. So a hint's IPv6 addresses and a DHCPv6 lease's count only
 * for a MAC also seen one of the ways above. Under a MAC known from an
 * identifier alone they are left out, and the device has one entry, not two.
 *
 * Nor is a MAC seen by the lease of an address another one answers for: behind
 * a Wi-Fi repeater that puts its own MAC on them, a device's own never reaches
 * the router. The address says whose lease it is, so that it isn't taken for
 * the repeater's own, nor the device's name for the repeater's.
 */
export function frameAddressNamesFrom(
  hints: HostHints,
  v4: Lease[],
  v6: Lease6[],
  neighbors: Neighbor[],
  names: Map<string, string>,
): Map<string, AddressName> {
  const out = new Map<string, AddressName>();
  const seen = new Set<string>();
  const add = (addr: string | undefined, rawMac: string | undefined, onWire: boolean) => {
    if (addr === undefined || addr === '' || rawMac === undefined || rawMac === '') return;
    const mac = clientMac(rawMac);
    const held = out.get(addr);
    if (!onWire && !seen.has(mac)) return;
    if (held === undefined || held.mac === mac) seen.add(mac);
    if (held !== undefined) return;
    const name = names.get(mac);
    out.set(addr, name === undefined ? { mac } : { mac, name });
  };
  for (const n of neighbors) add(n.ip, n.mac, true);
  for (const l of v4) add(l.ipaddr, l.macaddr, true);
  for (const [mac, h] of Object.entries(hints)) for (const a of h.ipaddrs ?? []) add(a, mac, true);
  for (const [mac, h] of Object.entries(hints)) for (const a of h.ip6addrs ?? []) add(a, mac, false);
  for (const l of v6) for (const a of l.ip6addrs) add(a, l.macaddr, false);

  // Whose lease an address is that another MAC on Wi-Fi answers for. An IPv6
  // lease says so only beside an IPv4 one: its own MAC may be another adapter's.
  const viaWifi = new Set(neighbors.filter((n) => n.via_wifi === true).map((n) => n.ip));
  const itself = new Set(neighbors.filter(isReachable).map((n) => clientMac(n.mac)));
  const repeaters = new Map<string, string>();
  for (const l of [...v4, ...v6.flatMap((d) => d.ip6addrs.map((ipaddr) => ({ ...d, ipaddr })))]) {
    const held = out.get(l.ipaddr ?? '');
    const mac = clientMac(l.macaddr ?? '');
    if (held?.mac === undefined || mac === '' || held.mac === mac || itself.has(mac)) continue;
    if (!viaWifi.has(l.ipaddr ?? '') && repeaters.get(mac) !== held.mac) continue;
    repeaters.set(mac, held.mac);
    const name = names.get(mac);
    held.leasedTo ??= name === undefined ? { mac } : { mac, name };
  }
  // the name looked up for the repeater can be that of what's behind it
  for (const info of out.values())
    for (const [mac, repeater] of repeaters)
      if (info.mac === repeater && info.name?.toLowerCase() === names.get(mac)?.toLowerCase()) delete info.name;
  return out;
}

async function routerNames(): Promise<[HostHints, Lease[], Lease6[], Neighbor[], Map<string, string>]> {
  const [leases, hints, neighbors, dhcp] = await Promise.all([
    getDhcpLeases().catch(() => ({ v4: [] as Lease[], v6: [] as Lease6[] })),
    getHostHints().catch((): HostHints => ({})),
    getNeighbors().catch((): Neighbor[] => []),
    getConfig('dhcp').catch(() => []),
  ]);
  return [hints, leases.v4, leases.v6, neighbors, namesFromRouter(leases, hints, dhcp)];
}

/** Address -> its device by the MAC its frames carry (frameAddressNamesFrom). */
export async function loadFrameAddressNames(): Promise<Map<string, AddressName>> {
  return frameAddressNamesFrom(...(await routerNames()));
}

export async function loadAddressNames(): Promise<Map<string, AddressName>> {
  return addressNamesFrom(...(await routerNames()));
}
