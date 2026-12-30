import { collator } from '@/i18n/intl';
import { awgOptions, awgSchema, validAwg } from '@/lib/api/amneziawg';
import { tx } from '@/i18n';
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
import { type HostHint, hintName, inSubnet, intToIp, ipToInt, isIpv6, type Lease, overlaps } from '@/lib/api/network';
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
  awg: awgSchema.optional(),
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
  const order = collator();
  return [...byMac.values()].sort((a, b) => order.compare(a.name ?? a.ip ?? a.mac, b.name ?? b.ip ?? b.mac));
}

/** A device in the picker: its name, with its address when another has the same name. */
export function pickerLabel(d: Device, all: readonly Device[]): string {
  if (d.name === undefined) return d.ip ?? d.mac;
  return all.some((x) => x !== d && x.name === d.name)
    ? tx('vpn-client', 'picker.withAddress', { name: d.name, address: d.ip ?? d.mac })
    : d.name;
}

export interface ClientData {
  /** WireGuard is in the image (and the VPN pages' plugin) */
  installed: boolean;
  amneziawg?: boolean | undefined;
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
  return t.kind === 'openvpn' ? tx('vpn-client', 'model.openVPNTunnel') : tx('vpn-client', 'model.wireGuardTunnel');
}

export const kindName = (t: TunnelForm): string =>
  t.kind === 'openvpn' ? 'OpenVPN' : t.awg === undefined ? 'WireGuard' : 'AmneziaWG';

/** An address rather than a search domain, as a .conf's DNS line has both (one with leading zeros too, to be shown with its error). */
export function isDnsAddress(s: string): boolean {
  return ipToInt(s) !== undefined || isIpv6(s);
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
    awg: c.awg,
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
  if ('error' in conf) return { error: tx('vpn-client', 'import.invalid', { error: conf.error }) };
  const next = fromConf(t, conf);
  const notes: string[] = [];
  const skippedDns = conf.dns.filter((x) => !next.dns.includes(x));
  if (skippedDns.length > 0)
    notes.push(tx('vpn-client', 'model.searchDomains', { count: skippedDns.length, list: skippedDns.join(', ') }));
  if (next.dns.length === 0 && next.useVpnDns) notes.push(tx('vpn-client', 'model.itDidntListADNSServerEnter'));
  else if (next.dns.length > 0 && !next.useVpnDns)
    notes.push(tx('vpn-client', 'model.itsDNSServerWasSavedReadyIf', { value: next.dns.join(', ') }));
  const all =
    conf.peer.allowedIps.length === 0 || (conf.peer.allowedIps.includes('0.0.0.0/0') && conf.peer.allowedIps.includes('::/0'));
  if (!all)
    notes.push(tx('vpn-client', 'model.itsAllowedIPsAreReplacedThisPageSends', { value: conf.peer.allowedIps.join(', ') }));
  return { form: next, notes };
}

