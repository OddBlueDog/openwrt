// The ones with filtering of their own, and the networks that can have it:
// for the page's card of them, the lists' "also on for", "Check a name" and
// the last lookups.
import { tx } from '@/i18n/core';
import { reconcile, type Wanted } from '@/lib/api/owned';
import type { Change, Section } from '@/lib/api/uci';
import { newPersonId, parsePeople, personChanges, whoName } from '../device-control/model';
import { type AppBlock, appTargets, blockSections, ownedBlocks } from '../device-control/limits-model';
import type { FirewallConfig } from '../firewall/model';
import { extraLabels, networkLabel } from '../networks';
import { type Choice, choiceOf, choiceValues, chosen, NO_CHOICE, networkSection, parseNetworkChoices } from './choice';

/** What the router has of the household: its home networks and its devices. */
export interface Household {
  /** logical interface names */
  networks: string[];
  devices: { mac: string; name: string | undefined }[];
  /** what a save of Device control's starts from; absent until read */
  firewall?: { cfg: FirewallConfig; sections: Section[] };
}

export interface Who {
  /** its milkflint section: what a check and a lookup call it */
  id: string;
  name: string;
  choice: Choice;
  /** its devices; a network has none */
  macs: string[];
}

export const networkName = (network: string, milkflint: readonly Section[]): string =>
  tx('dnsfilter', 'who.network', { network: networkLabel(network, extraLabels(milkflint)) });

/** Every Device control group and device, then every network with a choice. */
export function everyone(milkflint: readonly Section[], devices: Household['devices']): Who[] {
  const names = new Map(devices.map((d) => [d.mac, d.name]));
  const people = parsePeople(milkflint).map((p) => ({
    id: p.id,
    name: whoName(p, (mac) => names.get(mac)),
    choice: choiceOf(p),
    macs: p.devices,
  }));
  const networks = parseNetworkChoices(milkflint).map((n) => ({
    id: n.section,
    name: networkName(n.network, milkflint),
    choice: choiceOf(n),
    macs: [],
  }));
  return [...people, ...networks];
}

/**
 * The names of those whose apps stop being blocked with the filter off: they
 * have app blocks saved, or some set for a while from their card (`now`).
 */
export function appsBlockedFor(milkflint: readonly Section[], now: readonly string[], devices: Household['devices']): string[] {
  const names = new Map(everyone(milkflint, devices).map((w) => [w.id, w.name]));
  // a network with app blocks alone has no section of its own
  const network = (target: string): string | undefined =>
    target.startsWith('net_') ? networkName(target.slice('net_'.length), milkflint) : undefined;
  return [...new Set([...appTargets(milkflint), ...now])].flatMap((target) => names.get(target) ?? network(target) ?? []);
}

/** The devices in no group, which a check can be made as too. */
export function ungrouped(who: readonly Who[], devices: Household['devices']): Household['devices'] {
  const grouped = new Set(who.flatMap((w) => w.macs));
  return devices.filter((d) => !grouped.has(d.mac));
}

/** Each list someone has on top of everyone's, with who has it. */
export function alsoOnFor(who: readonly Who[]): Map<string, string[]> {
  const out = new Map<string, string[]>();
  for (const w of who) {
    if (w.choice.filtering === 'off') continue;
    for (const list of w.choice.lists) out.set(list, [...(out.get(list) ?? []), w.name]);
  }
  return out;
}

/**
 * The changes that leave a device in no group only the security lists: it
 * becomes one of Device control's devices, with nothing else set.
 */
export function skipAdsChanges(
  mac: string,
  { cfg, sections: firewall }: NonNullable<Household['firewall']>,
  devices: Household['devices'],
  milkflint: readonly Section[],
): Change[] {
  const taken = new Set([...firewall, ...milkflint].map((s) => s['.name']));
  const form = {
    ...NO_CHOICE,
    lists: [],
    filtering: 'security' as const,
    name: undefined,
    devices: [mac],
    windows: [],
    always: false,
    guest: false,
  };
  const deviceName = (m: string): string | undefined => devices.find((d) => d.mac === m)?.name;
  return personChanges(newPersonId(taken), form, { cfg, firewall, milkflint, deviceName });
}

/** The section a network's choice is in, and what its app blocks name it by. */
export function networkTarget(network: string, milkflint: readonly Section[]): string {
  return parseNetworkChoices(milkflint).find((n) => n.network === network)?.section ?? networkSection(network);
}

/**
 * The changes that give everyone on `network` this choice (no section when
 * it's the default) and, when given, these app blocks in place of those saved.
 */
export function networkChanges(
  network: string,
  choice: Choice,
  milkflint: readonly Section[],
  blocks?: readonly AppBlock[],
): Change[] {
  const name = networkTarget(network, milkflint);
  const wanted: Wanted[] = chosen(choice)
    ? [{ config: 'milkflint', type: 'dnsfilter_network', name, values: { network, ...choiceValues(choice) } }]
    : [];
  const apps = blocks === undefined ? [] : blockSections(milkflint, name, blocks);
  const owned = blocks === undefined ? [] : ownedBlocks(milkflint, name);
  return reconcile([...wanted, ...apps], [{ config: 'milkflint', name }, ...owned], { milkflint });
}
