// The sections the VPN client page makes and keeps up. Each tunnel is a
// network interface named for it (wg_out, wg_out2… for WireGuard; ovpn_out,
// ovpn_out2… for OpenVPN) and every section it needs is named after it, so
// LuCI shows each in its usual place: the interface (and a WireGuard
// tunnel's one peer, the provider's server; an OpenVPN tunnel's routes into
// its table), the routing rules that send marked devices through it
// (Network → Interfaces, Network → Routing); the zone, its forwardings, the
// rules that mark devices and the kill switch's blocks (Network → Firewall);
// an OpenVPN tunnel's openvpn section (/etc/config/openvpn); and a Smart
// Queue inside the tunnel (Network → SQM QoS). Shared with the Firewall,
// Smart Queue and tuning pages, which label them or leave them out.
//
// A tunnel has a slot, 1 to 15, kept in its routing rules' mark: its mark is
// the top four bits (clear of what mwan3, pbr and SQM use), its routing
// table 2100 + slot − 1, its rules' priorities 1000 + 10 × (slot − 1), its
// DNS forwarder's port 5455 + slot − 1. wg_out, from before there were
// several, is slot 1.
import { EXTRA_IDS, type ExtraId } from '../networks';

export type TunnelKind = 'wireguard' | 'openvpn';

/** wg_out, wg_out2 … wg_out16, ovpn_out, ovpn_out2 … */
const TUNNEL_NAME = /^(wg_out|ovpn_out)([2-9]|1[0-6])?$/;

/** Tunnels the page offers, at most (the marks allow 15). */
export const MAX_TUNNELS = 8;

export function isTunnelName(name: string | undefined): boolean {
  return name !== undefined && TUNNEL_NAME.test(name);
}

/** Which kind a tunnel's name says it is. */
export function kindOfName(name: string): TunnelKind {
  return name.startsWith('ovpn_') ? 'openvpn' : 'wireguard';
}

/** A new tunnel's name: the kind's first one no section has. */
export function newTunnelName(kind: TunnelKind, taken: ReadonlySet<string>): string {
  const base = kind === 'openvpn' ? 'ovpn_out' : 'wg_out';
  if (!taken.has(base)) return base;
  for (let n = 2; n <= 16; n++) if (!taken.has(`${base}${String(n)}`)) return `${base}${String(n)}`;
  return `${base}16`;
}

export const MARK_MASK = '0xf0000000';

/** A slot's mark as fw4 and netifd take it: 0x20000000/0xf0000000 for slot 2. */
export function slotMark(slot: number): string {
  return `0x${slot.toString(16)}0000000/${MARK_MASK}`;
}

/** The slot a rule's mark names; undefined for one that isn't a tunnel's. */
export function slotOfMark(mark: string | undefined): number | undefined {
  const m = /^0x([1-9a-f])0000000\/0xf0000000$/i.exec(mark?.trim() ?? '');
  return m?.[1] === undefined ? undefined : Number.parseInt(m[1], 16);
}

export function slotTable(slot: number): string {
  return String(2100 + slot - 1);
}

export function slotPriority(slot: number): number {
  return 1000 + 10 * (slot - 1);
}

/** The lowest slot no tunnel has. */
export function freeSlot(used: Iterable<number>): number {
  const taken = new Set(used);
  for (let s = 1; s <= 15; s++) if (!taken.has(s)) return s;
  return 15;
}

/** The zones whose devices may use a tunnel: the home network, the guest networks and the VLAN networks. */
export type SourceZone = 'lan' | ExtraId;
export const SOURCE_ZONES: readonly SourceZone[] = ['lan', ...EXTRA_IDS];

/** <tunnel>_lan, <tunnel>_guest2…: the forwarding from a zone into the tunnel. */
export function forwardSection(t: string, zone: SourceZone): string {
  return `${t}_${zone}`;
}

/** <tunnel>_mark_lan…: the MARK rule for a zone's devices (IPv4 only when there are sites that go direct). */
export function markSection(t: string, zone: SourceZone): string {
  return `${t}_mark_${zone}`;
}

/** <tunnel>_mark6_lan…: its IPv6 twin, there only with sites that go direct (each family has its own set). */
export function mark6Section(t: string, zone: SourceZone): string {
  return `${t}_mark6_${zone}`;
}

/** <tunnel>_leak_lan…: the kill switch's block of a zone's marked traffic to the internet. */
export function leakSection(t: string, zone: SourceZone): string {
  return `${t}_leak_${zone}`;
}

/** The provider's server: a WireGuard tunnel's one peer, and OpenWrt's section type for it. */
export const peerType = (t: string): string => `wireguard_${t}`;
export const peerSection = (t: string): string => `${t}_server`;

