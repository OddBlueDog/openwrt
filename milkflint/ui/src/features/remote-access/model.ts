import { tx } from '@/i18n/core';
// Remote access as the page edits it, and the sections that make it. Two
// servers, either or both on: OpenWrt's own WireGuard interface (wg_in) with
// a peer for each device, and OpenWrt's own OpenVPN (openvpn.ovpn_in) with a
// section for each device, each in a firewall zone of its own. One set of
// switches says what both servers' devices may reach: the internet through
// home, the home network, each guest or VLAN network, the router's settings
// and each other; they get DNS from the router either way. Everything is
// read back from those sections, so a change made in LuCI shows here. Off
// keeps a server's every part (LuCI shows them turned off) and closes its
// port; Remove deletes both.
import { z } from 'zod';
import { awgOptions, awgSchema, validAwg } from '@/lib/api/amneziawg';
import { intToIp, ipToInt, isIpv6, netmaskOf, overlaps, prefixLength } from '@/lib/api/network';
import { formErrors } from '@/lib/form/errors';
import { listText } from '@/lib/format';
import { ipv4Error, isPrivateIpv4, leadingZerosError, looksLikeIpv4 } from '@/lib/schemas';
import { type Owned, reconcile, type Wanted } from '@/lib/api/owned';
import { randomId } from '@/lib/api/openvpn';
import { str, type Section } from '@/lib/api/uci';
import { formatConf, isKey, joinEndpoint } from '@/lib/api/wireguard';
import type { ResolvedUplinks, UplinkStrategy } from '@/lib/api/uplinks';
import { addIntercept, interceptSection } from '../dns/intercept';
import { label as multiWanLabel } from '../multi-wan/model';
import type { ExtraId } from '../networks';
import type { RunningVpn } from '../vpn-running';
import {
  crossForward,
  extraForward,
  otherServer,
  OVPN,
  OVPN_DEVICE_TYPE,
  OVPN_DIR,
  PEER_TYPE,
  SERVER,
  SERVER_FIREWALL,
  SERVER_META,
  type ServerId,
} from './sections';

export const DEFAULT_PORT = '51820';
export const OVPN_DEFAULT_PORT = '1194';
/** A new tunnel's network: the router is x.y.z.1, its devices .2 to .254. */
export const PREFIX = 24;
/** How often a device's app says hello while it's quiet, so mobile networks keep its way in open. */
export const KEEPALIVE = 25;

export type Kind = 'wireguard' | 'openvpn';

const peerFields = z.object({
  /** its section in /etc/config/network (named when this page made it, cfg… when LuCI did) */
  section: z.string(),
  name: z.string(),
  /** its address in the tunnel */
  ip: z.string(),
  /** more of its allowed IPs, set in LuCI (a network behind it, say): kept as they are */
  otherIps: z.array(z.string()),
  enabled: z.boolean(),
  publicKey: z.string(),
  /** kept on the router for its QR code, as LuCI does; '' for one set up elsewhere with only its public key */
  privateKey: z.string(),
  presharedKey: z.string(),
});

export type PeerForm = z.infer<typeof peerFields>;

const ovpnDeviceFields = z.object({
  /** its section in /etc/config/openvpn, ovpn_in_<8 hex>, which is its certificate's name too */
  section: z.string(),
  name: z.string(),
  /** its fixed address in the tunnel */
  ip: z.string(),
  enabled: z.boolean(),
});

export type OvpnDeviceForm = z.infer<typeof ovpnDeviceFields>;

const serverFields = z.object({
  // ---- WireGuard ----
  awg: awgSchema.optional(),
  enabled: z.boolean(),
  /** the router's address in the tunnel */
  address: z.string(),
  /** its network's size: 24 here, kept as it is for one set up in LuCI */
  prefix: z.number(),
  /** more addresses set in LuCI (an IPv6 one, say): kept as they are */
  extraAddresses: z.array(z.string()),
  port: z.string(),
  /** '' until it's first turned on: the router makes one then */
  privateKey: z.string(),
  peers: z.array(peerFields),

  // ---- both servers ----
  /** what devices connect to: a hostname or address, '' for the internet port's own address */
  endpoint: z.string(),
  /** a forwarding to the internet */
  internet: z.boolean(),
  /** a forwarding to the home network */
  lan: z.boolean(),
  /** the guest and VLAN networks devices may reach: a forwarding to each */
  networks: z.array(z.string()),
  /** the zone's input policy: the router's settings pages, SSH and the rest */
  admin: z.boolean(),
  /** the zone's forward policy: devices reach each other */
  between: z.boolean(),

  // ---- OpenVPN ----
  ovpnEnabled: z.boolean(),
  ovpnPort: z.string(),
  /** TCP rather than UDP */
  ovpnTcp: z.boolean(),
  /** the router's address in its tunnel: the first of its network, as OpenVPN's `server` has it */
  ovpnAddress: z.string(),
  ovpnPrefix: z.number(),
  /** what it sends devices beyond DNS and routes, set in LuCI or by hand (a search domain, say): kept as it is */
  ovpnExtraPush: z.array(z.string()),
  ovpnDevices: z.array(ovpnDeviceFields),
});

export type ServerForm = z.infer<typeof serverFields>;

/** The form's top-level fields, for setting several at once. */
export const serverFormKeys = serverFields.keyof().options;

export interface Range {
  ip: number;
  prefix: number;
}

export interface Wan {
  ipv4: string | undefined;
  ipv6: string | undefined;
  /** its gateway: the upstream router, or the provider's */
  gateway: string | undefined;
  /** how it gets its address: 'static' is a fixed one; DHCP and PPPoE addresses can change */
  proto?: string | undefined;
}

/** A guest or VLAN network devices may be let into. */
export interface Extra {
  id: ExtraId;
  /** what Guest Wi-Fi and Subnets & VLANs call it */
  label: string;
  /** its addresses, for OpenVPN's routes and WireGuard's home-only config; undefined when it has none set */
  range: Range | undefined;
}

export interface DdnsEndpoint {
  section: string;
  hostname: string;
  enabled: boolean;
  ipVersion: 'ipv4' | 'ipv6';
  ipSource: 'network' | 'web';
  interfaceName: string;
}

export interface MultiWanSummary {
  enabled: boolean;
  strategy: UplinkStrategy;
  ipv4Shared: boolean;
  ipv4Links: string[];
  ipv6Links: string[];
}

export interface EndpointChoice {
  hostname: string;
  families: ('ipv4' | 'ipv6')[];
}

export interface EndpointNotice {
  kind: 'paused' | 'pinned' | 'balance';
  message: string;
}

