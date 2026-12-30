import { tx } from '@/i18n/core';
// Other sites' networks: routes other subnet routers share are used here.
import { listText } from '@/lib/format';
import { overlaps, parseNet } from '@/lib/ip-prefix';
import type { HomeNetwork, Peer, TailscaleForm } from '../model';
import { type Brick, chosen, type Ground, orFirst } from './brick';

/** Other devices' networks, and whose they are. */
export function sharedNetworks(peers: readonly Peer[]): { range: string; by: string; online: boolean }[] {
  return peers.flatMap((p) => p.routes.map((range) => ({ range, by: p.name, online: p.online })));
}

/** The home networks that use the same addresses as one of another site's. */
export function clashing(peers: readonly Peer[], networks: readonly HomeNetwork[]): HomeNetwork[] {
  const theirs = sharedNetworks(peers).map((r) => parseNet(r.range));
  return networks.filter((n) => n.range !== undefined && theirs.some((t) => overlaps(t, parseNet(n.range ?? ''))));
}

/** Whether anything at home may send into the tailnet at all: those are another block's to choose. */
const homeMay = (f: TailscaleForm, ground: Ground): boolean => f.reach && chosen(f.reachNets, ground).length > 0;

export const acceptRoutes: Brick = {
  id: 'accept-routes',
  side: 'out',
  key: 'acceptRoutes',
  get title(): string {
    return tx('tailscale', 'acceptRoutes.reachOtherSites');
  },
  get description(): string {
    return tx('tailscale', 'acceptRoutes.useTheNetworksOtherRoutersInYour');
  },
  // home's devices only get there with the other one
  turnedOn: (f, ground) => ({ reach: true, reachNets: orFirst(f.reachNets, ground) }),
  adds: (f, ground) =>
    homeMay(f, ground)
      ? tx('tailscale', 'acceptRoutes.networksOtherSitesShareAreReachedThrough', {
          value: f.keepAddresses ? tx('tailscale', 'acceptRoutes.withYourDevicesOwnAddresses') : '',
        })
      : tx('tailscale', 'acceptRoutes.networksOtherSitesShareAreReachedFrom'),
  zone: (f) => (f.keepAddresses ? { masq: undefined, masq6: undefined } : {}),
  state: (f, status, ground) => {
    if (!homeMay(f, ground)) return { tone: 'problem', text: tx('tailscale', 'acceptRoutes.devicesAtHomeCantUseTheseTurn') };
    const shared = sharedNetworks(status.peers);
    if (shared.length === 0) return { tone: 'wait', text: tx('tailscale', 'acceptRoutes.noOtherDeviceSharesANetworkYet') };
    const same = clashing(status.peers, ground.networks);
    if (same.length > 0)
      return {
        tone: 'problem',
        text: tx('tailscale', 'acceptRoutes.theSameAddressesAsAnotherSiteYourByCount', {
          value: listText(same.map((n) => n.label)),
          count: same.length,
        }),
      };
    return { tone: 'ok', text: `${listText(shared.map((r) => `${r.range} (${r.by})`))}.` };
  },
};