/** What an OpenVPN file read in means for the form, and what to tell about it. */
export function fromImported(t: TunnelForm, i: Imported): { form: TunnelForm; notes: string[]; warn: string[] } {
  const remote = i.remotes[0];
  const more = i.remotes.length > 1 ? tx('vpn-client', 'model.andMore', { value: String(i.remotes.length - 1) }) : '';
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
  if (i.dropped.length > 0) notes.push(tx('vpn-client', 'model.leftOutAsTheydRunProgramsOr', { value: i.dropped.join(', ') }));
  const warn = i.compress ? [tx('vpn-client', 'model.itAsksForCompressionWhichIsKept')] : [];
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
  awg: 'awg',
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
  if (t.awg !== undefined) {
    if (d.amneziawg !== true) e['awg'] = tx('vpn', 'awg.missing');
    else if (!validAwg(t.awg)) e['awg'] = tx('vpn', 'awg.invalid');
  }
  if (!isKey(t.privateKey)) e['private'] = tx('vpn-client', 'validate.private');
  if (!isKey(t.publicKey)) e['public'] = tx('vpn-client', 'validate.public');
  if (t.presharedKey !== '' && !isKey(t.presharedKey)) e['psk'] = tx('vpn-client', 'validate.psk');
  const host = t.endpointHost.trim();
  if (host === '') e['host'] = tx('vpn-client', 'validate.host.empty');
  // four numbers are an address, never a name: 203.0.113.010 would be read as octal or not at all
  else if (looksLikeIpv4(host)) {
    const bad = ipv4Error(host, tx('vpn-client', 'validate.host.invalid'));
    if (bad !== undefined) e['host'] = bad;
  } else if (!host.includes(':') && !HOSTNAME.test(host)) e['host'] = tx('vpn-client', 'validate.host.invalid');
  if (!portOk(t.endpointPort, 1)) e['port'] = tx('vpn-client', 'validate.port');
  const v4 = addressesOf(t)
    .map(v4Of)
    .filter((a) => a !== undefined);
  const zeros = addressesOf(t)
    .map(leadingZerosError)
    .find((z) => z !== undefined);
  if (zeros !== undefined) e['addresses'] = zeros;
  else if (v4.length === 0) e['addresses'] = tx('vpn-client', 'validate.addresses.empty');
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
    if (clash !== undefined) e['addresses'] = tx('vpn-client', 'model.isInsideOneOfThisRoutersOwn', { value: intToIp(clash.ip) });
  }
  const mtu = mtuError(t.mtu, tx('vpn-client', 'model.orEmptyFor1420'));
  if (mtu !== undefined) e['mtu'] = mtu;
  if (t.keepalive !== '' && !portOk(t.keepalive, 0)) e['keepalive'] = tx('vpn-client', 'validate.keepalive');
}

/** A tunnel's MTU as entered: from 1280 (IPv6's least) to 1500, or empty. */
function mtuError(mtu: string, empty: string): string | undefined {
  if (mtu === '' || (/^\d+$/.test(mtu) && Number(mtu) >= 1280 && Number(mtu) <= 1500)) return undefined;
  return tx('vpn-client', 'model.from1280To1500', { empty });
}

function openvpnChecks(t: TunnelForm, e: Errors): void {
  if (t.ovpnConfig === '') e['config'] = tx('vpn-client', 'model.chooseTheProvidersOpenVPNFileOvpn');
  const mtu = mtuError(t.mtu, tx('vpn-client', 'model.orEmptyForWhatFitsOnThe'));
  if (mtu !== undefined) e['mtu'] = mtu;
  if (t.ovpnAuth) {
    if (t.username.trim() === '') e['username'] = tx('vpn-client', 'model.theUsernameTheProviderGaveYou');
    if (t.password === '') e['password'] = tx('vpn-client', 'model.thePasswordThatGoesWithIt');
  }
  if (/[\n\r]/.test(t.username) || /[\n\r]/.test(t.password)) e['password'] = tx('vpn-client', 'model.noLineBreaksInAUsernameOr');
  if (t.ovpnKeyPassword && t.keyPassword === '') e['keyPassword'] = tx('vpn-client', 'model.itsKeyIsLockedWithAPassword');
}