export interface ServerData {
  /** WireGuard is in the image (and the VPN pages' plugin) */
  installed: boolean;
  amneziawg?: boolean | undefined;
  /** network.wg_in exists */
  exists: boolean;
  /** OpenVPN is in the image */
  ovpnInstalled: boolean;
  /** openvpn.ovpn_in exists */
  ovpnExists: boolean;
  form: ServerForm;
  /** the WireGuard server's public key, which devices' configs carry */
  publicKey: string | undefined;
  present: { network: Section[]; firewall: Section[]; milkflint: Section[]; openvpn: Section[] };
  wanZone: string;
  lanZone: string;
  lan: Range | undefined;
  /** the guest and VLAN networks there are (each with a zone), in their pages' order */
  extras: Extra[];
  /** other networks' addresses, so a tunnel isn't put on one */
  taken: (Range & { name: string })[];
  wan: Wan;
  /** Active primary WAN interface name chosen by resolveUplinks (e.g. 'mfwan_lan1', 'wan'). */
  wanIface?: string | undefined;
  /** Multi-WAN summary when mwan3 is enabled. */
  multiWan?: MultiWanSummary | undefined;
  /** Configured Dynamic DNS hostnames from /etc/config/ddns. */
  ddns?: readonly DdnsEndpoint[] | undefined;
  /** Resolved active uplinks across single- and Multi-WAN setups. */
  uplinks?: ResolvedUplinks | undefined;
  /** the DNS page catches devices that use their own DNS: the zones get its redirect too */
  dnsIntercept: boolean;
  /** the ports something else on the router listens on: with the firewall opened for one, that service would answer the internet */
  portsInUse: Record<'udp' | 'tcp', number[]>;
  /** port forwards from the internet, so a server's port isn't one of them; `proto` empty for TCP and UDP */
  forwards: { name: string; port: string; proto?: string[] }[];
  /** the client tunnels on the VPN page that are on, as saved */
  tunnels: RunningVpn[];
}

export type Errors = Partial<Record<string, string>>;

/** What the router usually has on a TCP port, for the message when OpenVPN over TCP asks for one in use. */
const TCP_PORT_NAMES: Readonly<Record<number, string>> = {
  22: 'SSH',
  53: 'DNS',
  get 80(): string {
    return tx('remote-access', 'model.theWebInterface');
  },
  get 443(): string {
    return tx('remote-access', 'model.theWebInterface');
  },
};

/** Those ports, taken as in use when the router can't be asked what listens. */
export const USUAL_TCP_PORTS: number[] = Object.keys(TCP_PORT_NAMES).map(Number);

// ---- addresses ----

const isPrivate = isPrivateIpv4;

function networkOf(ip: number, prefix: number): number {
  const size = 2 ** (32 - prefix);
  return Math.floor(ip / size) * size;
}

function lastOf(ip: number, prefix: number): number {
  return networkOf(ip, prefix) + 2 ** (32 - prefix) - 1;
}

/** "10.42.17.0/24" for a router address of 10.42.17.1. */
export function subnetOf(address: string, prefix: number): string {
  const ip = ipToInt(address);
  return ip === undefined ? '' : `${intToIp(networkOf(ip, prefix))}/${String(prefix)}`;
}

/** A range as CIDR: 192.168.1.0/24. */
function cidrOf(r: Range): string {
  return `${intToIp(networkOf(r.ip, r.prefix))}/${String(r.prefix)}`;
}

/** An interface's IPv4 range from its ipaddr ("192.168.9.1/24", or with netmask beside it). */
export function rangeOf(s: Section | undefined): Range | undefined {
  const v = s?.['ipaddr'];
  const first = (typeof v === 'string' ? v.split(/\s+/) : (v ?? []))[0];
  if (first === undefined) return undefined;
  const [ip = '', cidr] = first.split('/');
  const n = ipToInt(ip);
  if (n === undefined) return undefined;
  return { ip: n, prefix: cidr !== undefined ? Number(cidr) : prefixLength(str(s, 'netmask')) };
}

function clashes(ip: number, prefix: number, d: ServerData): string | undefined {
  if (d.lan !== undefined && overlaps(ip, prefix, d.lan.ip, d.lan.prefix)) return tx('remote-access', 'answer.reach.lan');
  const taken = d.taken.find((t) => overlaps(ip, prefix, t.ip, t.prefix));
  return taken === undefined ? undefined : tx('remote-access', 'model.theNetwork', { c: taken.name });
}

/**
 * A /24 in 10.0.0.0/8 nothing here uses (nor `avoid`, the other server's
 * tunnel), picked at random so it's unlikely to be the network a phone is
 * on (a café's, an office's): the router's address in it, its first.
 */
export function freeAddress(d: ServerData, avoid?: Range): string {
  const rnd = new Uint8Array(2);
  for (let i = 0; i < 200; i++) {
    crypto.getRandomValues(rnd);
    const a = 16 + ((rnd[0] ?? 0) % 230);
    const ip = ((10 * 256 + a) * 256 + (rnd[1] ?? 0)) * 256 + 1;
    if (clashes(ip, PREFIX, d) === undefined && (avoid === undefined || !overlaps(ip, PREFIX, avoid.ip, avoid.prefix)))
      return intToIp(ip);
  }
  return '10.77.0.1';
}

/** The next free address in a tunnel: .2 up, skipping the router's and the devices'. */
function nextIp(address: string, prefix: number, ips: readonly string[]): string | undefined {
  const ip = ipToInt(address);
  if (ip === undefined) return undefined;
  const base = networkOf(ip, prefix);
  const used = new Set([ip, ...ips.map((x) => ipToInt(x) ?? -1)]);
  for (let n = base + 1; n < lastOf(ip, prefix); n++) if (!used.has(n)) return intToIp(n);
  return undefined;
}

/** The next address for a new WireGuard device. */
export function nextPeerIp(f: ServerForm): string | undefined {
  return nextIp(
    f.address,
    f.prefix,
    f.peers.map((p) => p.ip),
  );
}

/** The next address for a new OpenVPN device. */
export function nextOvpnIp(f: ServerForm): string | undefined {
  return nextIp(
    f.ovpnAddress,
    f.ovpnPrefix,
    f.ovpnDevices.map((p) => p.ip),
  );
}

/** wg_in_device1, wg_in_device2…: a name no section has. */
export function newPeerSection(f: ServerForm, d: ServerData): string {
  const names = new Set([...f.peers.map((p) => p.section), ...d.present.network.map((s) => s['.name'])]);
  for (let n = 1; ; n++) if (!names.has(`${SERVER}_device${String(n)}`)) return `${SERVER}_device${String(n)}`;
}

