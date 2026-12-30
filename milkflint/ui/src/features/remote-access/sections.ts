// The sections the Remote access page makes and keeps up. Two servers, each
// named after its interface so LuCI shows every part in its usual place:
// WireGuard's wg_in (the interface and a peer per device, Network →
// Interfaces) and OpenVPN's ovpn_in (its instance and a section per device in
// /etc/config/openvpn, and an interface for its tun device). Each has a
// firewall zone, its open port, DNS to the router and its ways out: to the
// internet, the home network and each guest or VLAN network the devices may
// reach (Network → Firewall). Shared with the Firewall page, which labels
// them, and the DNS page, whose intercept covers the zones too.
import { EXTRA_IDS, type ExtraId } from '../networks';
import { intToIp, ipToInt, netmaskOf } from '@/lib/api/network';

/** Format an OpenVPN `push` route directive (`route <network> <netmask>`) for an IPv4 CIDR. */
export function ovpnPushRoute(ipaddr: string, prefix: number): string | undefined {
  const ip = ipToInt(ipaddr);
  if (ip === undefined || !Number.isInteger(prefix) || prefix < 1 || prefix > 32) return undefined;
  const size = 2 ** (32 - prefix);
  return `route ${intToIp(Math.floor(ip / size) * size)} ${netmaskOf(prefix)}`;
}

/** WireGuard's server: its interface, zone and the prefix of its sections. */
export const SERVER = 'wg_in';

/** OpenVPN's server: its instance (openvpn.ovpn_in), its tun device and interface, its zone. */
export const OVPN = 'ovpn_in';

export type ServerId = typeof SERVER | typeof OVPN;
export const SERVERS: readonly ServerId[] = [SERVER, OVPN];

/** OpenWrt's section type for the WireGuard interface's peers. */
export const PEER_TYPE = `wireguard_${SERVER}`;

/** An OpenVPN device: openvpn.ovpn_in_<8 hex> (OpenWrt's init runs only sections of type openvpn, so it leaves these be). */
export const OVPN_DEVICE_TYPE = 'ovpn_device';

/** Where the router keeps the OpenVPN server's certificates and the files that let each device in. */
export const OVPN_DIR = `/etc/openvpn/${OVPN}`;

/** <server>_guest, <server>_net1…: the forwarding into a guest or VLAN network. */
export function extraForward(server: ServerId, zone: ExtraId): string {
  return `${server}_${zone}`;
}

/** The other server: WireGuard's for OpenVPN, OpenVPN's for WireGuard. */
export function otherServer(server: ServerId): ServerId {
  return server === SERVER ? OVPN : SERVER;
}

/** <server>_<other>: the forwarding into the other server's devices, while both run and devices may reach each other. */
export function crossForward(server: ServerId): string {
  return `${server}_${otherServer(server)}`;
}

/**
 * A server's zone, open port, DNS to the router, and its forwardings to the
 * internet, the home network, each extra network and the other server.
 */
export function serverFirewall(server: ServerId): string[] {
  return [
    server,
    `${server}_port`,
    `${server}_dns`,
    `${server}_wan`,
    `${server}_lan`,
    ...EXTRA_IDS.map((id) => extraForward(server, id)),
    crossForward(server),
  ];
}

/** Every firewall section of both servers. */
export const SERVER_FIREWALL: readonly string[] = SERVERS.flatMap(serverFirewall);

/** milkflint.remote_access: the address devices connect to, which OpenWrt has nowhere for (both servers share it). */
export const SERVER_META = 'remote_access';
