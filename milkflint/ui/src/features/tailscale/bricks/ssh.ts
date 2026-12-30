import { tx } from '@/i18n/core';
// Tailscale SSH: Tailscale itself answers SSH at the router's tailnet
// address and signs people in as the tailnet's rules say. It never goes
// through the firewall's input, so it works with admin access off.
import type { Brick } from './brick';

export const ssh: Brick = {
  id: 'ssh',
  side: 'in',
  key: 'ssh',
  get title(): string {
    return tx('tailscale', 'ssh.tailscaleSSH');
  },
  get description(): string {
    return tx('tailscale', 'ssh.aTerminalOnTheRouterWithoutA');
  },
  adds: () => tx('tailscale', 'ssh.tailscaleAnswersSSHAtTheRoutersTailnet'),
};