function checks(t: TunnelForm, d: ClientData, others: readonly TunnelForm[]): Errors {
  const e: Errors = {};
  if (t.kind === 'wireguard') wireguardChecks(t, d, e);
  else openvpnChecks(t, e);
  const label = t.label.trim();
  if (label.length > MAX_LABEL) e['label'] = tx('vpn-client', 'model.atMostCharacters', { MAX_LABEL: String(MAX_LABEL) });
  else if (label !== '' && others.some((o) => o.name !== t.name && labelOf(o).toLowerCase() === label.toLowerCase()))
    e['label'] = tx('vpn-client', 'model.anotherTunnelHasThisName');
  const dns = dnsOf(t);
  const dnsError = addressListError(
    dns,
    (a) => isIpv4(a) || isIpv6(a),
    tx('vpn-client', 'model.oneOrMoreIPAddressesSeparatedBy'),
  );
  if (dnsError !== undefined) {
    e['dns'] = dnsError;
  } else if (t.useVpnDns && t.kind === 'wireguard') {
    if (dns.length === 0) e['dns'] = tx('vpn-client', 'model.enterTheVPNsDNSServerInterfaceDNS');
    else if (!hasIpv6(t) && !dns.some((a) => ipToInt(a) !== undefined))
      e['dns'] = tx('vpn-client', 'model.addAnIPv4DNSServerThisTunnel');
  }
  if ((t.who === 'only' || t.who === 'except') && t.macs.length === 0) e['macs'] = tx('vpn-client', 'validate.macs.empty');
  if (t.macs.some((m) => !isMac(m))) e['macs'] = tx('vpn-client', 'validate.macs.invalid');
  if (t.who === 'none' && t.guests.length === 0) e['who'] = tx('vpn-client', 'model.pickWhoUsesItHomeNetworkDevices');
  if (t.shaper) {
    const rate = (v: string): boolean => /^\d+(\.\d+)?$/.test(v) && Number(v) > 0;
    if (!rate(t.downMbit) || !rate(t.upMbit)) e['shaper'] = tx('vpn-client', 'validate.shaper');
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
      ctx.addIssue({
        code: 'custom',
        path: ['direct'],
        message: tx('vpn-client', 'model.notASitesNameAsThisList', { value: bad.join(', ') }),
      });
    else if (f.direct.length > MAX_DIRECT)
      ctx.addIssue({
        code: 'custom',
        path: ['direct'],
        message: tx('vpn-client', 'model.atMostSites', { MAX_DIRECT: String(MAX_DIRECT) }),
      });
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
          proto: t.awg === undefined ? 'wireguard' : 'amneziawg',
          ...awgOptions(t.awg),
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
    ? tx('vpn-client', 'model.smartQueuesUploadIsBackToIts')
    : tx('vpn-client', 'model.smartQueuesUploadGetsMiBOfMemory', { room: String(room) });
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

function whoText(t: TunnelForm, d: Pick<ClientData, 'guestZones'>): string {
  const count = t.macs.length;
  const home = {
    all: tx('vpn-client', 'whoText.all'),
    only: tx('vpn-client', 'whoText.only', { count }),
    except: tx('vpn-client', 'whoText.except', { count }),
    none: '',
  }[t.who];
  const guests = t.guests.map((g) =>
    tx('vpn-client', 'model.everythingOn', { value: d.guestZones.find((z) => z.id === g)?.label ?? g }),
  );
  const parts = [home, ...guests].filter((x) => x !== '');
  return parts.length === 0 ? tx('vpn-client', 'whoText.nothing') : listText(parts);
}

/** Who uses it, in a few words for the list: "Every home device", "Only 2 devices and Guest Wi-Fi". */
export function whoSummary(t: TunnelForm, d: Pick<ClientData, 'guestZones'>): string {
  const count = t.macs.length;
  const home = {
    all: tx('vpn-client', 'who.all.label'),
    only: tx('vpn-client', 'whoSummary.only', { count }),
    except: tx('vpn-client', 'whoSummary.except', { count }),
    none: '',
  }[t.who];
  const guests = t.guests.map((g) => d.guestZones.find((z) => z.id === g)?.label ?? g);
  const parts = [home, ...guests].filter((x) => x !== '');
  if (parts.length === 0) return tx('vpn-client', 'whoSummary.none');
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
    return [tx('vpn-client', 'model.taken', { tunnels: listText(names), count: names.length })];
  }
  return lost.map((l) => {
    const where = l.zones.map((z) =>
      z === 'lan'
        ? tx('vpn-client', 'model.devicesThatBothName')
        : tx('vpn-client', 'model.everythingOn', { value: d.guestZones.find((g) => g.id === z)?.label ?? z }),
    );
    const what = listText(where);
    const one = where.length === 1 && !l.zones.includes('lan');
    return tx('vpn-client', 'model.throughWhichIsHigherInTheList', {
      devices: what.charAt(0).toUpperCase() + what.slice(1),
      subject: one ? 'one' : 'many',
      tunnel: labelOf(l.tunnel),
    });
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
  const who = tx('vpn-client', 'model.takenBy', { tunnels: listText(names), count: names.length });
  return takenWhole(tunnels, t) ? tx('vpn-client', 'model.allOfThem', { who }) : tx('vpn-client', 'model.someOfThem', { who });
}

/** "bbc.co.uk, itv.com", or the first three and how many more. */
export function directText(sites: readonly string[]): string {
  return sites.length <= 3
    ? sites.join(', ')
    : tx('vpn-client', 'model.andMore2', { value: sites.slice(0, 3).join(', '), value2: String(sites.length - 3) });
}

/** Where it connects: "nl1.example.com:51820", "nl1.example.com 1194 (UDP)". */
export function serverText(t: TunnelForm): string {
  if (t.kind === 'openvpn') return t.ovpnServer === '' ? tx('vpn-client', 'serverText.none') : t.ovpnServer;
  return t.endpointHost.trim() === '' ? tx('vpn-client', 'serverText.none') : joinEndpoint(t.endpointHost.trim(), t.endpointPort);
}

function dnsLine(t: TunnelForm, d: ClientData, first: boolean): Line {
  if (t.useVpnDns) {
    const servers = activeDnsOf(t);
    // OpenVPN with none entered: its server's, which the router only has once it connects, and not every server sends any
    const pushed = servers.length === 0 && t.kind === 'openvpn';
    const what = pushed
      ? tx('vpn-client', 'model.theDNSItsServerGives')
      : servers.length > 0
        ? tx('vpn-client', 'model.theVPNsDNS', { value: servers.join(', ') })
        : '';
    if (what === '') return { ok: false, text: tx('vpn-client', 'model.theirDNSLookupsUseVPNsDNSIs') };
    const down = pushed
      ? tx('vpn-client', 'model.orToThisRoutersDNSIfIt')
      : t.killSwitch
        ? tx('vpn-client', 'model.andNowhereElse')
        : tx('vpn-client', 'model.thisRoutersDNSWhileTheTunnelIs');
    if (d.adguard !== undefined)
      return { ok: true, text: tx('vpn-client', 'model.theirDNSLookupsGoThroughAdGuardHome', { what, down }) };
    return {
      ok: true,
      text: tx('vpn-client', 'model.theirDNSLookupsGoThroughTheTunnel', { what, down }),
    };
  }
  if (d.adguard === 'tunnel' && first) {
    return {
      ok: true,
      text: tx('vpn-client', 'model.theirDNSLookupsGoThroughAdGuardHome2', {
        value: t.killSwitch ? tx('vpn-client', 'model.andNowhereElse') : tx('vpn-client', 'model.thisRoutersDNSWhileTheTunnelIs'),
      }),
    };
  }
  if (d.adguard !== undefined) {
    return {
      ok: false,
      text: tx('vpn-client', 'model.theirDNSLookupsDontGoThroughThe'),
    };
  }
  return {
    ok: false,
    text: tx('vpn-client', 'describe.dns.router'),
  };
}

/** The watcher's word on the tunnel: when the server stopped answering and what the devices get; undefined when there's nothing to say. */
export function tunnelLine(t: Tunnel | null, killSwitch: boolean, clock: (epoch: number) => string): string | undefined {
  if (t === null) return undefined;
  if (!t.up) {
    const stopped = tx('vpn-client', 'model.theServerStoppedAnsweringAt', { value: clock(t.since) });
    return killSwitch
      ? tx('vpn-client', 'model.withTheKillSwitchOnItsDevices', { stopped })
      : tx('vpn-client', 'model.itsDevicesAreGoingOutDirectlyWith', { stopped });
  }
  return t.dns_ok === false ? tx('vpn-client', 'model.theVPNsDNSIsntAnswering') : undefined;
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
  if (!t.enabled) return [{ ok: false, text: tx('vpn-client', 'model.offItsDevicesGoOutDirectlyOr') }];
  const some = directIn(direct, tunnels, d).length > 0;
  const lines: Line[] = [
    { ok: true, text: tx('vpn-client', 'model.connectsToAndSendsThroughIt', { value: serverText(t), value2: whoText(t, d) }) },
  ];
  for (const text of lostText(tunnels, t, d)) lines.push({ ok: false, text });
  lines.push(
    t.killSwitch
      ? {
          ok: true,
          text: some
            ? tx('vpn-client', 'model.killSwitchIfTheTunnelDropsIts')
            : tx('vpn-client', 'model.killSwitchIfTheTunnelDropsIts2'),
        }
      : { ok: false, text: tx('vpn-client', 'model.noKillSwitchIfTheTunnelDrops') },
    t.kind === 'openvpn'
      ? { ok: true, text: tx('vpn-client', 'model.theirIPv6GoesThroughTheTunnelWhen') }
      : hasIpv6(t)
        ? { ok: true, text: tx('vpn-client', 'describe.ipv6') }
        : {
            ok: true,
            text: tx('vpn-client', 'describe.noIpv6'),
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
      text: tx('vpn-client', 'model.smartQueuesUploadMemoryIsSetTo'),
    });
  if (d.sqm) {
    lines.push(
      t.shaper
        ? {
            ok: true,
            text: tx('vpn-client', 'model.aSmartQueueInsideTheTunnelDown', { downMbit: t.downMbit, upMbit: t.upMbit }),
          }
        : {
            ok: false,
            text: tx('vpn-client', 'describe.noShaper'),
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
            ? tx('vpn-client', 'model.noTunnelEveryDeviceGoesOutDirectly')
            : tx('vpn-client', 'model.everyTunnelIsOffEveryDeviceGoes'),
      },
    ];
  const lines: Line[] = on.map((t) => {
    const taken = takenText(tunnels, t);
    if (taken === undefined)
      return { ok: true, text: tx('vpn-client', 'model.carries', { value: labelOf(t), value2: whoText(t, d) }) };
    if (!takenWhole(tunnels, t))
      return { ok: true, text: tx('vpn-client', 'model.carries2', { value: labelOf(t), value2: whoText(t, d), taken }) };
    const names = lostTo(tunnels, t).map((l) => labelOf(l.tunnel));
    return {
      ok: false,
      text: tx('vpn-client', 'model.unused', { tunnel: labelOf(t), tunnels: listText(names), count: names.length }),
    };
  });
  if (on.length > 1) lines.push({ ok: true, text: tx('vpn-client', 'model.aDeviceTwoTunnelsNameGoesThrough') });
  lines.push({
    ok: true,
    text: tx('vpn-client', 'describe.others'),
  });
  const unprotected = on.filter((t) => !t.killSwitch);
  if (unprotected.length > 0)
    lines.push({
      ok: false,
      text: tx('vpn-client', 'model.withoutAKillSwitchIfDevicesGo', {
        value: unprotected.map(labelOf).join(', '),
        value2: unprotected.length === 1 ? tx('vpn-client', 'model.itDropsIts') : tx('vpn-client', 'model.oneDropsIts'),
      }),
    });
  const sites = directIn(direct, tunnels, d);
  if (sites.length > 0)
    lines.push({
      ok: true,
      text: tx('vpn-client', 'model.sitesThatGoDirectAndEverythingUnder', { value: directText(sites) }),
    });
  const sameLan = sameLanDns(d);
  if (sameLan.length > 0)
    lines.push({
      ok: false,
      text: tx('vpn-client', 'model.devicesToldToUseLookNamesUp', { value: sameLan.join(', ') }),
    });
  return lines;
}

/** What a save did to one tunnel, compared with before, in the past tense. */
export function tunnelSummary(before: TunnelForm | undefined, after: TunnelForm | undefined, d: ClientData): string[] {
  if (after === undefined)
    return before === undefined ? [] : [tx('vpn-client', 'model.removedItsDevicesGoOutDirectly', { value: labelOf(before) })];
  const name = labelOf(after);
  const out: string[] = [];
  if (before === undefined) {
    out.push(
      after.enabled
        ? tx('vpn-client', 'model.addedNowCarries', { name, value: serverText(after), value2: whoText(after, d) })
        : tx('vpn-client', 'model.addedOffForNow', { name }),
    );
    return out;
  }
  if (after.enabled && !before.enabled)
    out.push(tx('vpn-client', 'model.turnedOnCarries', { name, value: serverText(after), value2: whoText(after, d) }));
  else if (!after.enabled && before.enabled) out.push(tx('vpn-client', 'model.turnedOffItsDevicesGoOutDirectly', { name }));
  else if (after.enabled) {
    if (whoText(before, d) !== whoText(after, d) || JSON.stringify(before.macs) !== JSON.stringify(after.macs))
      out.push(tx('vpn-client', 'model.nowCarries', { name, value: whoText(after, d) }));
    if (
      serverText(before) !== serverText(after) ||
      before.publicKey !== after.publicKey ||
      before.privateKey !== after.privateKey ||
      JSON.stringify(before.awg) !== JSON.stringify(after.awg) ||
      before.ovpnConfig !== after.ovpnConfig ||
      before.username !== after.username ||
      before.password !== after.password
    )
      out.push(tx('vpn-client', 'model.connectsToWithTheNewSettings', { name, value: serverText(after) }));
  }
  if (before.killSwitch !== after.killSwitch)
    out.push(
      after.killSwitch
        ? tx('vpn-client', 'model.turnedSKillSwitchOn', { name })
        : tx('vpn-client', 'model.turnedSKillSwitchOff', { name }),
    );
  if (before.useVpnDns !== after.useVpnDns || JSON.stringify(dnsOf(before)) !== JSON.stringify(dnsOf(after)))
    out.push(
      after.useVpnDns
        ? tx('vpn-client', 'model.sDevicesUseTheVPNsDNS', { name })
        : tx('vpn-client', 'model.sDevicesUseThisRoutersDNS', { name }),
    );
  if (before.shaper !== after.shaper || before.downMbit !== after.downMbit || before.upMbit !== after.upMbit)
    out.push(
      after.shaper
        ? tx('vpn-client', 'model.setTheSmartQueueInToDown', { name, downMbit: after.downMbit, upMbit: after.upMbit })
        : tx('vpn-client', 'model.tookTheSmartQueueOutOf', { name }),
    );
  if (before.label !== after.label && before.label.trim() !== '')
    out.push(tx('vpn-client', 'model.renamedTo', { value: labelOf(before), name }));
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
  if (order(before) !== order(after))
    out.push(
      tx('vpn-client', 'model.newOrder', {
        value: after
          .map(labelOf)
          .reduce((first, next) => (first === '' ? next : tx('vpn-client', 'model.newSequence', { first, next })), ''),
      }),
    );
  const sites = directIn(directAfter, after, d);
  if (d.nftset === true && JSON.stringify(directIn(directBefore, before, d)) !== JSON.stringify(sites))
    out.push(
      sites.length === 0
        ? tx('vpn-client', 'model.noSitesGoDirectAnyMore')
        : tx('vpn-client', 'model.sitesThatGoDirect', { value: directText(sites) }),
    );
  const memory = queueMemoryNote(after, d);
  if (memory !== undefined) out.push(memory);
  if (out.length === 0) out.push(tx('vpn-client', 'summary.saved'));
  return out;
}

const SERVER_ERRORS = ['host', 'port', 'public', 'private', 'psk', 'addresses', 'mtu', 'config', 'awg'];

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
