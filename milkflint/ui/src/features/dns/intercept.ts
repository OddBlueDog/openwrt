// The DNS page's "catch devices with their own DNS": a port forward (fw4
// redirect) that sends DNS from a zone's devices to the router, whatever
// server they asked. fw4 takes one source zone per redirect, so there's one
// for the home network and one for each guest or VLAN network's zone and the
// Remote access zones (WireGuard's and OpenVPN's). The home network's is the switch: while it's on, the
// DNS page makes one for every such zone there is, the Guest Wi-Fi, VLANs and
// Remote access pages make one for a zone they set up, and their Remove
// takes it out with the rest of the zone. Those zones' own rules already let
// DNS through to the router.
import type { Change, Section } from '@/lib/api/uci';
import { fw4Enabled } from '@/lib/api/zones';
import { OVPN, SERVER } from '../remote-access/sections';
import { EXTRA_IDS, type ExtraId } from '../networks';

/** The home network's (its old name, kept so the switch reads what's there). */
export const INTERCEPT = 'milkflint_dns_intercept';

export type InterceptZone = 'lan' | ExtraId | typeof SERVER | typeof OVPN;

/** milkflint_dns_intercept, milkflint_dns_intercept_guest2… */
export function interceptSection(zone: InterceptZone): string {
  return zone === 'lan' ? INTERCEPT : `${INTERCEPT}_${zone}`;
}

/** Every section name an intercept can have. */
export const INTERCEPT_SECTIONS: readonly string[] = (['lan', ...EXTRA_IDS, SERVER, OVPN] as const).map(interceptSection);

/** The switch: the home network's redirect is there and on. */
export function interceptOn(firewall: readonly Section[]): boolean {
  const s = firewall.find((x) => x['.name'] === INTERCEPT);
  return s !== undefined && fw4Enabled(s);
}

export function addIntercept(zone: InterceptZone): Change {
  // Intercept DNS (MilkFlint), Intercept DNS Guest2 (MilkFlint), Intercept DNS Remote access (MilkFlint)…
  const which =
    zone === 'lan'
      ? ''
      : zone === SERVER
        ? ' Remote access'
        : zone === OVPN
          ? ' Remote access OpenVPN'
          : ` ${zone.charAt(0).toUpperCase()}${zone.slice(1)}`;
  return {
    op: 'add',
    config: 'firewall',
    type: 'redirect',
    name: interceptSection(zone),
    values: {
      name: `Intercept DNS${which} (MilkFlint)`,
      src: zone,
      src_dport: '53',
      proto: 'tcp udp',
      target: 'DNAT',
      family: 'any',
    },
  };
}

/**
 * The DNS page's "Block encrypted DNS that skips the router": devices' DNS
 * over TLS and QUIC (port 853, TCP and UDP) to the internet is refused, so
 * they go back to the router's. One rule from any zone into the internet's, so
 * a port forward from the internet to a server at home isn't caught, nor is
 * the router's own encrypted DNS (it isn't forwarded), nor devices sent
 * through a VPN tunnel (their way out is the tunnel's zone). Refused, not
 * dropped, so a device that can fall back does so at once.
 */
export const BLOCK_DOT = 'milkflint_dns_block_dot';

/** Outside encrypted DNS is refused: the rule for it is there and on. */
export function dotBlocked(firewall: readonly Section[]): boolean {
  return firewall.some((s) => s['.name'] === BLOCK_DOT && fw4Enabled(s));
}

/** `wan`, the internet zone's name ('wan' on OpenWrt, unless renamed). */
export function addBlockDot(wan: string): Change {
  return {
    op: 'add',
    config: 'firewall',
    type: 'rule',
    name: BLOCK_DOT,
    values: {
      name: 'Block outside encrypted DNS (MilkFlint)',
      src: '*',
      dest: wan,
      dest_port: '853',
      proto: 'tcp udp',
      target: 'REJECT',
      family: 'any',
    },
  };
}
