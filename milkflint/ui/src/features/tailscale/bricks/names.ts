import { tx } from '@/i18n/core';
// Device names at home: dnsmasq sends lookups of the tailnet's names to
// Tailscale (the router's tailscale-keeper sets that up once it knows what
// they end in).
import type { Brick } from './brick';

export const names: Brick = {
  id: 'names',
  side: 'out',
  key: 'names',
  get title(): string {
    return tx('tailscale', 'names.namesAtHome');
  },
  get description(): string {
    return tx('tailscale', 'names.openYourTailnetsDevicesByNameRather');
  },
  adds: () => tx('tailscale', 'names.theRoutersDNSAsksTailscaleForYour'),
  state: (_, status) => {
    if (status.tailnet === null) return undefined;
    if (!status.tailnet.names || status.tailnet.suffix === null)
      return { tone: 'wait', text: tx('tailscale', 'names.magicDNSIsOffInYourTailnetTurn') };
    const example = status.peers.find((p) => p.dns_name !== null)?.dns_name ?? `device.${status.tailnet.suffix}`;
    return { tone: 'ok', text: tx('tailscale', 'names.forExample', { example }) };
  },
};
