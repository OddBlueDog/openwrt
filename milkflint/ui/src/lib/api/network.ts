import { tx } from '@/i18n/core';
import { z } from 'zod';
import { isIpv4, isMac } from '@/lib/schemas';
import { call } from '@/lib/ubus';

const address = z.object({ address: z.string(), mask: z.number() });

const interfaceSchema = z.object({
  interface: z.string(),
  up: z.boolean(),
  pending: z.boolean().optional(),
  available: z.boolean().optional(),
  uptime: z.number().optional(),
  l3_device: z.string().optional(),
  device: z.string().optional(),
  proto: z.string(),
  'ipv4-address': z.array(address).optional(),
  'ipv6-address': z.array(address).optional(),
  'ipv6-prefix': z.array(address.loose()).optional(),
  'ipv6-prefix-assignment': z.array(address.loose()).optional(),
  route: z.array(z.object({ target: z.string(), mask: z.number(), nexthop: z.string() }).loose()).optional(),
  'dns-server': z.array(z.string()).optional(),
  errors: z.array(z.object({ code: z.string() }).loose()).optional(),
});
export type NetworkInterface = z.output<typeof interfaceSchema>;

/** Why a PPPoE connection is down, from the code OpenWrt's ppp script reports. */
export const PPP_ERRORS: Readonly<Record<string, string>> = {
  get AUTH_TOPEER_FAILED(): string {
    return tx('api', 'network.yourProviderRefusedTheUsernameOrPassword');
  },
  get CONNECT_FAILED(): string {
    return tx('api', 'network.noPPPoEServerAnsweredCheckTheWAN');
  },
  get PEER_AUTH_FAILED(): string {
    return tx('api', 'network.yourProvidersServerDidntProveWhoIt');
  },
  get NEGOTIATION_FAILED(): string {
    return tx('api', 'network.yourProviderAnsweredButTheConnectionSettings');
  },
  get PEER_DEAD(): string {
    return tx('api', 'network.yourProviderStoppedAnswering');
  },
  get HANGUP(): string {
    return tx('api', 'network.yourProviderEndedTheConnection');
  },
};

/** The code a stop leaves on an interface (pppd's): not something gone wrong. */
export const USER_REQUEST = 'USER_REQUEST';

/**
 * A modem may have its own static addresses and dynamic _4 or _6 children.
 * Keep both families visible under the modem's name, including their routes.
 */
export function withModemAddresses(interfaces: NetworkInterface[]): NetworkInterface[] {
  return interfaces.map((i) => {
    if (i.proto !== 'qmi' && i.proto !== 'mbim') return i;
    const children = interfaces.filter((x) => x.up && (x.interface === `${i.interface}_4` || x.interface === `${i.interface}_6`));
    if (children.length === 0) return i;
    const all = [i, ...children];
    return {
      ...i,
      'ipv4-address': all.flatMap((x) => x['ipv4-address'] ?? []),
      'ipv6-address': all.flatMap((x) => x['ipv6-address'] ?? []),
      'ipv6-prefix': all.flatMap((x) => x['ipv6-prefix'] ?? []),
      route: all.flatMap((x) => x.route ?? []),
      'dns-server': [...new Set(all.flatMap((x) => x['dns-server'] ?? []))],
    };
  });
}

export async function getInterfaces(): Promise<NetworkInterface[]> {
  const r = await call('network.interface', 'dump', {}, z.object({ interface: z.array(interfaceSchema) }));
  return withModemAddresses(r.interface);
}

const deviceSchema = z.object({
  type: z.string().optional(),
  /** "dsa" for a switch port */
  devtype: z.string().optional(),
  up: z.boolean().optional(),
  carrier: z.boolean().optional(),
  /** the link's speed and duplex, e.g. "1000F" (only while it has a link) */
  speed: z.string().optional(),
  /** the speeds the port can do, e.g. "2500baseT-F" */
  'link-supported': z.array(z.string()).optional(),
  /** the speeds it offers: all of those, unless it's set to one */
  'link-advertising': z.array(z.string()).optional(),
  /** the speeds the device at the other end of the cable offered */
  'link-partner-advertising': z.array(z.string()).optional(),
  macaddr: z.string().optional(),
  mtu: z.number().optional(),
  'bridge-members': z.array(z.string()).optional(),
  /** a VLAN-filtering bridge's VLANs now: each one's ports as netifd lists them ("lan1:*", "lan2:t", "lan3") */
  'bridge-vlans': z
    .array(z.object({ id: z.number(), local: z.boolean().optional(), ports: z.array(z.string()) }).loose())
    .optional(),
  statistics: z
    .object({
      rx_bytes: z.number(),
      tx_bytes: z.number(),
      rx_packets: z.number().optional(),
      tx_packets: z.number().optional(),
      rx_errors: z.number().optional(),
      tx_errors: z.number().optional(),
      rx_dropped: z.number().optional(),
      tx_dropped: z.number().optional(),
    })
    .loose()
    .optional(),
});
export type NetworkDevice = z.output<typeof deviceSchema>;

