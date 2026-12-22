// Tailscale SSH: Tailscale itself answers SSH at the router's tailnet
// address and signs people in as the tailnet's rules say. It never goes
// through the firewall's input, so it works with admin access off.
import type { Brick } from './brick';

export const ssh: Brick = {
  id: 'ssh',
  side: 'in',
  key: 'ssh',
  title: 'Tailscale SSH',
  description: 'A terminal on the router without a password or keys: your tailnet’s access rules decide who gets in.',
  adds: () =>
    'Tailscale answers SSH at the router’s tailnet address itself, so the firewall has no say: your tailnet’s rules do.',
};
