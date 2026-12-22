// What a block is. Each of the page's blocks is one file here: its words,
// its switch, what it adds to OpenWrt's config and what it says about how
// it's doing. The page draws whatever index.ts lists, and build.ts puts
// their sections together, so a new block is a new file and a line there.
import type { Values, Wanted } from '@/lib/api/owned';
import { listText } from '@/lib/format';
import type { HomeNetwork, TailscaleForm, TailscaleStatus } from '../model';

export type BrickId = 'share' | 'offer-exit' | 'serve-dns' | 'admin' | 'ssh' | 'reach' | 'names' | 'accept-routes' | 'use-exit';

/** The router a block is built on: its networks and the internet's zone. */
export interface Ground {
  networks: readonly HomeNetwork[];
  wanZone: string;
}

/** How a block that's on is doing, in a line. `wait`: something's left for the user to do elsewhere. */
export interface BrickState {
  tone: 'ok' | 'wait' | 'problem';
  text: string;
}

/** The settings that are switches: each block's own is one of them. */
type SwitchKey = { [K in keyof TailscaleForm]: TailscaleForm[K] extends boolean ? K : never }[keyof TailscaleForm];

export interface Brick {
  id: BrickId;
  /** `in`: lets the tailnet reach something here. `out`: lets something here reach the tailnet. */
  side: 'in' | 'out';
  title: string;
  description: string;
  /** the setting its switch turns */
  key: SwitchKey;
  /** more settings that change with the switch (a choice it needs, a block it can't stand beside) */
  turnedOn?: (form: TailscaleForm, ground: Ground) => Partial<TailscaleForm>;
  /** what it sets up while it's on, in a sentence or two */
  adds: (form: TailscaleForm, ground: Ground) => string;
  /** what stays closed while it's off, when that's worth saying */
  without?: string;
  /** its firewall and routing sections, while it's on */
  sections?: (form: TailscaleForm, ground: Ground) => Wanted[];
  /** what it changes in the tailnet's firewall zone */
  zone?: (form: TailscaleForm) => Values;
  /** how it's doing, from Tailscale's status, once the router is connected */
  state?: (form: TailscaleForm, status: TailscaleStatus, ground: Ground) => BrickState | undefined;
}

/** The form with a block's switch turned. */
export function turn(brick: Brick, on: boolean, form: TailscaleForm, ground: Ground): TailscaleForm {
  return { ...form, [brick.key]: on, ...(on ? brick.turnedOn?.(form, ground) : {}) };
}

// ---- what blocks write ----

/** Switched off elsewhere counts as changed, so `enabled` and `disabled` are among the values. */
export function firewall(type: string, name: string, values: Values): Wanted {
  return { config: 'firewall', type, name, values: { enabled: undefined, ...values } };
}

/** A routing rule for both families: netifd has a section type for each. */
export function routing(name: string, options: Values): Wanted[] {
  const values = { disabled: undefined, ...options };
  return [
    { config: 'network', type: 'rule', name, values },
    { config: 'network', type: 'rule6', name: `${name}6`, values },
  ];
}

/** The networks a list of names picks, in the page's order. */
export function chosen(names: readonly string[], ground: Ground): HomeNetwork[] {
  return ground.networks.filter((n) => names.includes(n.id));
}

/** The networks a list of names picks, and any ranges, as words: "Home network and Guests"; undefined for none. */
export function networkNames(names: readonly string[], ground: Ground, ranges: readonly string[] = []): string | undefined {
  const all = [...chosen(names, ground).map((n) => n.label), ...ranges];
  return all.length === 0 ? undefined : listText(all);
}

/** A list with its first network in it when it was empty: a block turned on starts with something chosen. */
export function orFirst(names: readonly string[], ground: Ground): string[] {
  const first = ground.networks[0]?.id;
  return names.length > 0 || first === undefined ? [...names] : [first];
}