export function getDevices(): Promise<Record<string, NetworkDevice>> {
  return call('network.device', 'status', {}, z.record(z.string(), deviceSchema));
}

const portSchema = z.object({ role: z.string(), device: z.string() });
export type BuiltinPort = z.output<typeof portSchema>;

/** The router's own Ethernet ports (its board's list, as LuCI's port status reads it): "lan1"…, and the WAN port. */
export function getBuiltinPorts(): Promise<BuiltinPort[]> {
  return call('luci', 'getBuiltinEthernetPorts', {}, z.object({ result: z.array(portSchema) })).then((r) => r.result);
}

// luci-rpc's lease times: seconds left (0 or less: expired), or false for a lease that never ends.
const expiresSchema = z.union([z.number(), z.literal(false)]).optional();
const leaseSchema = z.object({
  hostname: z.string().optional(),
  macaddr: z.string(),
  ipaddr: z.string().optional(),
  expires: expiresSchema,
});
const lease6Schema = z.object({
  hostname: z.string().optional(),
  macaddr: z.string().optional(),
  duid: z.string().optional(),
  ip6addr: z.string().optional(),
  ip6addrs: z.array(z.string()).optional(),
  expires: expiresSchema,
});
const leasesSchema = z
  .object({ dhcp_leases: z.array(leaseSchema.loose()).optional(), dhcp6_leases: z.array(lease6Schema.loose()).optional() })
  .loose();

export interface Lease {
  hostname?: string;
  macaddr: string;
  ipaddr?: string;
  expires?: number | false;
}
/** A DHCPv6 lease; its addresses come without the "/128" luci-rpc adds. */
export interface Lease6 {
  hostname?: string;
  macaddr?: string;
  duid?: string;
  ip6addrs: string[];
  expires?: number | false;
}

function without128(a: string): string {
  return a.endsWith('/128') ? a.slice(0, -4) : a;
}

/** luci-rpc's getDHCPLeases answer as the UI uses it: IPv4 and DHCPv6 leases. */
export function leasesFrom(raw: unknown): { v4: Lease[]; v6: Lease6[] } {
  const r = leasesSchema.parse(raw);
  const v4 = (r.dhcp_leases ?? []).map((l): Lease => {
    const out: Lease = { macaddr: l.macaddr };
    if (l.hostname !== undefined) out.hostname = l.hostname;
    if (l.ipaddr !== undefined) out.ipaddr = l.ipaddr;
    if (l.expires !== undefined) out.expires = l.expires;
    return out;
  });
  const v6 = (r.dhcp6_leases ?? []).map((l): Lease6 => {
    const raws = l.ip6addrs ?? (l.ip6addr === undefined ? [] : [l.ip6addr]);
    const out: Lease6 = { ip6addrs: raws.map(without128) };
    if (l.hostname !== undefined) out.hostname = l.hostname;
    if (l.macaddr !== undefined) out.macaddr = l.macaddr;
    if (l.duid !== undefined) out.duid = l.duid;
    if (l.expires !== undefined) out.expires = l.expires;
    return out;
  });
  return { v4, v6 };
}

/** DHCP leases (dnsmasq and odhcpd), with the hostnames devices sent. */
export function getDhcpLeases(): Promise<{ v4: Lease[]; v6: Lease6[] }> {
  return call('luci-rpc', 'getDHCPLeases', {}, z.unknown()).then(leasesFrom);
}

/** DHCPv4 leases (dnsmasq), with the hostnames devices sent. */
export function getLeases(): Promise<Lease[]> {
  return getDhcpLeases().then((l) => l.v4);
}

/** Interface name -> its IPv4 address with prefix, e.g. "192.168.1.1/24". */
export function ipv4(iface: NetworkInterface | undefined): string | undefined {
  const a = iface?.['ipv4-address']?.[0];
  return a === undefined ? undefined : `${a.address}/${String(a.mask)}`;
}

const neighborSchema = z.object({
  ip: z.string(),
  mac: z.string(),
  dev: z.string(),
  state: z.number(),
  // Newer routers also check the age of the confirmation and bridge traffic.
  active: z.boolean().optional(),
  // Seconds since this very address last answered, whatever else is heard from its MAC.
  answered: z.number().nullish(),
  // A radio may have learned this MAC before the station lists catch up.
  via_wifi: z.boolean().optional(),
});
export type Neighbor = z.output<typeof neighborSchema>;