/**
 * ovpn_in_<8 random hex>: a name no section has, nor ever had as far as
 * anyone can tell. It's the device's certificate's name, and the server lets
 * in a certificate by its name, so a removed device's must never match a new
 * one's.
 */
export function newOvpnSection(f: ServerForm, d: ServerData, id: () => string = randomId): string {
  const names = new Set([...f.ovpnDevices.map((p) => p.section), ...d.present.openvpn.map((s) => s['.name'])]);
  for (;;) {
    const name = `${OVPN}_${id()}`;
    if (!names.has(name)) return name;
  }
}

/** Devices keep their host numbers when their tunnel moves to another network. */
function renumber<T extends { ip: string }>(items: readonly T[], to: number, prefix: number): T[] {
  return items.map((p) => {
    const ip = ipToInt(p.ip);
    return ip === undefined ? p : { ...p, ip: intToIp(networkOf(to, prefix) + (ip - networkOf(ip, prefix))) };
  });
}

/** WireGuard's tunnel to `address`; its devices keep their host numbers. */
export function moveTo(f: ServerForm, address: string): ServerForm {
  const from = ipToInt(f.address);
  const to = ipToInt(address);
  if (from === undefined || to === undefined) return { ...f, address };
  return { ...f, address, peers: renumber(f.peers, to, f.prefix) };
}

/** OpenVPN's tunnel to `address`; its devices keep their host numbers. */
export function moveOvpnTo(f: ServerForm, address: string): ServerForm {
  const from = ipToInt(f.ovpnAddress);
  const to = ipToInt(address);
  if (from === undefined || to === undefined) return { ...f, ovpnAddress: address };
  return { ...f, ovpnAddress: address, ovpnDevices: renumber(f.ovpnDevices, to, f.ovpnPrefix) };
}

export type Reach = 'public' | 'private' | 'shared' | 'none';

/**
 * How the internet reaches this router: its own public address; a private
 * one, behind another router, which needs a port forward there; a
 * provider's shared one (100.64.0.0/10, CGNAT), which nothing outside can
 * start a connection to.
 */
export function reachOf(wan: Wan): Reach {
  const ip = wan.ipv4 === undefined ? undefined : ipToInt(wan.ipv4);
  if (ip === undefined) return 'none';
  if (isPrivate(ip)) return 'private';
  if (Math.floor(ip / 2 ** 22) === (100 * 256 + 64) / 64) return 'shared';
  return 'public';
}

// ---- which servers ----

/** A server's sections are written: it's on, has devices, or is there already (off keeps its parts). */
export function wgWritten(f: ServerForm, d: ServerData): boolean {
  return f.enabled || f.peers.length > 0 || d.exists;
}

export function ovpnWritten(f: ServerForm, d: ServerData): boolean {
  return f.ovpnEnabled || f.ovpnDevices.length > 0 || d.ovpnExists;
}

/** "UDP 51820", "TCP 443": a server's open port as the pages say it. */
export function wgPortText(f: ServerForm): string {
  return `UDP ${f.port}`;
}

export function ovpnPortText(f: ServerForm): string {
  return `${f.ovpnTcp ? 'TCP' : 'UDP'} ${f.ovpnPort}`;
}

/** The ports that are open, in words: "UDP port 51820", "UDP port 51820 and TCP port 443". */
export function openPorts(f: ServerForm): string {
  const ports = [
    ...(f.enabled ? [tx('remote-access', 'model.uDPPort', { port: f.port })] : []),
    ...(f.ovpnEnabled ? [tx('remote-access', 'model.openPort', { protocol: f.ovpnTcp ? 'TCP' : 'UDP', port: f.ovpnPort })] : []),
  ];
  return listText(ports);
}

/** The guest and VLAN networks the devices may reach, of those there are. */
export function reachedExtras(f: ServerForm, d: ServerData): Extra[] {
  return d.extras.filter((x) => f.networks.includes(x.id));
}

// ---- checks ----

