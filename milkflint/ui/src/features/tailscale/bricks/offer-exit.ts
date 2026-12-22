// Be an exit node: tailnet devices use the internet through this router.
import { TAILSCALE } from '../sections';
import { type Brick, firewall } from './brick';

export const offerExit: Brick = {
  id: 'offer-exit',
  side: 'in',
  key: 'offerExit',
  title: 'Be an exit node',
  description: 'Away from home, send a phone’s or laptop’s internet through this router: safer on hotel and café Wi-Fi.',
  // a router can't be one and use one
  turnedOn: () => ({ useExit: false }),
  adds: () => 'Your tailnet’s devices may use the internet through your connection.',
  without: 'Your tailnet can’t use the internet through home.',
  sections: (_, { wanZone }) => [firewall('forwarding', `${TAILSCALE}_to_internet`, { src: TAILSCALE, dest: wanZone })],
  state: (_, status) => {
    if (status.me === null) return undefined;
    return status.me.exit_approved
      ? { tone: 'ok', text: 'Approved: choose this router as the exit node in a device’s Tailscale app.' }
      : { tone: 'wait', text: 'Needs your approval as an exit node.' };
  },
};