/** IPv4 neighbours from the kernel, with their reachability state. */
export function getNeighbors(): Promise<Neighbor[]> {
  return call('milkflint', 'neighbors', {}, z.object({ neighbors: z.array(neighborSchema) })).then((r) => r.neighbors);
}

// Linux NUD_* states: answered recently (or being checked right now).
const NUD_REACHABLE = 0x02;
const NUD_DELAY = 0x08;
const NUD_PROBE = 0x10;

export function isReachable(n: Neighbor): boolean {
  return n.active ?? (n.state & (NUD_REACHABLE | NUD_DELAY | NUD_PROBE)) !== 0;
}

const hintSchema = z.object({
  name: z.string().optional(),
  ipaddrs: z.array(z.string()).optional(),
  ip6addrs: z.array(z.string()).optional(),
});
export type HostHint = z.output<typeof hintSchema>;
export type HostHints = Record<string, HostHint>;

/** MAC -> names and addresses the router knows (neighbours, leases, /etc/ethers). */
export function getHostHints(): Promise<HostHints> {
  return call('luci-rpc', 'getHostHints', {}, z.record(z.string(), hintSchema));
}

/** A hint's name without the local domain: "iPhone.lan" -> "iPhone". */
export function hintName(h: HostHint | undefined): string | undefined {
  const name = h?.name?.split('.')[0];
  return name === '' ? undefined : name;
}

/** One key for the kernel, Wi-Fi stations and imported DHCP records. */
export const clientMac = (mac: string): string => mac.trim().toLowerCase().replaceAll('-', ':');

/** A single device, including locally administered addresses, never a group. */
export function validClientMac(mac: string): boolean {
  return isMac(mac) && mac !== '00:00:00:00:00:00' && parseInt(mac.slice(0, 2), 16) % 2 === 0;
}

/**
 * A MAC the device made up rather than its maker's (the locally administered
 * bit): phones' and laptops' private Wi-Fi addresses, which say nothing about
 * who made the device.
 */
export function isPrivateMac(mac: string): boolean {
  const first = parseInt(mac.slice(0, 2), 16);
  return !Number.isNaN(first) && (first & 0x02) !== 0;
}

/** Global IPv6 addresses: not link-local (fe80::/10) or unique local (fc00::/7). */
export function globalIpv6(addrs: readonly string[] | undefined): string[] {
  return (addrs ?? []).filter((a) => !/^f[cde]/i.test(a));
}

/**
 * The router's IPv6 on the internet side, from its interfaces (wan6, PPPoE's
 * wan_6, and wan itself): the global address it was given, if any, and the
 * range (prefix) delegated to it for the devices behind it. Many providers
 * give only the range; each is "address/length".
 */
export function wanIpv6(interfaces: readonly (NetworkInterface | undefined)[]): {
  address: string | undefined;
  range: string | undefined;
} {
  const v6 = interfaces.filter((i) => i !== undefined);
  const address = v6.flatMap((i) => i['ipv6-address'] ?? []).find((a) => globalIpv6([a.address]).length > 0);
  const range = v6.flatMap((i) => i['ipv6-prefix'] ?? [])[0];
  return {
    address: address === undefined ? undefined : `${address.address}/${String(address.mask)}`,
    range: range === undefined ? undefined : `${range.address}/${String(range.mask)}`,
  };
}

/**
 * The interfaces wanIpv6 reads, out of netifd's list.
 * When `preferred` is given (e.g. from `resolveUplinks`), those names come first
 * together with their IPv6 siblings (`<name>6` / `<name>_6`), followed by the
 * standard WAN interfaces and any Multi-WAN uplinks (`mfwan_lan*`, `wan_usb*`).
 */
export function wanInterfaces(interfaces: readonly NetworkInterface[], preferred?: readonly string[]): NetworkInterface[] {
  const order: string[] = [];
  const add = (name: string): void => {
    if (!order.includes(name)) order.push(name);
  };
  for (const name of preferred ?? []) {
    add(name);
    if (!name.endsWith('6')) {
      add(`${name}6`);
      add(`${name}_6`);
    }
  }
  for (const name of ['wan6', 'wan_6', 'wan']) add(name);
  for (const i of interfaces) {
    if (/^mfwan_lan\d+(?:6|_6)?$/.test(i.interface) || /^wan_usb(?:_6|_4)?$/.test(i.interface)) add(i.interface);
  }
  return order.flatMap((name) => interfaces.filter((i) => i.interface === name));
}

