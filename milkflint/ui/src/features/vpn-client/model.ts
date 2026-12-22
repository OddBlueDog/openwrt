// The VPN client as the page edits it, and the sections that make it. Each
// tunnel is OpenWrt's own interface: WireGuard's (one peer, the provider's
// server) or an OpenVPN one (OpenWrt's openvpn init runs the provider's
// config, kept on the router, on a device of the tunnel's name; netifd sees
// it as an unmanaged interface). Its routes go in a table of its own, so
// nothing uses it by itself. fw4 MARK rules mark the chosen devices'
// traffic with the tunnel's mark as it arrives, and netifd's routing rules
// send marked traffic: first to the main table's own routes but not its
// default (the home and guest networks, remote access, stay reachable),
// then into the tunnel's table, and with the kill switch to nowhere, when
// the tunnel has no route. The router's own traffic isn't marked, so it
// goes out as before. Each zone masquerades, as the internet's does.
//
// Tunnels come in an order: a device that two of them name goes through
// the first. The page writes each tunnel's share (what it names less what
// the tunnels before it took), so no two marking rules ever match the same
// device and their order in the file doesn't matter. Sites that go direct
// are a list of names in dhcp's ipset section: dnsmasq puts their addresses
// in two fw4 sets as it answers, and the marking rules leave traffic to
// those addresses alone, so it goes out by the internet port. Everything is
// read back from those sections, so a change made in LuCI shows here.
import { z } from 'zod';
import { type HostHint, hintName, inSubnet, intToIp, ipToInt, type Lease, overlaps } from '@/lib/api/network';
import { formErrors } from '@/lib/form/errors';
import { listText } from '@/lib/format';
import { type Owned, reconcile, type Wanted } from '@/lib/api/owned';
import { bool, type Change, type Section, str } from '@/lib/api/uci';
import type { Imported } from '@/lib/api/openvpn';
import { isKey, joinEndpoint, parseConf, type Tunnel, type WgConf } from '@/lib/api/wireguard';
import { validHost } from '@/lib/hostnames';
import { addressListError, ipv4Error, isIpv4, leadingZerosError, looksLikeIpv4 } from '@/lib/schemas';
import { isMac } from '../firewall/model';
import { cakeRttMs, optValue, withOpts } from '../sqm/gso';
import { internetQueue, uploadMemoryOf, vpnMemlimit } from '../sqm/model';
import { EXTRA_IDS, type ExtraId } from '../networks';
import type { Profile } from './profiles';
import {
  DIRECT_DNS,
  DIRECT_SET4,
  DIRECT_SET6,
  forwardSection,
  isTunnelName,
  LEGACY_FIREWALL,
  LEGACY_META,
  leakSection,
  mark6Section,
  markSection,
  ORDER_SECTION,
  ORDER_TYPE,
  peerSection,
  peerType,
  pointerOption,
  PROFILES_POINTER,
  queueSection,
  route6Section,
  routeSection,
  slotMark,
  slotPriority,
  slotTable,
  type SourceZone,
  SOURCE_ZONES,
  TUNNEL_META_TYPE,
  tunnelFirewall,
  type TunnelKind,
  tunnelRules,
  tunnelRules6,
} from './sections';

export const DEFAULT_PORT = '51820';
export const DEFAULT_KEEPALIVE = '25';
/** The tunnel's rates start this far under the internet port's: its own headers (60–80 bytes a packet) have to fit. */
export const TUNNEL_SHARE = 0.92;
/** Sites that go direct, at most. */
export const MAX_DIRECT = 500;
/** A tunnel's name on the page, at most. */
export const MAX_LABEL = 32;

/** Which home-network devices use a tunnel; guest and VLAN networks are all or nothing. */
export type Who = 'all' | 'only' | 'except' | 'none';

const tunnelFields = z.object({
  /** its interface, and every section's name: wg_out, ovpn_out2… */
  name: z.string(),
  kind: z.enum(['wireguard', 'openvpn']),
  /** its mark, table, rules' priorities and DNS forwarder's port follow from this */
  slot: z.number(),
  /** what the page calls it: "Mullvad Sweden", "Work" */
  label: z.string(),
  enabled: z.boolean(),
  // ---- WireGuard ----
  privateKey: z.string(),
  /** its addresses in the provider's network, e.g. 10.64.12.7/32 and an IPv6 one */
  addresses: z.array(z.string()),
  mtu: z.string(),
  /** the provider's server */
  publicKey: z.string(),
  presharedKey: z.string(),
  endpointHost: z.string(),
  endpointPort: z.string(),
  keepalive: z.string(),
  // ---- OpenVPN ----
  /** the provider's config as the router keeps it (checked, with anything that runs programs left out) */
  ovpnConfig: z.string(),
  /** where it connects, as its config says: "nl1.example.com 1194 (UDP)" */
  ovpnServer: z.string(),
  /** the server asks for a username and password */
  ovpnAuth: z.boolean(),
  username: z.string(),
  password: z.string(),
  /** its private key is encrypted */
  ovpnKeyPassword: z.boolean(),
  keyPassword: z.string(),
  // ---- who and how ----
  who: z.enum(['all', 'only', 'except', 'none']),
  /** the devices "only" or "except" means, by MAC (lower case) */
  macs: z.array(z.string()),
  /** the guest and VLAN networks whose every device goes through it */
  guests: z.array(z.enum(EXTRA_IDS)),
  killSwitch: z.boolean(),
  /** whether the tunnel's devices use the VPN provider's DNS instead of the router's */
  useVpnDns: z.boolean(),
  /** the provider's DNS servers (WireGuard: [Interface] DNS; OpenVPN: empty for what the server sends) */
  dns: z.array(z.string()),
  /** a Smart Queue inside the tunnel */
  shaper: z.boolean(),
  downMbit: z.string(),
  upMbit: z.string(),
});

export type TunnelForm = z.infer<typeof tunnelFields>;

/** The form's top-level fields, for setting several at once. */
export const tunnelFormKeys = tunnelFields.keyof().options;

/** The page's own settings: the sites that go direct, for every tunnel. */
const directFields = z.object({ direct: z.array(z.string()) });
export type DirectForm = z.infer<typeof directFields>;

export interface Device {
  mac: string;
  name: string | undefined;
  ip: string | undefined;
}

/**
 * The home network's devices to pick from, by DHCP lease and the router's
 * host hints: those with an address on the home network that isn't the
 * router's own (the hints also hold the router's bridges and internet port,
 * the internet provider's gateway and Smart Queue's ifb interfaces).
 * `own` is every IPv4 address the router has.
 */
export function homeDevices(
  leases: readonly Lease[],
  hints: Readonly<Record<string, HostHint>>,
  lan: { ip: number; prefix: number } | undefined,
  own: readonly number[],
): Device[] {
  const atHome = (ip: string | undefined): boolean => {
    const n = ipToInt(ip ?? '');
    return n !== undefined && !own.includes(n) && (lan === undefined || overlaps(n, 32, lan.ip, lan.prefix));
  };
  const hintOf = new Map(Object.entries(hints).map(([mac, h]) => [mac.toLowerCase(), h]));
  const byMac = new Map<string, Device>();
  for (const l of leases) {
    const mac = l.macaddr.toLowerCase();
    if (atHome(l.ipaddr)) byMac.set(mac, { mac, name: l.hostname ?? hintName(hintOf.get(mac)), ip: l.ipaddr });
  }
  for (const [mac, h] of hintOf) {
    const ip = h.ipaddrs?.find(atHome);
    if (!byMac.has(mac) && ip !== undefined) byMac.set(mac, { mac, name: hintName(h), ip });
  }
  return [...byMac.values()].sort((a, b) => (a.name ?? a.ip ?? a.mac).localeCompare(b.name ?? b.ip ?? b.mac));
}

/** A device in the picker: its name, with its address when another has the same name. */
export function pickerLabel(d: Device, all: readonly Device[]): string {
  if (d.name === undefined) return d.ip ?? d.mac;
  return all.some((x) => x !== d && x.name === d.name) ? `${d.name} (${d.ip ?? d.mac})` : d.name;
}

