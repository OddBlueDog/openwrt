// DNS for the tailnet: its devices may ask this router, so ad blocking and
// home names work away from home. Which DNS server they ask is set in the
// tailnet's admin console, not here.
import { TAILSCALE } from '../sections';
import { type Brick, firewall } from './brick';

export const serveDns: Brick = {
  id: 'serve-dns',
  side: 'in',
  key: 'serveDns',
  title: 'DNS for my tailnet',
  description: 'Your ad blocking and your home devices’ names work away from home too.',
  adds: () => 'Your tailnet may ask this router for names (DNS), so its DNS no longer answers the home networks only.',
  // dnsmasq answers only the router's own networks until it's told otherwise: build.ts
  sections: () => [
    firewall('rule', `${TAILSCALE}_dns`, {
      name: 'Tailscale: DNS',
      src: TAILSCALE,
      proto: ['tcp', 'udp'],
      dest_port: '53',
      target: 'ACCEPT',
    }),
  ],
};
