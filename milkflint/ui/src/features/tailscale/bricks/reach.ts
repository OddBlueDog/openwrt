// Home devices reach the tailnet, without Tailscale on them. The
// forwardings are build.ts's: the exit node's networks need the same ones.
import { type Brick, networkNames, orFirst } from './brick';

export const reach: Brick = {
  id: 'reach',
  side: 'out',
  key: 'reach',
  title: 'Reach my tailnet from home',
  description: 'The TV, a console or any device at home opens your tailnet’s devices, without the Tailscale app.',
  turnedOn: (f, ground) => ({ reachNets: orFirst(f.reachNets, ground) }),
  adds: (f, ground) => `${networkNames(f.reachNets, ground) ?? 'The networks you choose'} may open your tailnet’s devices.`,
  without: 'Devices at home can’t open your tailnet’s devices.',
  state: (_, status) => {
    const online = status.peers.filter((p) => p.online).length;
    if (status.peers_total === 0) return { tone: 'wait', text: 'No other device in your tailnet yet.' };
    return { tone: 'ok', text: `${String(online)} of ${String(status.peers_total)} devices online.` };
  },
};