export interface ClientData {
  /** WireGuard is in the image (and the VPN pages' plugin) */
  installed: boolean;
  /** OpenVPN is in the image (and its plugin) */
  openvpn: boolean;
  /** the tunnels as saved, first first */
  tunnels: TunnelForm[];
  /** the sites that go direct as saved: dhcp.wg_out_direct's domain list, LuCI's additions included */
  direct: string[];
  /** each WireGuard tunnel's peer section: <tunnel>_server, or one LuCI made */
  peerSections: Record<string, string>;
  present: {
    network: Section[];
    firewall: Section[];
    sqm: Section[] | undefined;
    milkflint: Section[];
    /** for the sites that go direct; undefined: none of it is there */
    dhcp?: Section[] | undefined;
    /** /etc/config/openvpn; undefined without OpenVPN */
    openvpn?: Section[] | undefined;
  };
  wanZone: string;
  lanZone: string;
  /** the guest and VLAN networks there are, by zone */
  /** the guest networks and subnets there are; `noInternet`: one with no way out of its own (Subnets & VLANs' "No internet"), which a tunnel would give one */
  guestZones: { id: ExtraId; label: string; noInternet?: boolean }[];
  devices: Device[];
  /** SQM is installed */
  sqm: boolean;
  /** the internet port's queue, Mbit/s: what a tunnel's rates start from */
  wanRates: { down: number; up: number } | undefined;
  lan: { ip: number; prefix: number } | undefined;
  taken: { ip: number; prefix: number; name: string }[];
  /**
   * AdGuard Home on the router (its page): 'tunnel' sends a tunnel's
   * devices' lookups through it, to the DNS page's servers; 'automatic'
   * can't (the DNS page uses the internet provider's servers, which don't
   * answer through a VPN); undefined: it's off, or not in this firmware.
   */
  adguard?: 'tunnel' | 'automatic' | undefined;
  /** the IPv4 DNS servers the DNS page's device-DNS card tells the home network's devices to use (dhcp_option 6); none: the router */
  deviceDns?: string[] | undefined;
  /** the saved WireGuard profiles (milkflint vpnp_*), in file order */
  profiles: Profile[];
  /** each tunnel's active profile: none, or when the pointer names one that's gone */
  actives: Record<string, string | undefined>;
  /**
   * The router's dnsmasq can fill nftables sets (dnsmasq-full), which sites
   * that go direct need: the basic build starts without them (OpenWrt's
   * dnsmasq init leaves out an option the binary doesn't have), so the list
   * would quietly do nothing. Not true (an older image): the list isn't
   * offered, written or checked.
   */
  nftset?: boolean | undefined;
}

export type Errors = Partial<Record<string, string>>;

/** A new tunnel: everything on, as it's meant to be used. */
export function blankTunnel(kind: TunnelKind, name: string, slot: number, d: Pick<ClientData, 'wanRates' | 'sqm'>): TunnelForm {
  return {
    name,
    kind,
    slot,
    label: '',
    enabled: true,
    privateKey: '',
    addresses: [],
    mtu: '',
    publicKey: '',
    presharedKey: '',
    endpointHost: '',
    endpointPort: DEFAULT_PORT,
    keepalive: DEFAULT_KEEPALIVE,
    ovpnConfig: '',
    ovpnServer: '',
    ovpnAuth: false,
    username: '',
    password: '',
    ovpnKeyPassword: false,
    keyPassword: '',
    who: 'all',
    macs: [],
    guests: [],
    killSwitch: true,
    useVpnDns: true,
    dns: [],
    shaper: d.sqm && d.wanRates !== undefined,
    downMbit: d.wanRates === undefined ? '' : String(Math.floor(d.wanRates.down * TUNNEL_SHARE)),
    upMbit: d.wanRates === undefined ? '' : String(Math.floor(d.wanRates.up * TUNNEL_SHARE)),
  };
}

/** Its name on the page: its label, or its server's name, or its kind's. */
export function labelOf(t: TunnelForm): string {
  const set = t.label.trim();
  if (set !== '') return set;
  const host = t.kind === 'openvpn' ? t.ovpnServer.split(/\s+/)[0] : t.endpointHost.trim();
  if (host !== undefined && host !== '') return host;
  return t.kind === 'openvpn' ? 'OpenVPN tunnel' : 'WireGuard tunnel';
}

export const kindName = (k: TunnelKind): string => (k === 'openvpn' ? 'OpenVPN' : 'WireGuard');

const isIpv6Address = (s: string): boolean => /^[0-9a-f:]+$/i.test(s) && s.includes(':') && s.split('::').length <= 2;

/** An address rather than a search domain, as a .conf's DNS line has both (one with leading zeros too, to be shown with its error). */
export function isDnsAddress(s: string): boolean {
  return ipToInt(s) !== undefined || isIpv6Address(s);
}

/** The VPN's DNS servers as typed (keeps a trailing comma while typing), without blanks. */
export function dnsOf(t: Pick<TunnelForm, 'dns'>): string[] {
  return t.dns.map((a) => a.trim()).filter((a) => a !== '');
}

/** The VPN DNS servers that can actually be reached through the tunnel (IPv6 only when it has IPv6). */
export function activeDnsOf(t: TunnelForm): string[] {
  return dnsOf(t).filter((a) => !a.includes(':') || hasIpv6(t));
}

/** A provider's WireGuard .conf into a tunnel: its keys, addresses, DNS and server. */
export function fromConf(t: TunnelForm, c: WgConf): TunnelForm {
  const dns = c.dns.filter(isDnsAddress);
  return {
    ...t,
    privateKey: c.privateKey,
    addresses: c.addresses,
    mtu: c.mtu,
    publicKey: c.peer.publicKey,
    presharedKey: c.peer.presharedKey,
    endpointHost: c.peer.endpointHost,
    endpointPort: c.peer.endpointPort === '' ? DEFAULT_PORT : c.peer.endpointPort,
    keepalive: c.peer.keepalive === '' ? DEFAULT_KEEPALIVE : c.peer.keepalive,
    dns,
    useVpnDns: t.useVpnDns || (dnsOf(t).length === 0 && dns.length > 0),
  };
}

/** A provider's WireGuard .conf text into a tunnel, with what of it isn't used; or why it can't be read. */
export function readConf(t: TunnelForm, text: string): { form: TunnelForm; notes: string[] } | { error: string } {
  const conf = parseConf(text);
  if ('error' in conf) return { error: `That isn’t a WireGuard config this page can use: ${conf.error}` };
  const next = fromConf(t, conf);
  const notes: string[] = [];
  const skippedDns = conf.dns.filter((x) => !next.dns.includes(x));
  if (skippedDns.length > 0)
    notes.push(`Its search domain${skippedDns.length === 1 ? '' : 's'} (${skippedDns.join(', ')}) aren’t used.`);
  if (next.dns.length === 0 && next.useVpnDns)
    notes.push(
      'It didn’t list a DNS server: enter one under “Use VPN’s DNS”, or turn that switch off to keep this router’s DNS.',
    );
  else if (next.dns.length > 0 && !next.useVpnDns)
    notes.push(`Its DNS server (${next.dns.join(', ')}) was saved, ready if you turn “Use VPN’s DNS” back on.`);
  const all =
    conf.peer.allowedIps.length === 0 || (conf.peer.allowedIps.includes('0.0.0.0/0') && conf.peer.allowedIps.includes('::/0'));
  if (!all)
    notes.push(
      `Its AllowedIPs (${conf.peer.allowedIps.join(', ')}) are replaced: this page sends all of a device’s traffic through the VPN.`,
    );
  return { form: next, notes };
}

