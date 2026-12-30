import { tx } from '@/i18n/core';
// What was set up for Tailscale outside this page: a firewall zone made in
// LuCI or a terminal, say. fw4 would put such a zone's rules before the
// page's own, so the tailnet would get in where the page says it can't:
// connecting takes it away, and the first card says so beforehand.
import { bool, type Change, list, type Section, str } from '@/lib/api/uci';
import { listText } from '@/lib/format';
import { DEVICE, isTailscaleSection, TAILSCALE } from './sections';

type Present = Record<'firewall' | 'network', readonly Section[]>;

/** Whether a device's name, or a name ending in + as fw4 takes it, is Tailscale's. */
const isDevice = (name: string): boolean => name === DEVICE || (name.endsWith('+') && DEVICE.startsWith(name.slice(0, -1)));

const isZone = (s: Section): boolean => s['.type'] === 'zone' && bool(s, 'enabled', true) && !isTailscaleSection(s['.name']);

/** The interfaces someone made on Tailscale's device: zones name these too. */
function interfaces(network: readonly Section[]): string[] {
  return network.filter((s) => s['.type'] === 'interface' && list(s, 'device').some(isDevice)).map((s) => s['.name']);
}

/** The other sections that say what the zones named may do. */
function naming(firewall: readonly Section[], zones: readonly string[]): Section[] {
  const names = (s: Section, option: string): boolean => zones.includes(str(s, option) ?? '');
  return firewall.filter(
    (s) => s['.type'] !== 'zone' && !isTailscaleSection(s['.name']) && (names(s, 'src') || names(s, 'dest')),
  );
}

export interface ByHand {
  /** zones for Tailscale alone, and what names them: these go */
  zones: Section[];
  rules: Section[];
  /** zones it shares with other networks: it's taken out of them */
  shared: { zone: Section; left: Record<'device' | 'network', string[]> }[];
}

/**
 * The firewall sections for Tailscale that aren't this page's. `first`: the
 * page is about to take over, so rules on a zone called tailscale go as
 * well. Later they're the user's additions to the page's own zone.
 */
export function madeByHand(present: Present, first: boolean): ByHand {
  const nets = interfaces(present.network);
  const zones: Section[] = [];
  const shared: ByHand['shared'] = [];
  for (const zone of present.firewall.filter(isZone)) {
    const left = {
      device: list(zone, 'device').filter((d) => !isDevice(d)),
      network: list(zone, 'network').filter((n) => !nets.includes(n)),
    };
    const some = left.device.length + left.network.length;
    const covers = some < list(zone, 'device').length + list(zone, 'network').length;
    if (str(zone, 'name') === TAILSCALE || (covers && some === 0)) zones.push(zone);
    else if (covers) shared.push({ zone, left });
  }
  const gone = zones.map((z) => str(z, 'name') ?? '').filter((n) => n !== '' && n !== TAILSCALE);
  return { zones, rules: naming(present.firewall, first ? [...gone, TAILSCALE] : gone), shared };
}

/** The changes that leave the page's own zone the only one Tailscale is in. */
export function clearByHand({ zones, rules, shared }: ByHand): Change[] {
  return [
    ...[...zones, ...rules].map((s): Change => ({ op: 'delete', config: 'firewall', section: s['.name'] })),
    ...shared.flatMap(({ zone, left }) =>
      (['device', 'network'] as const).flatMap((option): Change[] => {
        if (left[option].length === list(zone, option).length) return [];
        const section = zone['.name'];
        return left[option].length === 0
          ? [{ op: 'unset', config: 'firewall', section, options: [option] }]
          : [{ op: 'set', config: 'firewall', section, values: { [option]: left[option] } }];
      }),
    ),
  ];
}

const called = (s: Section): string => {
  const name = str(s, 'name');
  if (name !== undefined) return `“${name}”`;
  return s['.type'] === 'forwarding'
    ? tx('tailscale', 'byHand.forwarding', { source: str(s, 'src') ?? '?', target: str(s, 'dest') ?? '?' })
    : tx('tailscale', 'byHand.aWithoutAName', { value: s['.type'] });
};

/** What connecting does to them, a sentence each: none when there's nothing. */
export function byHandText({ zones, rules, shared }: ByHand): string[] {
  const out: string[] = [];
  if (zones.length > 0) {
    const what = tx('tailscale', 'byHand.theFirewallZone', { value: listText(zones.map(called)) });
    out.push(
      rules.length === 0
        ? tx('tailscale', 'byHand.connectingRemovesMadeForTailscaleBefore', { what })
        : tx('tailscale', 'byHand.connectingRemovesMadeForTailscaleBeforeAnd', { what, value: listText(rules.map(called)) }),
    );
  } else if (rules.length > 0)
    out.push(tx('tailscale', 'byHand.connectingRemovesTheFirewallsEarlierRulesFor', { value: listText(rules.map(called)) }));
  if (shared.length > 0)
    out.push(
      tx('tailscale', 'byHand.connectingTakesTailscaleOutOfTheFirewall', { value: listText(shared.map((s) => called(s.zone))) }),
    );
  return out;
}

/** What else lets something through the page's zone, or keeps it out: added in LuCI or on the Firewall page. */
export function addedSince(present: Present): string[] {
  return naming(present.firewall, [TAILSCALE])
    .filter((s) => bool(s, 'enabled', true))
    .map(called);
}
