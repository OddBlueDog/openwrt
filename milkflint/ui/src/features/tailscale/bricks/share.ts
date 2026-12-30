import { tx } from '@/i18n/core';
// Share home networks: the router is a subnet router for the ones chosen.
import { listText } from '@/lib/format';
import type { HomeNetwork } from '../model';
import { TAILSCALE } from '../sections';
import { type Brick, chosen, firewall, networkNames, orFirst } from './brick';

/** What the pages call a shared range: its network's name, or the range itself. */
export function rangeLabel(range: string, networks: readonly HomeNetwork[]): string {
  return networks.find((n) => n.range === range)?.label ?? range;
}

export const share: Brick = {
  id: 'share',
  side: 'in',
  key: 'share',
  get title(): string {
    return tx('tailscale', 'share.shareHomeNetworks');
  },
  get description(): string {
    return tx('tailscale', 'share.yourTailnetsDevicesReachTheNASPrinters');
  },
  turnedOn: (f, ground) => ({ shareNets: f.shareRanges.length > 0 ? f.shareNets : orFirst(f.shareNets, ground) }),
  adds: (f, ground) =>
    tx('tailscale', 'share.yourTailnetReachesEveryDeviceOn', {
      value: networkNames(f.shareNets, ground, f.shareRanges) ?? tx('tailscale', 'share.theNetworksYouChoose'),
    }),
  get without(): string {
    return tx('tailscale', 'share.yourTailnetCantReachYourHomeNetworks');
  },
  sections: (f, ground) => [
    ...chosen(f.shareNets, ground).map((n) =>
      firewall('forwarding', `${TAILSCALE}_to_${n.id}`, { src: TAILSCALE, dest: n.zone }),
    ),
    ...(f.shareRanges.length === 0
      ? []
      : [
          firewall('rule', `${TAILSCALE}_ranges`, {
            name: 'Tailscale: shared ranges',
            src: TAILSCALE,
            dest: '*',
            dest_ip: f.shareRanges,
            proto: ['all'],
            target: 'ACCEPT',
          }),
        ]),
  ],
  state: (_, status, ground) => {
    const routes = status.me?.routes ?? [];
    if (routes.length === 0) return undefined;
    const waiting = routes.filter((r) => !r.approved).map((r) => rangeLabel(r.range, ground.networks));
    if (waiting.length === 0) return { tone: 'ok', text: tx('tailscale', 'share.approvedYourTailnetsDevicesCanUseIt') };
    return {
      tone: 'wait',
      text: tx('tailscale', 'share.yourApprovalByCount', { value: listText(waiting), count: waiting.length }),
    };
  },
};
