// Send home through an exit node: the chosen networks' internet traffic
// leaves from another device of the tailnet. Tailscale sends everything
// that isn't its own there; the rules here narrow that to what was chosen.
import { listText } from '@/lib/format';
import { AUTO, type TailscaleForm } from '../model';
import { PRIORITY, TABLE, TAILNET4, TAILNET6, TAILSCALE } from '../sections';
import { type Brick, chosen, firewall, networkNames, orFirst, routing } from './brick';

/** What a network that may use the exit node, but not the tailnet, is kept from: its devices and other sites' networks. */
const PRIVATE = [TAILNET4, '10.0.0.0/8', '172.16.0.0/12', '192.168.0.0/16', TAILNET6, 'fc00::/7'];

/** The exit node's name as the page shows it. */
export function exitLabel(form: Pick<TailscaleForm, 'exitNode' | 'exitName'>): string {
  if (form.exitNode === AUTO) return 'the best exit node';
  return form.exitName === '' ? form.exitNode : form.exitName;
}

export const useExit: Brick = {
  id: 'use-exit',
  side: 'out',
  key: 'useExit',
  title: 'Use an exit node',
  description: 'Send a home network’s internet through another device in your tailnet, such as a server abroad.',
  turnedOn: (f, ground) => ({
    offerExit: false,
    keepAddresses: false,
    exitNets: f.exitRouter ? f.exitNets : orFirst(f.exitNets, ground),
  }),
  adds: (f, ground) => {
    const who = [networkNames(f.exitNets, ground), f.exitRouter ? 'the router itself' : undefined].filter((x) => x !== undefined);
    // none chosen yet: the block says so
    if (who.length === 0 || f.exitNode === '')
      return 'Sends a home network’s internet through an exit node, once both are chosen.';
    const nets = chosen(f.exitNets, ground).length;
    const cut = nets === 1 ? 'that network has' : 'those networks have';
    const otherwise = f.killSwitch && nets > 0 ? ` While Tailscale isn’t connected, ${cut} no internet.` : '';
    return `The internet for ${listText(who)} goes through ${exitLabel(f)}.${otherwise}`;
  },
  sections: (f, ground) => {
    const nets = chosen(f.exitNets, ground);
    return [
      ...nets.flatMap((n) => [
        ...routing(`${TAILSCALE}_exit_${n.id}`, { in: n.id, lookup: TABLE, priority: String(PRIORITY.exit) }),
        ...(f.killSwitch
          ? routing(`${TAILSCALE}_stop_${n.id}`, { in: n.id, action: 'unreachable', priority: String(PRIORITY.stop) })
          : []),
        ...(f.reach && f.reachNets.includes(n.id)
          ? []
          : [
              firewall('rule', `${TAILSCALE}_only_exit_${n.id}`, {
                // not its label: a network renamed isn't a rule changed elsewhere
                name: `Tailscale: ${n.zone} uses the exit node only`,
                src: n.zone,
                dest: TAILSCALE,
                dest_ip: PRIVATE,
                proto: ['all'],
                target: 'REJECT',
              }),
            ]),
      ]),
      // everything else jumps over Tailscale's own rules, which would send it to the exit node too
      ...routing(`${TAILSCALE}_rest`, {
        ...(f.exitRouter ? { in: 'loopback', invert: '1' } : { in: undefined, invert: undefined }),
        goto: String(PRIORITY.after),
        priority: String(PRIORITY.rest),
      }),
    ];
  },
  state: (f, status) => {
    const node = status.exit_node;
    if (node === null) {
      const meanwhile = f.killSwitch
        ? 'The internet is stopped for what goes through it.'
        : 'The internet goes out directly for now.';
      return { tone: 'wait', text: `Waiting for ${exitLabel(f)}. ${meanwhile}` };
    }
    const name = node.name ?? exitLabel(f);
    // Tailscale holds on to an exit node it can't use, kill switch or not
    if (node.gone)
      return {
        tone: 'problem',
        text:
          f.exitNode === AUTO
            ? 'Your tailnet has no exit node now, so nothing gets out this way.'
            : `${name} is no exit node in your tailnet any more, so nothing gets out this way. Choose another.`,
      };
    return node.online
      ? { tone: 'ok', text: `Going out through ${name}.` }
      : { tone: 'problem', text: `${name} is offline, so nothing gets out this way until it’s back.` };
  },
};