const HOSTNAME = /^(?=.{1,253}$)([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?)(\.[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?)*$/i;

/** Whether fw4's port spec ("51820", "8000-8100", "80 443") covers `port`. */
function covers(spec: string, port: number): boolean {
  return spec.split(/\s+/).some((part) => {
    const [lo = '', hi] = part.split(/[-:]/);
    return hi === undefined ? Number(lo) === port : port >= Number(lo) && port <= Number(hi);
  });
}

/** Whether a port forward's protocols include `proto` (none set: TCP and UDP). */
function forwardsProto(f: { proto?: string[] }, proto: 'tcp' | 'udp'): boolean {
  const p = (f.proto ?? []).map((x) => x.toLowerCase());
  return p.length === 0 || p.some((x) => x === proto || x === 'all' || x === 'tcpudp');
}

/** A device's name, or its address for one set up in LuCI without a name. */
export function peerLabel(p: { name: string; ip: string }): string {
  const name = p.name.trim();
  return name !== '' ? name : tx('remote-access', 'peer.unnamed', { ip: p.ip });
}

/** The form's checks against the router as loaded (ports in use, port forwards, other networks). */
export function serverFormSchema(d: ServerData): z.ZodType<ServerForm, ServerForm> {
  return serverFields.superRefine((f, ctx) => {
    const e = checks(f, d);
    for (const [path, message] of Object.entries(e)) {
      if (message !== undefined) ctx.addIssue({ code: 'custom', path: issuePath(f, path), message });
    }
  });
}

/**
 * Where a check's message goes in the form: a field, or a device's field
 * (peer-<section>-name|ip|key for WireGuard's, ovpn-<section>-name|ip for
 * OpenVPN's).
 */
function issuePath(f: ServerForm, key: string): (string | number)[] {
  const ovpn = /^ovpn-(.+)-(name|ip)$/.exec(key);
  if (ovpn !== null) return ['ovpnDevices', f.ovpnDevices.findIndex((p) => p.section === ovpn[1]), ovpn[2] ?? ''];
  const m = /^peer-(.+)-(name|ip|key)$/.exec(key);
  if (m === null) return [key];
  const i = f.peers.findIndex((p) => p.section === m[1]);
  return ['peers', i, m[2] === 'key' ? 'publicKey' : (m[2] ?? '')];
}

/** The fields' keys as the page shows their errors. */
const FIELD_KEYS = ['awg', 'port', 'address', 'endpoint', 'ovpnPort', 'ovpnAddress'] as const;

/** The schema's verdict by the keys the page shows them under: the fields', peer-<section>-name|ip|key, ovpn-<section>-name|ip. */
export function serverErrors(f: ServerForm, d: ServerData): Errors {
  const found = formErrors(serverFormSchema(d), f);
  const e: Errors = {};
  for (const key of FIELD_KEYS) {
    const message = found[key];
    if (message !== undefined) e[key] = message;
  }
  f.peers.forEach((p, i) => {
    for (const [field, part] of [
      ['name', 'name'],
      ['ip', 'ip'],
      ['publicKey', 'key'],
    ] as const) {
      const message = found[`peers[${String(i)}].${field}`];
      if (message !== undefined) e[`peer-${p.section}-${part}`] = message;
    }
  });
  f.ovpnDevices.forEach((p, i) => {
    for (const field of ['name', 'ip'] as const) {
      const message = found[`ovpnDevices[${String(i)}].${field}`];
      if (message !== undefined) e[`ovpn-${p.section}-${field}`] = message;
    }
  });
  return e;
}

/** A port's problem: not a port, in use on the router, or a port forward's. */
function portError(value: string, proto: 'tcp' | 'udp', enabled: boolean, d: ServerData): string | undefined {
  const port = Number(value);
  if (!/^\d+$/.test(value) || port < 1 || port > 65535) return tx('remote-access', 'validate.port.range');
  // An inactive server keeps its settings but opens no port. Check
  // for another listener or forward when it will actually run.
  if (!enabled) return undefined;
  if (d.portsInUse[proto].includes(port)) {
    const own = proto === 'tcp' ? TCP_PORT_NAMES[port] : undefined;
    return own === undefined
      ? tx('remote-access', 'model.somethingOnTheRouterAlreadyUsesThis', { value: proto.toUpperCase() })
      : tx('remote-access', 'model.theRouterUsesThisTCPPortFor', { own });
  }
  const fwd = d.forwards.find((x) => forwardsProto(x, proto) && covers(x.port, port));
  if (fwd !== undefined) return tx('remote-access', 'validate.port.forwarded', { name: fwd.name });
  return undefined;
}

/** A tunnel address's problem: not private, an end of its network, on another network. */
function addressError(address: string, prefix: number, d: ServerData): string | undefined {
  const bad = ipv4Error(address, tx('remote-access', 'validate.address.invalid'));
  if (bad !== undefined) return bad;
  const ip = ipToInt(address);
  if (ip === undefined) return tx('remote-access', 'validate.address.invalid');
  if (!isPrivate(ip)) return tx('remote-access', 'validate.address.public');
  if (ip === networkOf(ip, prefix) || ip === lastOf(ip, prefix))
    return tx('remote-access', 'validate.address.end', { prefix: String(prefix) });
  const c = clashes(ip, prefix, d);
  if (c !== undefined) return tx('remote-access', 'model.itOverlapsPickAnother', { value: c });
  return undefined;
}

/** Whether a device's address is a host in its tunnel's network other than the router's. */
function inTunnel(ip: number | undefined, router: number | undefined, prefix: number): boolean {
  return (
    ip !== undefined &&
    router !== undefined &&
    networkOf(ip, prefix) === networkOf(router, prefix) &&
    ip !== router &&
    ip !== networkOf(router, prefix) &&
    ip !== lastOf(router, prefix)
  );
}

function checks(f: ServerForm, d: ServerData): Errors {
  const e: Errors = {};
  if (f.enabled && f.awg !== undefined) {
    if (d.amneziawg !== true) e['awg'] = tx('vpn', 'awg.missing');
    else if (!validAwg(f.awg)) e['awg'] = tx('vpn', 'awg.invalid');
  }
  const wgPort = portError(f.port, 'udp', f.enabled, d);
  if (wgPort !== undefined) e['port'] = wgPort;
  const wgAddress = addressError(f.address, f.prefix, d);
  if (wgAddress !== undefined) e['address'] = wgAddress;

  // OpenVPN's, once it's in the image or set up
  if (d.ovpnInstalled || d.ovpnExists) {
    const ovpnPort = portError(f.ovpnPort, f.ovpnTcp ? 'tcp' : 'udp', f.ovpnEnabled, d);
    if (ovpnPort !== undefined) e['ovpnPort'] = ovpnPort;
    else if (f.enabled && f.ovpnEnabled && !f.ovpnTcp && Number(f.port) === Number(f.ovpnPort))
      e['ovpnPort'] = tx('remote-access', 'model.wireGuardUsesThisUDPPortPickAnother');
    const ovpnAddress = addressError(f.ovpnAddress, f.ovpnPrefix, d);
    const ip = ipToInt(f.ovpnAddress);
    if (ovpnAddress !== undefined) e['ovpnAddress'] = ovpnAddress;
    else if (ip !== undefined && ip !== networkOf(ip, f.ovpnPrefix) + 1)
      e['ovpnAddress'] = tx('remote-access', 'model.withOpenVPNTheRouterTakesItsNetworks', {
        value: intToIp(networkOf(ip, f.ovpnPrefix) + 1),
      });
    const wg = ipToInt(f.address);
    if (ip !== undefined && wg !== undefined && overlaps(ip, f.ovpnPrefix, wg, f.prefix)) {
      e['ovpnAddress'] ??= tx('remote-access', 'model.overlapsTunnel', { protocol: 'WireGuard' });
      e['address'] ??= tx('remote-access', 'model.overlapsTunnel', { protocol: 'OpenVPN' });
    }
  }

  const endpoint = f.endpoint.trim();
  const endpointMessage = tx('remote-access', 'validate.endpoint');
  // four numbers are an address to the device, never a name: 203.0.113.010 would be read as octal or not at all
  const endpointError = looksLikeIpv4(endpoint)
    ? ipv4Error(endpoint, endpointMessage)
    : endpoint !== '' && !isIpv6(endpoint) && !HOSTNAME.test(endpoint)
      ? endpointMessage
      : undefined;
  if (endpointError !== undefined) e['endpoint'] = endpointError;

  // one list of devices: names are unique across both
  const names = new Set<string>();
  const name = (at: string, value: string): void => {
    const n = value.trim().toLowerCase();
    if (n !== '' && names.has(n)) e[`${at}-name`] = tx('remote-access', 'validate.peer.nameTaken');
    names.add(n);
  };
  const wgIp = ipToInt(f.address);
  const wgIps = new Set<number>();
  for (const p of f.peers) {
    const at = `peer-${p.section}`;
    name(at, p.name);
    const pip = ipToInt(p.ip);
    const zeros = leadingZerosError(p.ip);
    if (zeros !== undefined) e[`${at}-ip`] = zeros;
    else if (!inTunnel(pip, wgIp, f.prefix)) e[`${at}-ip`] = tx('remote-access', 'validate.peer.ipOutside');
    else if (pip !== undefined && wgIps.has(pip)) e[`${at}-ip`] = tx('remote-access', 'validate.peer.ipTaken');
    if (pip !== undefined) wgIps.add(pip);
    if (!isKey(p.publicKey)) e[`${at}-key`] = tx('remote-access', 'validate.peer.key');
  }
  const ovpnIp = ipToInt(f.ovpnAddress);
  const ovpnIps = new Set<number>();
  for (const p of f.ovpnDevices) {
    const at = `ovpn-${p.section}`;
    name(at, p.name);
    const pip = ipToInt(p.ip);
    const zeros = leadingZerosError(p.ip);
    if (zeros !== undefined) e[`${at}-ip`] = zeros;
    else if (!inTunnel(pip, ovpnIp, f.ovpnPrefix)) e[`${at}-ip`] = tx('remote-access', 'validate.peer.ipOutside');
    else if (pip !== undefined && ovpnIps.has(pip)) e[`${at}-ip`] = tx('remote-access', 'validate.peer.ipTaken');
    if (pip !== undefined) ovpnIps.add(pip);
  }
  return e;
}

// ---- the sections ----

function owned(d: ServerData): Owned[] {
  return [
    { config: 'network', name: SERVER },
    ...d.present.network.filter((s) => s['.type'] === PEER_TYPE).map((s) => ({ config: 'network', name: s['.name'] })),
    { config: 'network', name: OVPN },
    { config: 'openvpn', name: OVPN },
    ...d.present.openvpn.filter(isOvpnDevice).map((s) => ({ config: 'openvpn', name: s['.name'] })),
    ...SERVER_FIREWALL.map((name) => ({ config: 'firewall', name })),
    { config: 'firewall', name: interceptSection(SERVER) },
    { config: 'firewall', name: interceptSection(OVPN) },
    { config: 'milkflint', name: SERVER_META },
  ];
}

/** An OpenVPN device of this server's: openvpn.<section> of type ovpn_device with server ovpn_in. */
export function isOvpnDevice(s: Section): boolean {
  return s['.type'] === OVPN_DEVICE_TYPE && str(s, 'server') === OVPN;
}

/** Whether a server's devices reach the other's: both run and devices may reach each other. */
function crossing(f: ServerForm): boolean {
  return f.between && f.enabled && f.ovpnEnabled;
}

/**
 * The ranges a server's devices may reach beyond its tunnel: the home network
 * when on, each guest or VLAN network let in, and the other server's tunnel
 * while they reach each other.
 */
function reachedRanges(f: ServerForm, d: ServerData, server: ServerId): Range[] {
  const other = server === SERVER ? tunnelRange(f.ovpnAddress, f.ovpnPrefix) : tunnelRange(f.address, f.prefix);
  return [
    ...(f.lan && d.lan !== undefined ? [d.lan] : []),
    ...reachedExtras(f, d).flatMap((x) => (x.range === undefined ? [] : [x.range])),
    ...(crossing(f) && other !== undefined ? [other] : []),
  ];
}

function tunnelRange(address: string, prefix: number): Range | undefined {
  const ip = ipToInt(address);
  return ip === undefined ? undefined : { ip: networkOf(ip, prefix), prefix };
}

/** A server's zone, its open port, DNS to the router, its ways out, and the DNS page's intercept. */
function firewallParts(
  server: ServerId,
  on: boolean,
  f: ServerForm,
  d: ServerData,
  port: { proto: 'udp' | 'tcp'; port: string; name: string; dns: string },
): Wanted[] {
  // fw4's default is on: unset rather than '1', as LuCI does
  const enabled = on ? undefined : '0';
  const w: Wanted[] = [
    {
      config: 'firewall',
      type: 'zone',
      name: server,
      values: {
        name: server,
        network: [server],
        input: f.admin ? 'ACCEPT' : 'REJECT',
        output: 'ACCEPT',
        forward: f.between ? 'ACCEPT' : 'REJECT',
        mtu_fix: '1',
        enabled,
      },
    },
    {
      config: 'firewall',
      type: 'rule',
      name: `${server}_port`,
      values: { name: port.name, src: d.wanZone, proto: port.proto, dest_port: port.port, target: 'ACCEPT', enabled },
    },
    {
      config: 'firewall',
      type: 'rule',
      name: `${server}_dns`,
      values: { name: port.dns, src: server, proto: ['tcp', 'udp'], dest_port: '53', target: 'ACCEPT', enabled },
    },
  ];
  if (f.internet)
    w.push({ config: 'firewall', type: 'forwarding', name: `${server}_wan`, values: { src: server, dest: d.wanZone, enabled } });
  if (f.lan)
    w.push({ config: 'firewall', type: 'forwarding', name: `${server}_lan`, values: { src: server, dest: d.lanZone, enabled } });
  for (const x of reachedExtras(f, d))
    w.push({
      config: 'firewall',
      type: 'forwarding',
      name: extraForward(server, x.id),
      values: { src: server, dest: x.id, enabled },
    });
  // the zone's forward policy covers devices of one server; the other's are another zone
  if (crossing(f))
    w.push({
      config: 'firewall',
      type: 'forwarding',
      name: crossForward(server),
      values: { src: server, dest: otherServer(server) },
    });
  // the DNS page's: devices that ask another DNS server get the router's answer,
  // as at home. Only while this server runs, as the DNS page writes it: one
  // kept turned off would be deleted by that page's next save
  if (d.dnsIntercept && on) {
    const add = addIntercept(server);
    if (add.op === 'add') w.push({ config: 'firewall', type: add.type, name: interceptSection(server), values: add.values });
  }
  return w;
}

function wgWanted(f: ServerForm, d: ServerData): Wanted[] {
  const on = f.enabled;
  return [
    {
      config: 'network',
      type: 'interface',
      name: SERVER,
      values: {
        proto: f.awg === undefined ? 'wireguard' : 'amneziawg',
        ...awgOptions(f.awg),
        private_key: f.privateKey,
        listen_port: f.port,
        addresses: [`${f.address}/${String(f.prefix)}`, ...f.extraAddresses],
        disabled: on ? undefined : '1',
      },
    },
    ...f.peers.map((p): Wanted => ({
      config: 'network',
      type: PEER_TYPE,
      name: p.section,
      values: {
        description: p.name.trim() === '' ? undefined : p.name.trim(),
        public_key: p.publicKey,
        private_key: p.privateKey === '' ? undefined : p.privateKey,
        preshared_key: p.presharedKey === '' ? undefined : p.presharedKey,
        allowed_ips: [`${p.ip}/32`, ...p.otherIps],
        disabled: p.enabled ? undefined : '1',
      },
    })),
    ...firewallParts(SERVER, on, f, d, {
      proto: 'udp',
      port: f.port,
      name: 'Allow-WireGuard-Remote-Access',
      dns: 'Allow-DNS-Remote-Access',
    }),
  ];
}

/** OpenVPN's protocol as OpenWrt writes it: dual stack (it takes IPv4 too). */
export function ovpnProto(tcp: boolean): string {
  return tcp ? 'tcp6-server' : 'udp6';
}

/** Whether OpenVPN's `proto` is TCP: tcp, tcp-server, tcp4-server, tcp6… */
export function isTcpProto(proto: string | undefined): boolean {
  return proto?.toLowerCase().startsWith('tcp') === true;
}

/** OpenVPN's `push` list as uci has it (one value is a list of one). */
export function pushList(s: Section | undefined): string[] {
  const v = s?.['push'];
  return v === undefined ? [] : typeof v === 'string' ? [v] : v;
}

/** A push this page writes: the router's DNS, a route to a network devices may reach. */
export function managedPush(p: string): boolean {
  return /^\s*(route\s|dhcp-option\s+DNS\s)/i.test(p);
}

/** OpenVPN's `server '<network> <netmask> [nopool]'`: the router's address in it (its first) and its size. */
export function parseServer(value: string | undefined): { address: string; prefix: number } | undefined {
  const [net = '', mask = ''] = value?.trim().split(/\s+/) ?? [];
  const ip = ipToInt(net);
  if (ip === undefined || ipToInt(mask) === undefined) return undefined;
  const prefix = prefixLength(mask);
  return { address: intToIp(networkOf(ip, prefix) + 1), prefix };
}

function ovpnWanted(f: ServerForm, d: ServerData): Wanted[] {
  const on = f.ovpnEnabled;
  const present = d.present.openvpn.find((s) => s['.type'] === 'openvpn' && s['.name'] === OVPN);
  // set when the page first writes it; left as set in LuCI or by hand from then on
  const seed = (option: string, value: string): string => str(present, option) ?? value;
  const ip = ipToInt(f.ovpnAddress);
  const network = ip === undefined ? f.ovpnAddress : intToIp(networkOf(ip, f.ovpnPrefix));
  const mask = netmaskOf(f.ovpnPrefix);
  // the same network and protocol as written elsewhere (udp, server without nopool) aren't changed
  const was = parseServer(str(present, 'server'));
  const server =
    was?.address === f.ovpnAddress && was.prefix === f.ovpnPrefix ? (str(present, 'server') ?? '') : `${network} ${mask} nopool`;
  const wasProto = str(present, 'proto');
  const proto = wasProto !== undefined && isTcpProto(wasProto) === f.ovpnTcp ? wasProto : ovpnProto(f.ovpnTcp);
  const push = [
    `dhcp-option DNS ${f.ovpnAddress}`,
    ...reachedRanges(f, d, OVPN).map((r) => `route ${intToIp(networkOf(r.ip, r.prefix))} ${netmaskOf(r.prefix)}`),
    ...f.ovpnExtraPush,
  ];
  return [
    {
      config: 'openvpn',
      type: 'openvpn',
      name: OVPN,
      values: {
        enabled: on ? '1' : '0',
        dev: OVPN,
        dev_type: 'tun',
        port: f.ovpnPort,
        proto,
        topology: 'subnet',
        server,
        ca: `${OVPN_DIR}/ca.crt`,
        cert: `${OVPN_DIR}/server.crt`,
        key: `${OVPN_DIR}/server.key`,
        dh: 'none',
        tls_crypt_v2: `${OVPN_DIR}/tc2-server.key`,
        tls_version_min: seed('tls_version_min', '1.2'),
        client_config_dir: `${OVPN_DIR}/ccd`,
        ccd_exclusive: '1',
        keepalive: seed('keepalive', '10 60'),
        // keys always persist since OpenVPN 2.7, which warns of persist_key: not written
        persist_tun: seed('persist_tun', '1'),
        user: seed('user', 'nobody'),
        group: seed('group', 'nogroup'),
        // UDP only: OpenVPN refuses it over TCP
        explicit_exit_notify: f.ovpnTcp ? undefined : seed('explicit_exit_notify', '1'),
        // UDP: answer from the address the device asked (the router has several: a
        // device at home asking the WAN address, IPv6's), or it drops the answer
        multihome: f.ovpnTcp ? undefined : '1',
        status: `/var/run/openvpn.${OVPN}.status 5`,
        status_version: '2',
        verb: seed('verb', '3'),
        push,
      },
    },
    ...f.ovpnDevices.map((p): Wanted => ({
      config: 'openvpn',
      type: OVPN_DEVICE_TYPE,
      name: p.section,
      values: {
        server: OVPN,
        name: p.name.trim() === '' ? undefined : p.name.trim(),
        ip: p.ip,
        enabled: p.enabled ? undefined : '0',
      },
    })),
    {
      config: 'network',
      type: 'interface',
      name: OVPN,
      values: { proto: 'none', device: OVPN, disabled: on ? undefined : '1' },
    },
    ...firewallParts(OVPN, on, f, d, {
      proto: f.ovpnTcp ? 'tcp' : 'udp',
      port: f.ovpnPort,
      name: 'Allow-OpenVPN-Remote-Access',
      dns: 'Allow-DNS-Remote-Access-OpenVPN',
    }),
  ];
}

/** Every section the settings need, as they need it. */
export function wanted(f: ServerForm, d: ServerData): Wanted[] {
  const w: Wanted[] = [...(wgWritten(f, d) ? wgWanted(f, d) : []), ...(ovpnWritten(f, d) ? ovpnWanted(f, d) : [])];
  const endpoint = f.endpoint.trim();
  if (endpoint !== '') w.push({ config: 'milkflint', type: 'remote_access', name: SERVER_META, values: { endpoint } });
  return w;
}

export function toChanges(f: ServerForm, d: ServerData): ReturnType<typeof reconcile> {
  return reconcile(wanted(f, d), owned(d), d.present);
}

/** Everything remote access is made of, for Remove: both servers. OpenVPN's certificates stay on the router. */
export function removal(d: ServerData): ReturnType<typeof reconcile> {
  return reconcile([], owned(d), d.present);
}

/** What saving now would change although the settings didn't: someone edited its sections elsewhere. */
export function drift(d: ServerData): ReturnType<typeof reconcile> {
  return d.exists || d.ovpnExists ? toChanges(d.form, d) : [];
}

/** OpenVPN's certificates are needed before this save: it turns the server on. */
export function needsOvpnSetup(f: ServerForm, d: ServerData): boolean {
  return f.ovpnEnabled && !d.form.ovpnEnabled;
}

// ---- in words ----

export interface Line {
  ok: boolean;
  text: string;
}

/** What the settings set up, one line per part, for "What this sets up". */
export function describe(f: ServerForm, d: ServerData): Line[] {
  if (!f.enabled && !f.ovpnEnabled) return [{ ok: false, text: tx('remote-access', 'describe.off') }];
  const lines: Line[] = [];
  if (f.enabled)
    lines.push({
      ok: true,
      text: tx('remote-access', 'model.opensUDPPortForWireGuardToThe', { port: f.port }),
    });
  if (f.ovpnEnabled)
    lines.push({
      ok: true,
      text: f.ovpnTcp
        ? tx('remote-access', 'model.opensTCPPortForOpenVPNToThe', { ovpnPort: f.ovpnPort })
        : tx('remote-access', 'model.opensUDPPortForOpenVPNToThe', { ovpnPort: f.ovpnPort }),
    });
  const extras = reachedExtras(f, d);
  lines.push(
    {
      ok: f.internet,
      text: f.internet ? tx('remote-access', 'describe.internet.yes') : tx('remote-access', 'describe.internet.no'),
    },
    { ok: f.lan, text: f.lan ? tx('remote-access', 'describe.lan.yes') : tx('remote-access', 'describe.lan.no') },
  );
  if (d.extras.length > 0)
    lines.push(
      extras.length > 0
        ? { ok: true, text: tx('remote-access', 'model.devicesCanReach', { value: listText(extras.map((x) => x.label)) }) }
        : { ok: false, text: tx('remote-access', 'model.devicesCantReachYourGuestOrVLAN') },
    );
  lines.push(
    {
      ok: f.admin,
      text: f.admin ? tx('remote-access', 'describe.admin.yes') : tx('remote-access', 'describe.admin.no'),
    },
    { ok: f.between, text: f.between ? tx('remote-access', 'describe.between.yes') : tx('remote-access', 'describe.between.no') },
    {
      ok: true,
      text: d.dnsIntercept ? tx('remote-access', 'describe.dnsIntercept') : tx('remote-access', 'describe.dns'),
    },
  );
  if (f.ovpnEnabled)
    lines.push({
      ok: true,
      text: tx('remote-access', 'model.openVPNsCertificatesAreMadeOnThisRouter'),
    });
  return lines;
}

/** What a save did, compared with before, in the past tense. */
export function summary(before: ServerForm | undefined, after: ServerForm, d: ServerData): string[] {
  const out: string[] = [];
  if (before !== undefined && (before.awg !== undefined) !== (after.awg !== undefined))
    out.push(tx('vpn', 'awg.changed', { protocol: after.awg === undefined ? 'WireGuard' : 'AmneziaWG' }));
  // WireGuard's port
  if (after.enabled && before?.enabled !== true)
    out.push(tx('remote-access', 'model.openedUDPPortForWireGuardToThe', { port: after.port }));
  if (before?.enabled === true && !after.enabled)
    out.push(tx('remote-access', 'model.closedUDPPortNoWireGuardDeviceCan', { port: before.port }));
  if (before?.enabled === true && after.enabled && before.port !== after.port)
    out.push(tx('remote-access', 'model.movedWireGuardFromUDPToEachWireGuard', { port: before.port, port2: after.port }));
  if (before !== undefined && before.address !== after.address && before.peers.length > 0)
    out.push(
      tx('remote-access', 'model.movedWireGuardsTunnelToEachWireGuardDevice', { value: subnetOf(after.address, after.prefix) }),
    );
  // OpenVPN's
  const words = (f: ServerForm): string =>
    tx('remote-access', 'model.openPort', { protocol: f.ovpnTcp ? 'TCP' : 'UDP', port: f.ovpnPort });
  if (after.ovpnEnabled && before?.ovpnEnabled !== true)
    out.push(tx('remote-access', 'model.openedForOpenVPNToTheRouterOnly', { value: words(after) }));
  if (before?.ovpnEnabled === true && !after.ovpnEnabled)
    out.push(tx('remote-access', 'model.closedNoOpenVPNDeviceCanConnectUntil', { value: words(before) }));
  if (before?.ovpnEnabled === true && after.ovpnEnabled && ovpnPortText(before) !== ovpnPortText(after))
    out.push(
      tx('remote-access', 'model.movedOpenVPNFromToEachOpenVPNDevice', {
        value: ovpnPortText(before),
        value2: ovpnPortText(after),
      }),
    );
  if (before !== undefined && before.ovpnAddress !== after.ovpnAddress && before.ovpnDevices.length > 0)
    out.push(
      tx('remote-access', 'model.movedOpenVPNsTunnelToEachOpenVPNDevice', {
        value: subnetOf(after.ovpnAddress, after.ovpnPrefix),
      }),
    );
  // what they may reach
  const flag = (key: 'internet' | 'lan' | 'admin' | 'between', yes: string, no: string): void => {
    if (before !== undefined && before[key] !== after[key]) out.push(after[key] ? yes : no);
  };
  flag('internet', tx('remote-access', 'summary.internet.yes'), tx('remote-access', 'summary.internet.no'));
  flag('lan', tx('remote-access', 'summary.lan.yes'), tx('remote-access', 'summary.lan.no'));
  if (before !== undefined) {
    for (const x of d.extras) {
      const was = before.networks.includes(x.id);
      const now = after.networks.includes(x.id);
      if (was !== now)
        out.push(
          now
            ? tx('remote-access', 'model.devicesCanNowReach', { label: x.label })
            : tx('remote-access', 'model.devicesCanNoLongerReach', { label: x.label }),
        );
    }
  }
  flag('admin', tx('remote-access', 'summary.admin.yes'), tx('remote-access', 'summary.admin.no'));
  flag('between', tx('remote-access', 'summary.between.yes'), tx('remote-access', 'summary.between.no'));
  // the devices
  for (const p of after.peers) {
    const old = before?.peers.find((x) => x.section === p.section);
    if (old === undefined) out.push(tx('remote-access', 'model.addedWireGuardOpenItForItsQR', { value: peerLabel(p) }));
    else if (old.enabled !== p.enabled)
      out.push(
        p.enabled
          ? tx('remote-access', 'model.canConnectAgain', { value: peerLabel(p) })
          : tx('remote-access', 'model.pausedItCantConnect', { value: peerLabel(p) }),
      );
  }
  for (const p of before?.peers ?? [])
    if (!after.peers.some((x) => x.section === p.section))
      out.push(tx('remote-access', 'model.removedItsKeyNoLongerWorks', { value: peerLabel(p) }));
  for (const p of after.ovpnDevices) {
    const old = before?.ovpnDevices.find((x) => x.section === p.section);
    if (old === undefined) out.push(tx('remote-access', 'model.addedOpenVPNOpenItForItsFile', { value: peerLabel(p) }));
    else if (old.enabled !== p.enabled)
      out.push(
        p.enabled
          ? tx('remote-access', 'model.canConnectAgain', { value: peerLabel(p) })
          : tx('remote-access', 'model.pausedItCantConnect', { value: peerLabel(p) }),
      );
  }
  let sentAway = false;
  for (const p of before?.ovpnDevices ?? [])
    if (!after.ovpnDevices.some((x) => x.section === p.section)) {
      out.push(tx('remote-access', 'model.removedItsCertificateNoLongerGetsIn', { value: peerLabel(p) }));
      sentAway = true;
    }
  if (after.ovpnDevices.some((p) => !p.enabled && before?.ovpnDevices.find((x) => x.section === p.section)?.enabled === true))
    sentAway = true;
  // OpenVPN sends a connected device away by restarting the server
  if (sentAway && after.ovpnEnabled) out.push(tx('remote-access', 'model.openVPNSendsAConnectedDeviceAwayBy'));
  if (out.length === 0) out.push(tx('remote-access', 'summary.saved'));
  return out;
}

// ---- a device's config ----

/** Whether the router's internet address stays fixed (static single-WAN only; Multi-WAN can fail over to another IP). */
export function isFixedAddress(d: Pick<ServerData, 'wan' | 'multiWan'>): boolean {
  return d.wan.proto === 'static' && d.multiWan?.enabled !== true;
}

/** Deduplicated enabled DDNS hostnames available as quick-pick endpoint choices. */
export function endpointChoices(d: Pick<ServerData, 'ddns'>): EndpointChoice[] {
  const byHost = new Map<string, EndpointChoice>();
  for (const entry of d.ddns ?? []) {
    const hostname = entry.hostname.trim();
    if (!entry.enabled || hostname === '') continue;
    const key = hostname.toLowerCase();
    const existing = byHost.get(key);
    if (existing === undefined) {
      byHost.set(key, { hostname, families: [entry.ipVersion] });
    } else if (!existing.families.includes(entry.ipVersion)) {
      existing.families.push(entry.ipVersion);
    }
  }
  return [...byHost.values()];
}

/** Enabled DDNS hostnames, deduplicated, for the Dynamic DNS status row. */
export function activeDdnsHosts(d: Pick<ServerData, 'ddns'>): string[] {
  return endpointChoices(d).map((c) => c.hostname);
}

/**
 * Warnings about the chosen endpoint:
 * - matches a paused/disabled DDNS hostname (with no enabled entry for it)
 * - matches a DDNS hostname pinned to one interface under Multi-WAN failover
 * - matches a "web"-sourced DDNS hostname under Multi-WAN load balancing
 */
export function endpointNotices(f: Pick<ServerForm, 'endpoint'>, d: Pick<ServerData, 'ddns' | 'multiWan'>): EndpointNotice[] {
  const host = f.endpoint.trim().toLowerCase();
  if (host === '') return [];
  const matches = (d.ddns ?? []).filter((e) => e.hostname.trim().toLowerCase() === host);
  if (matches.length === 0) return [];

  const notices: EndpointNotice[] = [];
  const enabled = matches.filter((e) => e.enabled);
  if (enabled.length === 0) {
    notices.push({ kind: 'paused', message: tx('remote-access', 'endpoint.ddnsPaused') });
    return notices;
  }

  if (d.multiWan?.enabled === true && d.multiWan.ipv4Links.length > 1) {
    const v4Enabled = enabled.filter((e) => e.ipVersion === 'ipv4');
    if (!d.multiWan.ipv4Shared) {
      const pinned = v4Enabled.find((e) => e.ipSource === 'network');
      if (pinned !== undefined && !v4Enabled.some((e) => e.ipSource === 'web')) {
        notices.push({
          kind: 'pinned',
          message: tx('remote-access', 'endpoint.ddnsPinnedMultiWan', {
            link: multiWanLabel({ name: pinned.interfaceName }),
          }),
        });
      }
    } else if (v4Enabled.some((e) => e.ipSource === 'web')) {
      notices.push({ kind: 'balance', message: tx('remote-access', 'endpoint.ddnsWebBalance') });
    }
  }
  return notices;
}

/** What devices connect to: the hostname set, or the active internet uplink's address. */
export function endpointHost(f: ServerForm, d: ServerData): string | undefined {
  const set = f.endpoint.trim();
  return set !== '' ? set : d.wan.ipv4;
}

/**
 * The config a device's WireGuard app imports: everything through home, or
 * only home's networks (the tunnel, and each network it may reach) with the
 * rest going out directly.
 */
export function peerConfig(p: PeerForm, f: ServerForm, d: ServerData, everything: boolean): string | undefined {
  const host = endpointHost(f, d);
  if (p.privateKey === '' || d.publicKey === undefined || host === undefined) return undefined;
  const home = [subnetOf(f.address, f.prefix), ...reachedRanges(f, d, SERVER).map(cidrOf)];
  if (f.awg !== undefined && !validAwg(f.awg)) return undefined;
  return formatConf({
    awg: f.awg,
    privateKey: p.privateKey,
    address: `${p.ip}/32`,
    dns: [f.address],
    peerPublicKey: d.publicKey,
    presharedKey: p.presharedKey,
    endpoint: joinEndpoint(host, f.port),
    allowedIps: everything ? ['0.0.0.0/0', '::/0'] : home,
    keepalive: KEEPALIVE,
  });
}

/** What an OpenVPN device's .ovpn needs besides its certificate: undefined when there's no address to connect to. */
export function ovpnTarget(
  p: OvpnDeviceForm,
  f: ServerForm,
  d: ServerData,
): { host: string; port: string; tcp: boolean; name: string } | undefined {
  const host = endpointHost(f, d);
  return host === undefined ? undefined : { host, port: f.ovpnPort, tcp: f.ovpnTcp, name: peerLabel(p) };
}

/** A file name for the config: its device's name, as the apps show it. */
export function confFileName(p: PeerForm): string {
  const base = peerLabel(p)
    .replace(/[^A-Za-z0-9_=+.-]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 15);
  return `${base === '' ? 'home' : base}.conf`;
}
