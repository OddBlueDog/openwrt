// Device names at home: dnsmasq sends lookups of the tailnet's names to
// Tailscale (the router's tailscale-keeper sets that up once it knows what
// they end in).
import type { Brick } from './brick';

export const names: Brick = {
  id: 'names',
  side: 'out',
  key: 'names',
  title: 'Names at home',
  description: 'Open your tailnet’s devices by name rather than by address.',
  adds: () => 'The router’s DNS asks Tailscale for your tailnet’s names, and only for those.',
  state: (_, status) => {
    if (status.tailnet === null) return undefined;
    if (!status.tailnet.names || status.tailnet.suffix === null)
      return { tone: 'wait', text: 'MagicDNS is off in your tailnet: turn it on in its DNS settings.' };
    const example = status.peers.find((p) => p.dns_name !== null)?.dns_name ?? `device.${status.tailnet.suffix}`;
    return { tone: 'ok', text: `For example ${example}` };
  },
};
