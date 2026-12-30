import { tx } from '@/i18n/core';
// Be an exit node: tailnet devices use the internet through this router.
import { TAILSCALE } from '../sections';
import { type Brick, firewall } from './brick';

export const offerExit: Brick = {
  id: 'offer-exit',
  side: 'in',
  key: 'offerExit',
  get title(): string {
    return tx('tailscale', 'offerExit.beAnExitNode');
  },
  get description(): string {
    return tx('tailscale', 'offerExit.awayFromHomeSendAPhonesOr');
  },
  // a router can't be one and use one
  turnedOn: () => ({ useExit: false }),
  adds: () => tx('tailscale', 'offerExit.yourTailnetsDevicesMayUseTheInternet'),
  get without(): string {
    return tx('tailscale', 'offerExit.yourTailnetCantUseTheInternetThrough');
  },
  sections: (_, { wanZone }) => [firewall('forwarding', `${TAILSCALE}_to_internet`, { src: TAILSCALE, dest: wanZone })],
  state: (_, status) => {
    if (status.me === null) return undefined;
    return status.me.exit_approved
      ? { tone: 'ok', text: tx('tailscale', 'offerExit.approvedChooseThisRouterAsTheExit') }
      : { tone: 'wait', text: tx('tailscale', 'offerExit.needsYourApprovalAsAnExitNode') };
  },
};
