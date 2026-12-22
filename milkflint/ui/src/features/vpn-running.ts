// Which VPNs the router runs, from its config: the two remote access servers
// (WireGuard's wg_in, OpenVPN's ovpn_in), every client tunnel and Tailscale.
// The VPN pages ask here, so that turning one on while another runs says so:
// each VPN running at once takes its own share of the processor and memory,
// and OpenVPN, which encrypts in a program rather than in the kernel unless
// its offload applies, the most.
import { bool, type Section, str } from '@/lib/api/uci';
import { listText } from '@/lib/format';
import { TAILSCALE } from './tailscale/sections';
import { isTunnelName, kindOfName, TUNNEL_META_TYPE, type TunnelKind } from './vpn-client/sections';

export interface RunningVpn {
  /** its interface: wg_in, ovpn_in, wg_out2… */
  id: string;
  /** what the pages call it */
  name: string;
  kind: TunnelKind;
}

export const WG_SERVER = 'wg_in';
export const OVPN_SERVER = 'ovpn_in';

/** A client tunnel's name when it has no label of its own. */
export function defaultTunnelLabel(kind: TunnelKind): string {
  return kind === 'openvpn' ? 'OpenVPN tunnel' : 'WireGuard tunnel';
}

/**
 * A client tunnel's label: milkflint.<tunnel>'s, or, as the VPN page shows
 * one without, its server's host, or its kind's.
 */
export function tunnelLabel(name: string, milkflint: readonly Section[], network: readonly Section[] = []): string {
  const meta = milkflint.find((s) => s['.type'] === TUNNEL_META_TYPE && s['.name'] === name);
  const set = str(meta, 'label')?.trim();
  if (set !== undefined && set !== '') return set;
  const kind = kindOfName(name);
  const host =
    kind === 'openvpn'
      ? str(meta, 'server')?.split(/\s+/)[0]
      : str(
          network.find((s) => s['.type'] === `wireguard_${name}`),
          'endpoint_host',
        )?.trim();
  return host !== undefined && host !== '' ? host : defaultTunnelLabel(kind);
}

function ovpnOn(openvpn: readonly Section[] | undefined, name: string): boolean {
  const s = openvpn?.find((x) => x['.type'] === 'openvpn' && x['.name'] === name);
  return s !== undefined && (bool(s, 'enabled') || bool(s, 'enable'));
}

/** Every VPN that's on as the config stands. */
export function vpnsOn(
  network: readonly Section[],
  openvpn: readonly Section[] | undefined,
  milkflint: readonly Section[],
): RunningVpn[] {
  const out: RunningVpn[] = [];
  const iface = (name: string): Section | undefined =>
    network.find((s) => s['.type'] === 'interface' && s['.name'] === name && !bool(s, 'disabled'));
  if (str(iface(WG_SERVER), 'proto') === 'wireguard')
    out.push({ id: WG_SERVER, name: 'WireGuard remote access', kind: 'wireguard' });
  if (iface(OVPN_SERVER) !== undefined && ovpnOn(openvpn, OVPN_SERVER))
    out.push({ id: OVPN_SERVER, name: 'OpenVPN remote access', kind: 'openvpn' });
  for (const s of network) {
    const name = s['.name'];
    if (s['.type'] !== 'interface' || !isTunnelName(name) || bool(s, 'disabled')) continue;
    const kind = kindOfName(name);
    if (kind === 'openvpn' ? !ovpnOn(openvpn, name) : str(s, 'proto') !== 'wireguard') continue;
    out.push({ id: name, name: tunnelLabel(name, milkflint, network), kind });
  }
  // encrypted in a program too, but WireGuard's way
  if (
    bool(
      milkflint.find((s) => s['.name'] === TAILSCALE && s['.type'] === TAILSCALE),
      'enabled',
    )
  )
    out.push({ id: TAILSCALE, name: 'Tailscale', kind: 'wireguard' });
  return out;
}

/** What the note says: the VPNs already running, and what another costs. */
export function othersText(others: readonly RunningVpn[], kind: TunnelKind): string {
  const names = listText(others.map((o) => o.name));
  const verb = others.length === 1 ? 'is' : 'are';
  const cost =
    kind === 'openvpn'
      ? 'Each VPN running at once takes more of the router’s processor and memory, and OpenVPN takes the most: under a full line, the internet can slow down for everyone.'
      : 'Each VPN running at once takes more of the router’s processor and memory: under a full line, the internet can slow down for everyone.';
  return `${names} ${verb} already running. ${cost}`;
}
