import { tx } from '@/i18n/core';
// Home devices reach the tailnet, without Tailscale on them. The
// forwardings are build.ts's: the exit node's networks need the same ones.
import { type Brick, networkNames, orFirst } from './brick';

export const reach: Brick = {
  id: 'reach',
  side: 'out',
  key: 'reach',
  get title(): string {
    return tx('tailscale', 'reach.reachMyTailnetFromHome');
  },
  get description(): string {
    return tx('tailscale', 'reach.theTVAConsoleOrAnyDevice');
  },
  turnedOn: (f, ground) => ({ reachNets: orFirst(f.reachNets, ground) }),
  adds: (f, ground) =>
    tx('tailscale', 'reach.mayOpenYourTailnetsDevices', {
      value: networkNames(f.reachNets, ground) ?? tx('tailscale', 'reach.theNetworksYouChoose'),
    }),
  get without(): string {
    return tx('tailscale', 'reach.devicesAtHomeCantOpenYourTailnets');
  },
  state: (_, status) => {
    const online = status.peers.filter((p) => p.online).length;
    if (status.peers_total === 0) return { tone: 'wait', text: tx('tailscale', 'reach.noOtherDeviceInYourTailnetYet') };
    return {
      tone: 'ok',
      text: tx('tailscale', 'reach.ofDevicesOnline', { online: String(online), peers_total: String(status.peers_total) }),
    };
  },
};
