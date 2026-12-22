// The sections the Tailscale page makes and keeps up, all named `tailscale`
// or `tailscale_…`, so LuCI shows each in its usual place: the zone, its
// forwardings and rules (Network → Firewall) and the routing rules (Network
// → Routing). Shared with the Firewall page, which labels them. Tailscale's
// own firewall rules are off: these are the only ones.

/** The settings (milkflint.tailscale), and the firewall zone. */
export const TAILSCALE = 'tailscale';

/** The device Tailscale makes (tailscaled --tun's default). */
export const DEVICE = 'tailscale0';

/** Tailscale's own choice of UDP port, and OpenWrt's default for it. */
export const DEFAULT_PORT = '41641';

/** Every tailnet's addresses: IPv4 from the shared range, IPv6 from Tailscale's own. */
export const TAILNET4 = '100.64.0.0/10';
export const TAILNET6 = 'fd7a:115c:a1e0::/48';

/** Whether this page made a firewall or network section. */
export function isTailscaleSection(name: string): boolean {
  return name === TAILSCALE || name.startsWith(`${TAILSCALE}_`);
}

/** The settings that name networks here. Subnets & VLANs takes one it removes out of them. */
export const NETWORK_LISTS = ['share_net', 'reach_net', 'exit_net'] as const;

/**
 * Where the routing rules go. Tailscale's own sit at 5210 to 5270, and the
 * last sends everything into its table (52), which holds the way out
 * through an exit node too. These come before them:
 *
 * - the router's own networks first (`local`), then the tailnet's addresses
 *   and other sites' networks (`tailnet`), before a VPN tunnel (1000 up) or
 *   Multi-WAN sends them elsewhere;
 * - with an exit node, the chosen networks into the table (`exit`), nowhere
 *   else (`stop`), and all the rest over Tailscale's rules (`rest`, which
 *   jumps to `after`);
 * - Tailscale's own packets over its rules too (`own`): those send them out
 *   by the main table, so by a line Multi-WAN (6000 up) has found dead.
 */
export const PRIORITY = { local: 890, tailnet: 900, exit: 1500, stop: 1510, rest: 1590, own: 5200, after: 5300 } as const;

/** Tailscale's routing table. */
export const TABLE = '52';

/** What Tailscale marks its own packets with: they go out by the internet, never into the tailnet. */
export const OWN_MARK = '0x80000/0xff0000';