/** What an OpenVPN file read in means for the form, and what to tell about it. */
export function fromImported(t: TunnelForm, i: Imported): { form: TunnelForm; notes: string[]; warn: string[] } {
  const remote = i.remotes[0];
  const more = i.remotes.length > 1 ? ` (and ${String(i.remotes.length - 1)} more)` : '';
  const form: TunnelForm = {
    ...t,
    ovpnConfig: i.path,
    ovpnServer:
      remote === undefined ? '' : `${remote.host} ${remote.port} (${remote.proto.toUpperCase().replace(/[46]$/, '')})${more}`,
    ovpnAuth: i.auth,
    username: i.auth ? (i.username ?? t.username) : '',
    password: i.auth ? (i.password ?? t.password) : '',
    ovpnKeyPassword: i.keyPassword,
    keyPassword: i.keyPassword ? t.keyPassword : '',
  };
  const notes = [...i.notes];
  if (i.dropped.length > 0)
    notes.push(
      `Left out, as they’d run programs or change the router: ${i.dropped.join(', ')}. The page sets these parts up itself.`,
    );
  const warn = i.compress
    ? [
        'It asks for compression, which is kept so the server agrees, but it’s slower and weaker: ask your provider for a config without it.',
      ]
    : [];
  return { form, notes, warn };
}

/** Its addresses as typed (the field keeps a trailing comma while typing), without the blanks. */
export function addressesOf(t: Pick<TunnelForm, 'addresses'>): string[] {
  return t.addresses.map((a) => a.trim()).filter((a) => a !== '');
}

/**
 * IPv6 goes through it: a WireGuard tunnel with an IPv6 address; an
 * OpenVPN one whenever its server gives it one (until then, and with a
 * server that doesn't, its devices' IPv6 is blocked rather than going round
 * it).
 */
export function hasIpv6(t: TunnelForm): boolean {
  return t.kind === 'openvpn' || addressesOf(t).some((a) => a.includes(':'));
}

function v4Of(address: string): { ip: number; prefix: number } | undefined {
  const [ip = '', bits = '32'] = address.split('/');
  const n = ipToInt(ip);
  return n === undefined || !/^\d+$/.test(bits) ? undefined : { ip: n, prefix: Number(bits) };
}

