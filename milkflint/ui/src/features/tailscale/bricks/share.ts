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
  title: 'Share home networks',
  description: 'Your tailnet’s devices reach the NAS, printers and cameras at home, with nothing to install on them.',
  turnedOn: (f, ground) => ({ shareNets: f.shareRanges.length > 0 ? f.shareNets : orFirst(f.shareNets, ground) }),
  adds: (f, ground) =>
    `Your tailnet reaches every device on ${networkNames(f.shareNets, ground, f.shareRanges) ?? 'the networks you choose'}.`,
  without: 'Your tailnet can’t reach your home networks.',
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
    if (waiting.length === 0) return { tone: 'ok', text: 'Approved: your tailnet’s devices can use it.' };
    return { tone: 'wait', text: `${listText(waiting)} ${waiting.length === 1 ? 'needs' : 'need'} your approval.` };
  },
};