/** 24 -> "255.255.255.0". */
export function netmaskOf(prefix: number): string {
  return intToIp(prefix === 0 ? 0 : (2 ** 32 - 2 ** (32 - prefix)) >>> 0);
}

/**
 * An interface's first IPv4 address as uci has it: "192.168.1.1/24", or
 * "192.168.1.1" with its size in `netmask` (OpenWrt's own default style).
 * `cidr`: written with the prefix in the address.
 */
export function ifaceAddress(
  ipaddr: string | undefined,
  netmask: string | undefined,
): { ip: string; prefix: number; cidr: boolean } | undefined {
  if (ipaddr === undefined) return undefined;
  const [ip = '', cidr] = ipaddr.split('/');
  return cidr === undefined ? { ip, prefix: prefixLength(netmask), cidr: false } : { ip, prefix: Number(cidr), cidr: true };
}

/** "192.168.1.1" + "255.255.255.0" or "24" -> prefix length. */
export function prefixLength(netmask: string | undefined): number {
  if (netmask === undefined) return 24;
  if (/^\d+$/.test(netmask)) return Number(netmask);
  return netmask
    .split('.')
    .map(
      (o) =>
        Number(o)
          .toString(2)
          .split('')
          .filter((b) => b === '1').length,
    )
    .reduce((a, b) => a + b, 0);
}

/**
 * A dotted IPv4 address as a number, each part read as decimal: for reading
 * what the router has (a saved 192.168.1.020 is 192.168.1.20), not for
 * checking what's typed, which is isIpv4's or ipv4Error's (lib/schemas.ts).
 */
export function ipToInt(ip: string): number | undefined {
  const parts = ip.split('.');
  if (parts.length !== 4) return undefined;
  let n = 0;
  for (const p of parts) {
    if (!/^\d{1,3}$/.test(p)) return undefined;
    const v = Number(p);
    if (v > 255) return undefined;
    n = n * 256 + v;
  }
  return n;
}

export function intToIp(n: number): string {
  return [24, 16, 8, 0].map((s) => String(Math.floor(n / 2 ** s) % 256)).join('.');
}

/** An IPv6 address as written (2001:db8::53, ::ffff:192.0.2.1), as dnsmasq and netifd take it. */
export function isIpv6(v: string): boolean {
  if (!v.includes(':') || !/^[0-9a-f:.]+$/i.test(v)) return false;
  const halves = v.split('::');
  if (halves.length > 2) return false;
  const groups = (s: string): string[] => (s === '' ? [] : s.split(':'));
  const all = [...groups(halves[0] ?? ''), ...groups(halves[1] ?? '')];
  // an IPv4 address may end it, in place of the last two groups (no leading zeros there either)
  const last = all[all.length - 1] ?? '';
  const v4 = last.includes('.');
  if (v4 && !isIpv4(last)) return false;
  const hex = v4 ? all.slice(0, -1) : all;
  if (!hex.every((g) => /^[0-9a-f]{1,4}$/i.test(g))) return false;
  const count = hex.length + (v4 ? 2 : 0);
  return halves.length === 2 ? count <= 7 : count === 8;
}

/** An IPv4 network a page keeps others clear of: an address in it as a number, its prefix length, what it's called. */
export interface NamedRange {
  ip: number;
  prefix: number;
  name: string;
}

/** The IPv4 networks netifd has up, named by their interface, less the interfaces `skip` names. */
export function liveRanges(interfaces: readonly NetworkInterface[], skip: (name: string) => boolean): NamedRange[] {
  return interfaces.flatMap((i) =>
    skip(i.interface)
      ? []
      : (i['ipv4-address'] ?? []).flatMap((a) => {
          const ip = ipToInt(a.address);
          return ip === undefined ? [] : [{ ip, prefix: a.mask, name: i.interface }];
        }),
  );
}

/** Whether two IPv4 networks (an address of each as a number, and its prefix length) share addresses. */
export function overlaps(a: number, aPrefix: number, b: number, bPrefix: number): boolean {
  const block = 2 ** (32 - Math.min(aPrefix, bPrefix));
  return Math.floor(a / block) === Math.floor(b / block);
}

/** Whether `ip` is a usable host address in the subnet of `routerIp`/`prefix`. */
export function inSubnet(ip: string, routerIp: string, prefix: number): boolean {
  const a = ipToInt(ip);
  const r = ipToInt(routerIp);
  if (a === undefined || r === undefined) return false;
  const size = 2 ** (32 - prefix);
  const base = Math.floor(r / size) * size;
  return a > base && a < base + size - 1;
}