/** An OpenVPN tunnel's routes into its table (netifd adds them while the tunnel is up). */
export const routeSection = (t: string): string => `${t}_default`;
export const route6Section = (t: string): string => `${t}_default6`;

/**
 * netifd's rule and rule6 sections: past the main table's own routes, into
 * the tunnel's table, the kill switch; and `_out`, which sends what the
 * router itself sends bound to the tunnel (its DNS forwarder's lookups) into
 * the tunnel's table, where its routes are.
 */
export function tunnelRules(t: string): string[] {
  return [`${t}_main`, `${t}_via`, `${t}_kill`, `${t}_out`];
}
export function tunnelRules6(t: string): string[] {
  return tunnelRules(t).map((r) => `${r}6`);
}

/** Every firewall section a tunnel may have. */
export function tunnelFirewall(t: string): string[] {
  return [t, ...SOURCE_ZONES.flatMap((z) => [forwardSection(t, z), markSection(t, z), mark6Section(t, z), leakSection(t, z)])];
}

/** The tunnel a firewall section belongs to, or undefined (the shared ones included). */
export function tunnelOfSection(section: string): string | undefined {
  const t = /^((?:wg_out|ovpn_out)(?:[2-9]|1[0-6])?)(?:_.*)?$/.exec(section)?.[1];
  return t !== undefined && tunnelFirewall(t).includes(section) ? t : undefined;
}

/**
 * Sites that go direct, for every tunnel: fw4's two sets of their addresses
 * (no timeout), and dhcp's ipset section of the same name without the
 * family, the one place the list of names lives, which has dnsmasq fill the
 * sets as it answers (LuCI: DHCP and DNS → IP Sets). The marking rules
 * leave traffic to those addresses alone. The VPN's DNS forwarders and
 * AdGuard Home read the names from there too. Named from when there was one
 * tunnel.
 */
export const DIRECT_SET4 = 'wg_out_direct4';
export const DIRECT_SET6 = 'wg_out_direct6';
export const DIRECT_DNS = 'wg_out_direct';

/**
 * From when there was one tunnel: the home network's devices that didn't
 * use it ("everyone except" as a second rule taking the mark off), and per
 * zone and family a rule taking the mark off traffic to the direct sites.
 * Read once and deleted by the next save: the marking rules do both now.
 */
export const LEGACY_SKIP = 'wg_out_skip';
export function legacyDirectRule(zone: SourceZone, family: 4 | 6): string {
  return `${DIRECT_DNS}_${zone}_${String(family)}`;
}
export const LEGACY_FIREWALL: readonly string[] = [
  LEGACY_SKIP,
  ...SOURCE_ZONES.flatMap((z) => [legacyDirectRule(z, 4), legacyDirectRule(z, 6)]),
];

/** The Smart Queue inside a tunnel: sqm.<tunnel>, on its device and its ifb4<tunnel>. */
export const queueSection = (t: string): string => t;

export function isVpnShaper(device: string | undefined): boolean {
  return device !== undefined && (isTunnelName(device) || (device.startsWith('ifb4') && isTunnelName(device.slice(4))));
}

/** milkflint.<tunnel>: what OpenWrt has nowhere for (its name, who it was given to, its DNS). */
export const TUNNEL_META_TYPE = 'vpn_tunnel';
/** milkflint.vpn_tunnels: the tunnels' order, first first. */
export const ORDER_SECTION = 'vpn_tunnels';
export const ORDER_TYPE = 'vpn_tunnels';
/** milkflint.vpn_client: wg_out's DNS from before there were several; read when milkflint.wg_out isn't there, deleted by the next save. */
export const LEGACY_META = 'vpn_client';

/**
 * Saved presets of a WireGuard tunnel's settings: milkflint.vpnp_<n> (type
 * vpn_profile), and the pointer to each tunnel's active one in
 * milkflint.vpn_profiles (option active for wg_out, active_<tunnel> for the
 * others). Neither is part of what a tunnel owns: Remove keeps the profiles.
 */
export const PROFILE_TYPE = 'vpn_profile';
export const PROFILE_PREFIX = 'vpnp_';
export const PROFILES_POINTER = 'vpn_profiles';
export const PROFILES_POINTER_TYPE = 'vpn_profiles';
export function pointerOption(t: string): string {
  return t === 'wg_out' ? 'active' : `active_${t}`;
}

/** The OpenVPN config files the router keeps for client tunnels. */
export const OVPN_DIR = '/etc/openvpn/milkflint';

/** The page's firewall sections every tunnel shares: the sites' sets, and the old ones a save deletes. */
export const SHARED_FIREWALL: readonly string[] = [DIRECT_SET4, DIRECT_SET6, ...LEGACY_FIREWALL];