const HOSTNAME = /^(?=.{1,253}$)([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?)(\.[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?)*$/i;

function portOk(v: string, lo: number): boolean {
  return /^\d+$/.test(v) && Number(v) >= lo && Number(v) <= 65535;
}

/** Where each check's message goes in the form, by the key the sheet shows it under. */
const FIELD_OF = {
  private: 'privateKey',
  public: 'publicKey',
  psk: 'presharedKey',
  host: 'endpointHost',
  port: 'endpointPort',
  addresses: 'addresses',
  mtu: 'mtu',
  keepalive: 'keepalive',
  config: 'ovpnConfig',
  username: 'username',
  password: 'password',
  keyPassword: 'keyPassword',
  label: 'label',
  dns: 'dns',
  macs: 'macs',
  who: 'who',
  shaper: 'shaper',
} as const satisfies Record<string, keyof TunnelForm>;

const isCheckKey = (key: string): key is keyof typeof FIELD_OF => Object.hasOwn(FIELD_OF, key);

/** A tunnel's checks against the router as loaded (its own networks) and the other tunnels (their names). */
export function tunnelFormSchema(d: ClientData, others: readonly TunnelForm[]): z.ZodType<TunnelForm, TunnelForm> {
  return tunnelFields.superRefine((t, ctx) => {
    for (const [key, message] of Object.entries(checks(t, d, others))) {
      if (message !== undefined && isCheckKey(key)) ctx.addIssue({ code: 'custom', path: [FIELD_OF[key]], message });
    }
  });
}

/** The schema's verdict by the keys the sheet shows them under: private, public, host, port, config… */
export function tunnelErrors(t: TunnelForm, d: ClientData, others: readonly TunnelForm[]): Errors {
  const found = formErrors(tunnelFormSchema(d, others), t);
  const e: Errors = {};
  for (const [key, field] of Object.entries(FIELD_OF)) {
    const message = found[field];
    if (message !== undefined) e[key] = message;
  }
  return e;
}

function wireguardChecks(t: TunnelForm, d: ClientData, e: Errors): void {
  if (!isKey(t.privateKey)) e['private'] = 'The private key from the provider’s config ([Interface] PrivateKey).';
  if (!isKey(t.publicKey)) e['public'] = 'The server’s public key ([Peer] PublicKey).';
  if (t.presharedKey !== '' && !isKey(t.presharedKey)) e['psk'] = 'A WireGuard key, or empty.';
  const host = t.endpointHost.trim();
  if (host === '') e['host'] = 'The server’s address ([Peer] Endpoint).';
  // four numbers are an address, never a name: 203.0.113.010 would be read as octal or not at all
  else if (looksLikeIpv4(host)) {
    const bad = ipv4Error(host, 'A hostname or an address.');
    if (bad !== undefined) e['host'] = bad;
  } else if (!host.includes(':') && !HOSTNAME.test(host)) e['host'] = 'A hostname or an address.';
  if (!portOk(t.endpointPort, 1)) e['port'] = 'A port from 1 to 65535.';
  const v4 = addressesOf(t)
    .map(v4Of)
    .filter((a) => a !== undefined);
  const zeros = addressesOf(t)
    .map(leadingZerosError)
    .find((z) => z !== undefined);
  if (zeros !== undefined) e['addresses'] = zeros;
  else if (v4.length === 0) e['addresses'] = 'At least one IPv4 address ([Interface] Address), like 10.64.12.7/32.';
  else {
    // a provider can give every config the same host address (a /32): two of its
    // tunnels then share it, each in its own table; a wider one would put a
    // second route to that network beside the first in the main table
    const shared = (a: { prefix: number }, x: { prefix: number; name: string }): boolean =>
      isTunnelName(x.name) && a.prefix === 32 && x.prefix === 32;
    const clash = v4.find(
      (a) =>
        (d.lan !== undefined && overlaps(a.ip, a.prefix, d.lan.ip, d.lan.prefix)) ||
        d.taken.some((x) => x.name !== t.name && !shared(a, x) && overlaps(a.ip, a.prefix, x.ip, x.prefix)),
    );
    if (clash !== undefined) e['addresses'] = `${intToIp(clash.ip)} is inside one of this router’s own networks.`;
  }
  const mtu = mtuError(t.mtu, 'or empty for 1420');
  if (mtu !== undefined) e['mtu'] = mtu;
  if (t.keepalive !== '' && !portOk(t.keepalive, 0)) e['keepalive'] = 'Seconds, or empty.';
}

/** A tunnel's MTU as entered: from 1280 (IPv6's least) to 1500, or empty. */
function mtuError(mtu: string, empty: string): string | undefined {
  if (mtu === '' || (/^\d+$/.test(mtu) && Number(mtu) >= 1280 && Number(mtu) <= 1500)) return undefined;
  return `From 1280 to 1500, ${empty}.`;
}

function openvpnChecks(t: TunnelForm, e: Errors): void {
  if (t.ovpnConfig === '') e['config'] = 'Choose the provider’s OpenVPN file (.ovpn).';
  const mtu = mtuError(t.mtu, 'or empty for what fits on the line');
  if (mtu !== undefined) e['mtu'] = mtu;
  if (t.ovpnAuth) {
    if (t.username.trim() === '') e['username'] = 'The username the provider gave you.';
    if (t.password === '') e['password'] = 'The password that goes with it.';
  }
  if (/[\n\r]/.test(t.username) || /[\n\r]/.test(t.password)) e['password'] = 'No line breaks in a username or password.';
  if (t.ovpnKeyPassword && t.keyPassword === '') e['keyPassword'] = 'Its key is locked with a password: enter it.';
}

function checks(t: TunnelForm, d: ClientData, others: readonly TunnelForm[]): Errors {
  const e: Errors = {};
  if (t.kind === 'wireguard') wireguardChecks(t, d, e);
  else openvpnChecks(t, e);
  const label = t.label.trim();
  if (label.length > MAX_LABEL) e['label'] = `At most ${String(MAX_LABEL)} characters.`;
  else if (label !== '' && others.some((o) => o.name !== t.name && labelOf(o).toLowerCase() === label.toLowerCase()))
    e['label'] = 'Another tunnel has this name.';
  const dns = dnsOf(t);
  const dnsError = addressListError(
    dns,
    (a) => isIpv4(a) || isIpv6Address(a),
    'One or more IP addresses, separated by commas (like 10.64.0.1).',
  );
  if (dnsError !== undefined) {
    e['dns'] = dnsError;
  } else if (t.useVpnDns && t.kind === 'wireguard') {
    if (dns.length === 0) e['dns'] = 'Enter the VPN’s DNS server ([Interface] DNS), or turn off “Use VPN’s DNS”.';
    else if (!hasIpv6(t) && !dns.some((a) => ipToInt(a) !== undefined))
      e['dns'] = 'Add an IPv4 DNS server: this tunnel has no IPv6 address.';
  }
  if ((t.who === 'only' || t.who === 'except') && t.macs.length === 0) e['macs'] = 'Add at least one device.';
  if (t.macs.some((m) => !isMac(m))) e['macs'] = 'One of these isn’t a MAC address.';
  if (t.who === 'none' && t.guests.length === 0) e['who'] = 'Pick who uses it: home-network devices, a network, or both.';
  if (t.shaper) {
    const rate = (v: string): boolean => /^\d+(\.\d+)?$/.test(v) && Number(v) > 0;
    if (!rate(t.downMbit) || !rate(t.upMbit)) e['shaper'] = 'Both rates, in Mbit/s.';
  }
  return e;
}

/** The sites that go direct: names as this list takes them, at most MAX_DIRECT. */
export function directSchema(d: Pick<ClientData, 'nftset'>): z.ZodType<DirectForm, DirectForm> {
  return directFields.superRefine((f, ctx) => {
    // the field cleans what's typed; this is for a list edited in LuCI
    if (d.nftset !== true) return;
    const bad = f.direct.filter((s) => !validHost(s));
    if (bad.length > 0)
      ctx.addIssue({ code: 'custom', path: ['direct'], message: `Not a site’s name as this list takes it: ${bad.join(', ')}.` });
    else if (f.direct.length > MAX_DIRECT)
      ctx.addIssue({ code: 'custom', path: ['direct'], message: `At most ${String(MAX_DIRECT)} sites.` });
  });
}

// ---- who goes through which tunnel ----

/**
 * A set of a zone's devices: some of them (`all` false: these MACs), or all
 * but some (`all` true: all but these).
 */
export interface DeviceSet {
  all: boolean;
  macs: string[];
}

const NONE: DeviceSet = { all: false, macs: [] };

/** What a tunnel names in a zone. */
export function claimOf(t: TunnelForm, zone: SourceZone): DeviceSet {
  if (zone !== 'lan') return t.guests.includes(zone) ? { all: true, macs: [] } : NONE;
  switch (t.who) {
    case 'all':
      return { all: true, macs: [] };
    case 'only':
      return { all: false, macs: t.macs };
    case 'except':
      return { all: true, macs: t.macs };
    case 'none':
      return NONE;
  }
}

const has = (macs: readonly string[], m: string): boolean => macs.includes(m);

function union(a: DeviceSet, b: DeviceSet): DeviceSet {
  if (!a.all && !b.all) return { all: false, macs: [...new Set([...a.macs, ...b.macs])] };
  if (a.all && b.all) return { all: true, macs: a.macs.filter((m) => has(b.macs, m)) };
  const [some, but] = a.all ? [b, a] : [a, b];
  return { all: true, macs: but.macs.filter((m) => !has(some.macs, m)) };
}

function minus(a: DeviceSet, b: DeviceSet): DeviceSet {
  if (!a.all && !b.all) return { all: false, macs: a.macs.filter((m) => !has(b.macs, m)) };
  if (!a.all && b.all) return { all: false, macs: a.macs.filter((m) => has(b.macs, m)) };
  if (a.all && !b.all) return { all: true, macs: [...new Set([...a.macs, ...b.macs])] };
  return { all: false, macs: b.macs.filter((m) => !has(a.macs, m)) };
}

export const isEmptySet = (s: DeviceSet): boolean => !s.all && s.macs.length === 0;

/**
 * Each tunnel's share of each zone: what it names, less what the tunnels
 * on before it took (a tunnel that's off takes nothing). In order, by name.
 */
export function shares(tunnels: readonly TunnelForm[]): Map<string, Map<SourceZone, DeviceSet>> {
  const taken = new Map<SourceZone, DeviceSet>(SOURCE_ZONES.map((z) => [z, NONE]));
  const out = new Map<string, Map<SourceZone, DeviceSet>>();
  for (const t of tunnels) {
    const mine = new Map<SourceZone, DeviceSet>();
    for (const z of SOURCE_ZONES) {
      const claim = claimOf(t, z);
      const before = taken.get(z) ?? NONE;
      mine.set(z, minus(claim, before));
      if (t.enabled) taken.set(z, union(before, claim));
    }
    out.set(t.name, mine);
  }
  return out;
}

/** The home-network devices a tunnel names that an earlier tunnel (on) takes first, with that tunnel. */
export function lostTo(tunnels: readonly TunnelForm[], t: TunnelForm): { tunnel: TunnelForm; zones: SourceZone[] }[] {
  const out: { tunnel: TunnelForm; zones: SourceZone[] }[] = [];
  let left = new Map<SourceZone, DeviceSet>(SOURCE_ZONES.map((z) => [z, claimOf(t, z)]));
  for (const o of tunnels) {
    if (o.name === t.name) break;
    if (!o.enabled) continue;
    const zones: SourceZone[] = [];
    const next = new Map<SourceZone, DeviceSet>();
    for (const z of SOURCE_ZONES) {
      const mine = left.get(z) ?? NONE;
      const after = minus(mine, claimOf(o, z));
      // something of this zone went to o
      if (!isEmptySet(mine) && JSON.stringify(after) !== JSON.stringify(mine)) zones.push(z);
      next.set(z, after);
    }
    left = next;
    if (zones.length > 0) out.push({ tunnel: o, zones });
  }
  return out;
}

// ---- the sections ----

/** Every section a tunnel may own, by its name. */
function tunnelOwned(name: string, d: ClientData): Owned[] {
  return [
    { config: 'network', name },
    ...d.present.network.filter((s) => s['.type'] === peerType(name)).map((s) => ({ config: 'network', name: s['.name'] })),
    { config: 'network', name: routeSection(name) },
    { config: 'network', name: route6Section(name) },
    ...[...tunnelRules(name), ...tunnelRules6(name)].map((n) => ({ config: 'network', name: n })),
    ...tunnelFirewall(name).map((n) => ({ config: 'firewall', name: n })),
    ...(d.present.openvpn === undefined || !name.startsWith('ovpn_') ? [] : [{ config: 'openvpn', name }]),
    ...(d.present.sqm === undefined ? [] : [{ config: 'sqm', name: queueSection(name) }]),
    { config: 'milkflint', name },
  ];
}

/** The tunnels the router has: every interface with a tunnel's name. */
export function presentTunnels(network: readonly Section[]): string[] {
  return network.filter((s) => s['.type'] === 'interface' && isTunnelName(s['.name'])).map((s) => s['.name']);
}

function owned(d: ClientData, tunnels: readonly TunnelForm[]): Owned[] {
  const names = [...new Set([...presentTunnels(d.present.network), ...tunnels.map((t) => t.name)])];
  return [
    ...names.flatMap((n) => tunnelOwned(n, d)),
    { config: 'firewall', name: DIRECT_SET4 },
    { config: 'firewall', name: DIRECT_SET6 },
    ...LEGACY_FIREWALL.map((name) => ({ config: 'firewall', name })),
    { config: 'dhcp', name: DIRECT_DNS },
    { config: 'milkflint', name: ORDER_SECTION },
    { config: 'milkflint', name: LEGACY_META },
  ];
}

/** The sites a save writes: none where dnsmasq can't fill the sets, nor without a tunnel. */
function directIn(direct: readonly string[], tunnels: readonly TunnelForm[], d: Pick<ClientData, 'nftset'>): string[] {
  return d.nftset === true && tunnels.length > 0 ? [...direct] : [];
}

/** The zones a tunnel has devices in, as shared out: home network first. */
export function zonesOf(share: ReadonlyMap<SourceZone, DeviceSet> | undefined): SourceZone[] {
  return SOURCE_ZONES.filter((z) => share !== undefined && !isEmptySet(share.get(z) ?? NONE));
}

/** fw4's src_mac for a share: the MACs it has, or the ones it doesn't ("!mac"), or none for a whole zone. */
function srcMac(s: DeviceSet): string[] | undefined {
  if (!s.all) return s.macs;
  return s.macs.length === 0 ? undefined : s.macs.map((m) => `!${m}`);
}

/** One tunnel's sections, for its share of the zones. */
function tunnelWanted(t: TunnelForm, share: ReadonlyMap<SourceZone, DeviceSet>, direct: boolean, d: ClientData): Wanted[] {
  const on = t.enabled;
  const name = t.name;
  // fw4's default is on: unset rather than '1', as LuCI does
  const enabled = on ? undefined : '0';
  const disabled = on ? undefined : '1';
  const mark = slotMark(t.slot);
  const table = slotTable(t.slot);
  const prio = slotPriority(t.slot);
  const ovpn = t.kind === 'openvpn';
  const v6 = hasIpv6(t);
  const zoneOf = (z: SourceZone): string => (z === 'lan' ? d.lanZone : z);
  const zoneLabel = (z: SourceZone): string =>
    z === 'lan' ? 'Home' : (d.guestZones.find((g) => g.id === z)?.label ?? z).replace(/[^A-Za-z0-9]+/g, '-');
  const tag = labelOf(t)
    .replace(/[^A-Za-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 24);
  const rule = (rname: string, type: 'rule' | 'rule6', values: Record<string, string>): Wanted => ({
    config: 'network',
    type,
    name: rname,
    values: { mark, ...values, disabled },
  });
  const w: Wanted[] = [];
  if (ovpn) {
    w.push(
      { config: 'network', type: 'interface', name, values: { proto: 'none', device: name, disabled } },
      {
        config: 'network',
        type: 'route',
        name: routeSection(name),
        values: { interface: name, target: '0.0.0.0/0', table, disabled },
      },
      {
        config: 'network',
        type: 'route6',
        name: route6Section(name),
        values: { interface: name, target: '::/0', table, disabled },
      },
    );
    if (d.present.openvpn !== undefined) {
      w.push({
        config: 'openvpn',
        type: 'openvpn',
        name,
        values: {
          enabled: on ? '1' : '0',
          config: t.ovpnConfig,
          dev: name,
          dev_type: 'tun',
          username: t.ovpnAuth ? t.username.trim() : undefined,
          password: t.ovpnAuth ? t.password : undefined,
          cert_password: t.ovpnKeyPassword ? t.keyPassword : undefined,
        },
      });
    }
  } else {
    w.push(
      {
        config: 'network',
        type: 'interface',
        name,
        values: {
          proto: 'wireguard',
          private_key: t.privateKey,
          addresses: addressesOf(t),
          mtu: t.mtu === '' ? undefined : t.mtu,
          ip4table: table,
          ip6table: table,
          // netifd's own route to the server would hold the tunnel to one
          // line, dead or not, where Multi-WAN has moved on to another. The
          // tunnel's default route is in its own table, so it needs none.
          nohostroute: '1',
          disabled,
        },
      },
      {
        config: 'network',
        type: peerType(name),
        name: d.peerSections[name] ?? peerSection(name),
        values: {
          description: t.endpointHost.trim(),
          public_key: t.publicKey,
          preshared_key: t.presharedKey === '' ? undefined : t.presharedKey,
          endpoint_host: t.endpointHost.trim(),
          endpoint_port: t.endpointPort,
          allowed_ips: ['0.0.0.0/0', '::/0'],
          route_allowed_ips: '1',
          persistent_keepalive: t.keepalive === '' ? undefined : t.keepalive,
        },
      },
    );
  }
  // past the main table's own routes, but not its default route
  w.push(
    rule(`${name}_main`, 'rule', { lookup: 'main', suppress_prefixlength: '0', priority: String(prio) }),
    rule(`${name}_via`, 'rule', { lookup: table, priority: String(prio + 1) }),
  );
  if (t.killSwitch) w.push(rule(`${name}_kill`, 'rule', { action: 'unreachable', priority: String(prio + 2) }));
  w.push(rule(`${name}_main6`, 'rule6', { lookup: 'main', suppress_prefixlength: '0', priority: String(prio) }));
  if (v6) w.push(rule(`${name}_via6`, 'rule6', { lookup: table, priority: String(prio + 1) }));
  // without IPv6 in the tunnel (and always for OpenVPN, whose server may not give it), those devices' IPv6 has nowhere to go rather than going out unprotected
  if (t.killSwitch || !v6 || ovpn) w.push(rule(`${name}_kill6`, 'rule6', { action: 'unreachable', priority: String(prio + 2) }));
  // the DNS forwarder's lookups, bound to the tunnel but not marked: into its table (IPv6 has no other way there)
  const out = (rname: string, type: 'rule' | 'rule6'): Wanted => ({
    config: 'network',
    type,
    name: rname,
    values: { out: name, lookup: table, priority: String(prio + 3), disabled },
  });
  w.push(out(`${name}_out`, 'rule'));
  if (v6) w.push(out(`${name}_out6`, 'rule6'));

  w.push({
    config: 'firewall',
    type: 'zone',
    name,
    values: {
      name,
      network: [name],
      input: 'REJECT',
      output: 'ACCEPT',
      forward: 'REJECT',
      masq: '1',
      masq6: v6 ? '1' : undefined,
      mtu_fix: '1',
      enabled,
    },
  });
  for (const z of zonesOf(share)) {
    const src = zoneOf(z);
    const set = share.get(z) ?? NONE;
    w.push({ config: 'firewall', type: 'forwarding', name: forwardSection(name, z), values: { src, dest: name, enabled } });
    const markRule = (rname: string, family: string, ipset: string | undefined): Wanted => ({
      config: 'firewall',
      type: 'rule',
      name: rname,
      values: {
        name: `Mark-VPN-${tag}-${zoneLabel(z)}`,
        src,
        dest: '*',
        proto: 'all',
        family,
        src_mac: srcMac(set),
        ipset,
        target: 'MARK',
        set_xmark: mark,
        enabled,
      },
    });
    if (direct) {
      // traffic to the sites that go direct isn't marked: it goes out by the internet port
      w.push(markRule(markSection(name, z), 'ipv4', `!${DIRECT_SET4} dest`));
      w.push(markRule(mark6Section(name, z), 'ipv6', `!${DIRECT_SET6} dest`));
    } else {
      w.push(markRule(markSection(name, z), 'any', undefined));
    }
    if (t.killSwitch) {
      w.push({
        config: 'firewall',
        type: 'rule',
        name: leakSection(name, z),
        values: {
          name: `Block-VPN-Leak-${tag}-${zoneLabel(z)}`,
          src,
          dest: d.wanZone,
          proto: 'all',
          family: 'any',
          mark,
          target: 'DROP',
          enabled,
        },
      });
    }
  }

  if (t.shaper && d.present.sqm !== undefined) {
    const kbit = (v: string): string => String(Math.round(Number(v) * 1000));
    w.push({
      config: 'sqm',
      type: 'queue',
      name: queueSection(name),
      values: {
        enabled: on ? '1' : '0',
        interface: name,
        // on the tunnel, what arrives is the download
        download: kbit(t.downMbit),
        upload: kbit(t.upMbit),
        qdisc: 'cake',
        script: 'piece_of_cake.qos',
        linklayer: 'none',
        qdisc_advanced: '1',
        qdisc_really_really_advanced: '1',
        // fair per device: by the address behind the masquerade (nat), each way
        iqdisc_opts: 'dual-dsthost nat',
        eqdisc_opts: 'dual-srchost nat',
      },
    });
  }
  w.push({
    config: 'milkflint',
    type: TUNNEL_META_TYPE,
    name,
    values: {
      label: t.label.trim() === '' ? undefined : t.label.trim(),
      who: t.who,
      macs: t.who === 'only' || t.who === 'except' ? t.macs : undefined,
      guests: t.guests,
      use_vpn_dns: t.useVpnDns ? '1' : '0',
      dns: dnsOf(t),
      server: ovpn && t.ovpnServer !== '' ? t.ovpnServer : undefined,
      // OpenVPN's own MTU: ovpn-event sets the device to it each time it connects
      mtu: ovpn && t.mtu !== '' ? t.mtu : undefined,
    },
  });
  return w;
}

/** Every section the tunnels and the sites that go direct need, as they need them. */
export function wanted(tunnels: readonly TunnelForm[], direct: readonly string[], d: ClientData): Wanted[] {
  const sites = directIn(direct, tunnels, d);
  const some = sites.length > 0;
  const split = shares(tunnels);
  const w = tunnels.flatMap((t) => tunnelWanted(t, split.get(t.name) ?? new Map(), some, d));
  if (some) {
    for (const [name, family] of [
      [DIRECT_SET4, 'ipv4'],
      [DIRECT_SET6, 'ipv6'],
    ] as const) {
      // no timeout: an address that ran out mid-connection would send its later packets into the tunnel
      w.push({ config: 'firewall', type: 'ipset', name, values: { name, family, match: ['dest_ip'], timeout: undefined } });
    }
    w.push({
      config: 'dhcp',
      type: 'ipset',
      name: DIRECT_DNS,
      values: { name: [DIRECT_SET4, DIRECT_SET6], domain: sites, table: 'fw4', table_family: 'inet' },
    });
  }
  if (tunnels.length > 0)
    w.push({ config: 'milkflint', type: ORDER_TYPE, name: ORDER_SECTION, values: { order: tunnels.map((t) => t.name) } });
  return w;
}

/** The internet port's queue when it's CAKE's (memlimit is CAKE's option), and its upload in kbit/s. */
function cakeQueue(d: Pick<ClientData, 'present'>): { q: Section; upload: number } | undefined {
  const q = internetQueue(d.present.sqm);
  if (q === undefined || str(q, 'qdisc') !== 'cake') return undefined;
  return { q, upload: Number(str(q, 'upload') ?? '0') };
}

/**
 * The internet port's upload queue memory these tunnels want: while an
 * OpenVPN tunnel is on and Smart Queue runs CAKE, the room OpenVPN's bursts
 * need (../sqm/model.ts vpnMemlimit), else CAKE's own again. Only a limit
 * left to the router changes: Low, or one entered by hand, stays; so does
 * one where CAKE's rtt can't be told. Setting it restarts Smart Queue's
 * internet queue, so only a change is written.
 */
export function queueMemory(tunnels: readonly TunnelForm[], d: Pick<ClientData, 'present'>): Change[] {
  const cake = cakeQueue(d);
  if (cake === undefined) return [];
  const { q, upload } = cake;
  const opts = str(q, 'eqdisc_opts');
  const mode = uploadMemoryOf(opts, upload);
  if (mode !== 'auto' && mode !== 'vpn') return [];
  const wants = tunnels.some((t) => t.kind === 'openvpn' && t.enabled) && bool(q, 'enabled');
  const rtt = cakeRttMs(opts);
  if (wants && rtt === null) return [];
  const room = wants && rtt !== null ? vpnMemlimit(upload, rtt) : undefined;
  if (optValue(opts, 'memlimit') === (room === undefined ? undefined : String(room))) return [];
  const next = withOpts(opts, ['memlimit'], room === undefined ? [] : ['memlimit', String(room)]);
  const section = q['.name'];
  if (next === '') return [{ op: 'unset', config: 'sqm', section, options: ['eqdisc_opts'] }];
  const values: Record<string, string> = { eqdisc_opts: next };
  // LuCI keeps the extra options only in its advanced modes: without them, its next save drops them
  for (const m of ['qdisc_advanced', 'qdisc_really_really_advanced']) if (str(q, m) !== '1') values[m] = '1';
  return [{ op: 'set', config: 'sqm', section, values }];
}

/** The internet queue's upload memory in MiB when these tunnels give it OpenVPN's room, else undefined. */
export function openvpnRoomMib(tunnels: readonly TunnelForm[], d: Pick<ClientData, 'present'>): number | undefined {
  const set = queueMemory(tunnels, d).find((c) => c.op === 'set');
  const limit = set === undefined ? undefined : optValue(String(set.values['eqdisc_opts']), 'memlimit');
  return limit === undefined ? undefined : Math.round(Number(limit) / (1 << 20));
}

/** What a save with these tunnels does to Smart Queue's upload memory, in a sentence; undefined: nothing. */
export function queueMemoryNote(tunnels: readonly TunnelForm[], d: Pick<ClientData, 'present'>): string | undefined {
  if (queueMemory(tunnels, d).length === 0) return undefined;
  const room = openvpnRoomMib(tunnels, d);
  return room === undefined
    ? 'Smart Queue’s upload is back to its usual memory.'
    : `Smart Queue’s upload gets ${String(room)} MiB of memory while an OpenVPN tunnel is on.`;
}

/** The changes for the tunnels' own sections, and the profiles' pointer. */
function tunnelChanges(tunnels: readonly TunnelForm[], direct: readonly string[], d: ClientData): Change[] {
  const changes = reconcile(wanted(tunnels, direct, d), owned(d, tunnels), d.present);
  // a tunnel that goes takes its active profile's pointer with it
  const pointer = d.present.milkflint.find((s) => s['.name'] === PROFILES_POINTER);
  const gone = presentTunnels(d.present.network)
    .filter((n) => !tunnels.some((t) => t.name === n))
    .map(pointerOption)
    .filter((o) => pointer?.[o] !== undefined);
  if (gone.length > 0) changes.push({ op: 'unset', config: 'milkflint', section: PROFILES_POINTER, options: gone });
  return changes;
}

/** The changes that make the router hold these tunnels, in this order, and these sites that go direct. */
export function toChanges(tunnels: readonly TunnelForm[], direct: readonly string[], d: ClientData): Change[] {
  return [...tunnelChanges(tunnels, direct, d), ...queueMemory(tunnels, d)];
}

/** The saved tunnels with one replaced (or added, at the end). */
export function withTunnel(tunnels: readonly TunnelForm[], t: TunnelForm): TunnelForm[] {
  return tunnels.some((x) => x.name === t.name) ? tunnels.map((x) => (x.name === t.name ? t : x)) : [...tunnels, t];
}

/**
 * The tunnel was set up by an earlier MilkFlint, when there was one: its
 * parts are kept the older way (a second rule for "all but these", one per
 * network for the sites that go direct, its DNS in milkflint.vpn_client, no
 * order). It works as it is; saving it here writes the new layout.
 */
export function legacyLayout(d: Pick<ClientData, 'present' | 'tunnels'>): boolean {
  if (d.tunnels.length === 0) return false;
  return (
    d.present.firewall.some((s) => LEGACY_FIREWALL.includes(s['.name'])) ||
    d.present.milkflint.some((s) => s['.name'] === LEGACY_META) ||
    !d.present.milkflint.some((s) => s['.name'] === ORDER_SECTION)
  );
}

/**
 * What saving now would change although the settings didn't: someone
 * edited its sections elsewhere. Smart Queue's room for OpenVPN isn't one
 * of its sections (the page offers it on its own: queueMemory).
 */
export function drift(d: ClientData): Change[] {
  return d.tunnels.length > 0 ? tunnelChanges(d.tunnels, d.direct, d) : [];
}

// ---- in words ----

export interface Line {
  ok: boolean;
  text: string;
}

const count = (n: number, one: string): string => `${String(n)} ${one}${n === 1 ? '' : 's'}`;

function whoText(t: TunnelForm, d: Pick<ClientData, 'guestZones'>): string {
  const devices = count(t.macs.length, 'device');
  const home = {
    all: 'every device on your home network',
    only: `${devices} on your home network`,
    except: `every home-network device but ${devices}`,
    none: '',
  }[t.who];
  const guests = t.guests.map((g) => `everything on ${d.guestZones.find((z) => z.id === g)?.label ?? g}`);
  const parts = [home, ...guests].filter((x) => x !== '');
  return parts.length === 0 ? 'nothing' : listText(parts);
}

/** Who uses it, in a few words for the list: "Every home device", "Only 2 devices and Guest Wi-Fi". */
export function whoSummary(t: TunnelForm, d: Pick<ClientData, 'guestZones'>): string {
  const devices = count(t.macs.length, 'device');
  const home = { all: 'Every home device', only: `Only ${devices}`, except: `Every home device but ${devices}`, none: '' }[t.who];
  const guests = t.guests.map((g) => d.guestZones.find((z) => z.id === g)?.label ?? g);
  const parts = [home, ...guests].filter((x) => x !== '');
  if (parts.length === 0) return 'No one';
  const text = listText(parts);
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/** Whether tunnels higher up take everything this one names, so it carries no one. */
function takenWhole(tunnels: readonly TunnelForm[], t: TunnelForm): boolean {
  const share = shares(tunnels).get(t.name);
  return SOURCE_ZONES.every((z) => isEmptySet(share?.get(z) ?? NONE));
}

/**
 * What tunnels higher in the list take of what this one names, for its
 * sheet: "Devices that both name go through Sweden, which is higher in the
 * list." a sentence each; one when they take everything.
 */
export function lostText(tunnels: readonly TunnelForm[], t: TunnelForm, d: Pick<ClientData, 'guestZones'>): string[] {
  const lost = lostTo(tunnels, t);
  if (lost.length === 0) return [];
  if (takenWhole(tunnels, t)) {
    const names = lost.map((l) => labelOf(l.tunnel));
    return [
      `${listText(names)}, higher in the list, ${names.length === 1 ? 'takes' : 'take'} everything this one names, so it carries no one until it’s moved above.`,
    ];
  }
  return lost.map((l) => {
    const where = l.zones.map((z) =>
      z === 'lan' ? 'devices that both name' : `everything on ${d.guestZones.find((g) => g.id === z)?.label ?? z}`,
    );
    const what = listText(where);
    const one = where.length === 1 && !l.zones.includes('lan');
    return `${what.charAt(0).toUpperCase()}${what.slice(1)} ${one ? 'goes' : 'go'} through ${labelOf(l.tunnel)}, which is higher in the list.`;
  });
}

/**
 * What tunnels higher in the list take of what this one names, for its row:
 * "Sweden, higher up, takes all of them", "…takes some of them"; undefined
 * when it keeps what it names (or is off).
 */
export function takenText(tunnels: readonly TunnelForm[], t: TunnelForm): string | undefined {
  if (!t.enabled) return undefined;
  const lost = lostTo(tunnels, t);
  if (lost.length === 0) return undefined;
  const names = lost.map((l) => labelOf(l.tunnel));
  const who = `${listText(names)}, higher up, ${names.length === 1 ? 'takes' : 'take'}`;
  return takenWhole(tunnels, t) ? `${who} all of them` : `${who} some of them`;
}

/** "bbc.co.uk, itv.com", or the first three and how many more. */
export function directText(sites: readonly string[]): string {
  return sites.length <= 3 ? sites.join(', ') : `${sites.slice(0, 3).join(', ')} and ${String(sites.length - 3)} more`;
}

/** Where it connects: "nl1.example.com:51820", "nl1.example.com 1194 (UDP)". */
export function serverText(t: TunnelForm): string {
  if (t.kind === 'openvpn') return t.ovpnServer === '' ? 'the VPN server' : t.ovpnServer;
  return t.endpointHost.trim() === '' ? 'the VPN server' : joinEndpoint(t.endpointHost.trim(), t.endpointPort);
}

function dnsLine(t: TunnelForm, d: ClientData, first: boolean): Line {
  if (t.useVpnDns) {
    const servers = activeDnsOf(t);
    // OpenVPN with none entered: its server's, which the router only has once it connects, and not every server sends any
    const pushed = servers.length === 0 && t.kind === 'openvpn';
    const what = pushed ? 'the DNS its server gives' : servers.length > 0 ? `the VPN’s DNS (${servers.join(', ')})` : '';
    if (what === '')
      return { ok: false, text: 'Their DNS lookups: “Use VPN’s DNS” is on, but no usable VPN DNS server is entered yet.' };
    const down = pushed
      ? ', or to this router’s DNS if it gives none'
      : t.killSwitch
        ? ', and nowhere else'
        : ' (this router’s DNS while the tunnel is down)';
    if (d.adguard !== undefined)
      return { ok: true, text: `Their DNS lookups go through AdGuard Home, then through the tunnel to ${what}${down}.` };
    return {
      ok: true,
      text: `Their DNS lookups go through the tunnel to ${what}${down}. Names on your network still work, and other devices keep this router’s DNS.`,
    };
  }
  if (d.adguard === 'tunnel' && first) {
    return {
      ok: true,
      text: `Their DNS lookups go through AdGuard Home, then through the tunnel to the DNS page’s servers${t.killSwitch ? ', and nowhere else' : ' (this router’s DNS while the tunnel is down)'}.`,
    };
  }
  if (d.adguard !== undefined) {
    return {
      ok: false,
      text: 'Their DNS lookups don’t go through the VPN: AdGuard Home answers them with the DNS page’s servers. Turn on “Use VPN’s DNS” to keep them in the tunnel.',
    };
  }
  return {
    ok: false,
    text: 'Their DNS lookups don’t go through the VPN: the router answers them with the DNS page’s servers, which see your home address (your provider doesn’t, with encrypted DNS).',
  };
}

/** The watcher's word on the tunnel: when the server stopped answering and what the devices get; undefined when there's nothing to say. */
export function tunnelLine(t: Tunnel | null, killSwitch: boolean, clock: (epoch: number) => string): string | undefined {
  if (t === null) return undefined;
  if (!t.up) {
    const stopped = `The server stopped answering at ${clock(t.since)}.`;
    return killSwitch
      ? `${stopped} With the kill switch on, its devices have no internet until it’s back.`
      : `${stopped} Its devices are going out directly, with this router’s DNS, until it’s back.`;
  }
  return t.dns_ok === false ? 'The VPN’s DNS isn’t answering.' : undefined;
}

/** The device-DNS servers inside the home network: the VPN's devices ask them directly, not through the tunnel. */
export function sameLanDns(d: ClientData): string[] {
  const lan = d.lan;
  if (lan === undefined) return [];
  const router = intToIp(lan.ip);
  return (d.deviceDns ?? []).filter((ip) => inSubnet(ip, router, lan.prefix));
}

/**
 * The tunnel AdGuard Home's own path serves: the first that's on, with "Use
 * VPN's DNS" off and devices of its own (one taken whole by tunnels higher up
 * marks no one), as the router picks it.
 */
function aghTunnel(tunnels: readonly TunnelForm[]): string | undefined {
  return tunnels.find((t) => t.enabled && !t.useVpnDns && !takenWhole(tunnels, t))?.name;
}

/** What one tunnel sets up, one line per part, for its sheet. */
export function describeTunnel(t: TunnelForm, tunnels: readonly TunnelForm[], direct: readonly string[], d: ClientData): Line[] {
  if (!t.enabled) return [{ ok: false, text: 'Off: its devices go out directly, or through the next tunnel that names them.' }];
  const some = directIn(direct, tunnels, d).length > 0;
  const lines: Line[] = [{ ok: true, text: `Connects to ${serverText(t)} and sends ${whoText(t, d)} through it.` }];
  for (const text of lostText(tunnels, t, d)) lines.push({ ok: false, text });
  lines.push(
    t.killSwitch
      ? {
          ok: true,
          text: some
            ? 'Kill switch: if the tunnel drops, its devices get no internet but the sites that go direct, rather than going out unprotected.'
            : 'Kill switch: if the tunnel drops, its devices get no internet rather than going out unprotected.',
        }
      : { ok: false, text: 'No kill switch: if the tunnel drops, its devices go out directly until it’s back.' },
    t.kind === 'openvpn'
      ? { ok: true, text: 'Their IPv6 goes through the tunnel when its server gives it, and is blocked when it doesn’t.' }
      : hasIpv6(t)
        ? { ok: true, text: 'Their IPv6 goes through the tunnel too.' }
        : {
            ok: true,
            text: 'The VPN has no IPv6, so their IPv6 is blocked rather than going out directly: their apps use IPv4.',
          },
    dnsLine(t, d, aghTunnel(tunnels) === t.name),
  );
  const cake = cakeQueue(d);
  if (
    t.kind === 'openvpn' &&
    cake !== undefined &&
    bool(cake.q, 'enabled') &&
    uploadMemoryOf(str(cake.q, 'eqdisc_opts'), cake.upload) === 'low'
  )
    lines.push({
      ok: false,
      text: 'Smart Queue’s upload memory is set to Low: OpenVPN’s bursts can fill it and slow the tunnel’s uploads to a crawl. Its automatic setting gives OpenVPN room.',
    });
  if (d.sqm) {
    lines.push(
      t.shaper
        ? {
            ok: true,
            text: `A Smart Queue inside the tunnel (${t.downMbit} down, ${t.upMbit} up, Mbit/s) keeps latency low when one of them downloads.`,
          }
        : {
            ok: false,
            text: 'No Smart Queue inside the tunnel: the internet port’s queue sees it as one connection, so one big download slows everything in it.',
          },
    );
  }
  return lines;
}

/** What the tunnels set up together, for the page's "What this sets up". */
export function describe(tunnels: readonly TunnelForm[], direct: readonly string[], d: ClientData): Line[] {
  const on = tunnels.filter((t) => t.enabled);
  if (on.length === 0)
    return [
      {
        ok: false,
        text:
          tunnels.length === 0
            ? 'No tunnel: every device goes out directly.'
            : 'Every tunnel is off: every device goes out directly.',
      },
    ];
  const lines: Line[] = on.map((t) => {
    const taken = takenText(tunnels, t);
    if (taken === undefined) return { ok: true, text: `${labelOf(t)} carries ${whoText(t, d)}.` };
    if (!takenWhole(tunnels, t)) return { ok: true, text: `${labelOf(t)} carries ${whoText(t, d)}. ${taken}.` };
    const names = lostTo(tunnels, t).map((l) => labelOf(l.tunnel));
    return {
      ok: false,
      text: `${labelOf(t)} carries no one: ${listText(names)}, higher up, ${names.length === 1 ? 'takes' : 'take'} everything it names.`,
    };
  });
  if (on.length > 1) lines.push({ ok: true, text: 'A device two tunnels name goes through the one higher in the list.' });
  lines.push({
    ok: true,
    text: 'Other devices, and the router’s own traffic (updates, the time, remote access), go out directly as before.',
  });
  const unprotected = on.filter((t) => !t.killSwitch);
  if (unprotected.length > 0)
    lines.push({
      ok: false,
      text: `Without a kill switch: ${unprotected.map(labelOf).join(', ')}. If ${unprotected.length === 1 ? 'it drops, its' : 'one drops, its'} devices go out directly until it’s back.`,
    });
  const sites = directIn(direct, tunnels, d);
  if (sites.length > 0)
    lines.push({
      ok: true,
      text: `Sites that go direct (${directText(sites)}), and everything under them, skip every tunnel: those devices reach them over your normal line, with this router’s DNS.`,
    });
  const sameLan = sameLanDns(d);
  if (sameLan.length > 0)
    lines.push({
      ok: false,
      text: `Devices told to use ${sameLan.join(', ')} look names up there directly, not through a VPN, and a kill switch can’t stop that on your own network.`,
    });
  return lines;
}

/** What a save did to one tunnel, compared with before, in the past tense. */
export function tunnelSummary(before: TunnelForm | undefined, after: TunnelForm | undefined, d: ClientData): string[] {
  if (after === undefined) return before === undefined ? [] : [`Removed ${labelOf(before)}: its devices go out directly.`];
  const name = labelOf(after);
  const out: string[] = [];
  if (before === undefined) {
    out.push(
      after.enabled ? `Added ${name}: ${serverText(after)} now carries ${whoText(after, d)}.` : `Added ${name}, off for now.`,
    );
    return out;
  }
  if (after.enabled && !before.enabled) out.push(`Turned ${name} on: ${serverText(after)} carries ${whoText(after, d)}.`);
  else if (!after.enabled && before.enabled)
    out.push(`Turned ${name} off: its devices go out directly, or through the next tunnel that names them.`);
  else if (after.enabled) {
    if (whoText(before, d) !== whoText(after, d) || JSON.stringify(before.macs) !== JSON.stringify(after.macs))
      out.push(`${name} now carries ${whoText(after, d)}.`);
    if (
      serverText(before) !== serverText(after) ||
      before.publicKey !== after.publicKey ||
      before.privateKey !== after.privateKey ||
      before.ovpnConfig !== after.ovpnConfig ||
      before.username !== after.username ||
      before.password !== after.password
    )
      out.push(`${name} connects to ${serverText(after)} with the new settings.`);
  }
  if (before.killSwitch !== after.killSwitch)
    out.push(after.killSwitch ? `Turned ${name}’s kill switch on.` : `Turned ${name}’s kill switch off.`);
  if (before.useVpnDns !== after.useVpnDns || JSON.stringify(dnsOf(before)) !== JSON.stringify(dnsOf(after)))
    out.push(after.useVpnDns ? `${name}’s devices use the VPN’s DNS.` : `${name}’s devices use this router’s DNS.`);
  if (before.shaper !== after.shaper || before.downMbit !== after.downMbit || before.upMbit !== after.upMbit)
    out.push(
      after.shaper
        ? `Set the Smart Queue in ${name} to ${after.downMbit} down, ${after.upMbit} up (Mbit/s).`
        : `Took the Smart Queue out of ${name}.`,
    );
  if (before.label !== after.label && before.label.trim() !== '') out.push(`Renamed ${labelOf(before)} to ${name}.`);
  return out;
}

/** What a save did to the whole list, in the past tense. */
export function summary(
  before: readonly TunnelForm[],
  after: readonly TunnelForm[],
  directBefore: readonly string[],
  directAfter: readonly string[],
  d: ClientData,
): string[] {
  const out: string[] = [];
  for (const t of after)
    out.push(
      ...tunnelSummary(
        before.find((b) => b.name === t.name),
        t,
        d,
      ),
    );
  for (const t of before) if (!after.some((a) => a.name === t.name)) out.push(...tunnelSummary(t, undefined, d));
  const order = (l: readonly TunnelForm[]): string =>
    l
      .filter((t) => before.some((b) => b.name === t.name) && after.some((a) => a.name === t.name))
      .map((t) => t.name)
      .join();
  if (order(before) !== order(after)) out.push(`New order: ${after.map(labelOf).join(', then ')}.`);
  const sites = directIn(directAfter, after, d);
  if (d.nftset === true && JSON.stringify(directIn(directBefore, before, d)) !== JSON.stringify(sites))
    out.push(sites.length === 0 ? 'No sites go direct any more.' : `Sites that go direct: ${directText(sites)}.`);
  const memory = queueMemoryNote(after, d);
  if (memory !== undefined) out.push(memory);
  if (out.length === 0) out.push('Saved.');
  return out;
}

const SERVER_ERRORS = ['host', 'port', 'public', 'private', 'psk', 'addresses', 'mtu', 'config'];

/** True when something in the server's fields needs fixing. */
export const serverNeedsFixing = (errors: Errors): boolean => SERVER_ERRORS.some((k) => errors[k] !== undefined);

/** A WireGuard tunnel that was never filled in. */
export function isBlank(t: TunnelForm): boolean {
  return t.kind === 'openvpn'
    ? t.ovpnConfig === ''
    : t.privateKey === '' && t.publicKey === '' && t.endpointHost === '' && addressesOf(t).length === 0;
}

/** The home-network devices of a share, for the list: what each tunnel actually carries. */
export function shareMacs(s: DeviceSet | undefined): string[] {
  return s === undefined || s.all ? [] : s.macs;
}
