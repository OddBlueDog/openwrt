import { tx } from '@/i18n/core';
// The page's settings as milkflint.priorities has them, read as the worker
// reads them (rust/crates/milkflint-network/src/priorities/policy.rs).
import { z } from 'zod';
import { bool, type Section, str } from '@/lib/api/uci';
import { prioritiesOn } from '../sqm/managed';
import type { MultiQueue } from '../sqm/multi-queue';
import { maxRuleBytes, presetSchema, rule } from './priority-presets';
import { deviceKey, isSourceAddress } from './priority-devices';

export const modes = ['off', 'observe', 'background'] as const;
export const priorityFields = {
  automatic: z.boolean(),
  custom: z.boolean(),
  p2p: z.enum(modes),
  downloads: z.enum(modes),
  /** what makes peers on one local port a swarm: how many, and how fast together (Mbit/s, one way) */
  p2pPeers: z.string(),
  p2pMinMbit: z.string(),
  rules: z.array(rule),
  presets: z.array(presetSchema),
  trustDevices: z.boolean(),
  trustExceptions: z.array(z.string()),
  watchPriority: z.boolean(),
  /** the line's download speed (Mbit/s) that large downloads are judged against without Smart Queue's; '' none */
  lineMbit: z.string(),
  /** put Smart Queue's recommended options back when saving */
  repair: z.boolean(),
  /** Smart Queue's multi-queue, which this page can turn off for Background's sake (../sqm/multi-queue.ts) */
  multiQueue: z.custom<MultiQueue>(),
  /** turn hardware offloading off when saving: its connections skip every rule */
  offloadOff: z.boolean(),
};
export type PriorityForm = z.infer<z.ZodObject<typeof priorityFields>>;
/** The fields that are only for a save: what's saved doesn't set them. */
type SaveOnly = 'repair' | 'multiQueue' | 'offloadOff';

function readJson<T>(value: string | undefined, schema: z.ZodType<T>, maxBytes?: number): T | undefined {
  if (value === undefined) return undefined;
  // The worker checks the stored UTF-8 bytes, before JSON parsing.
  if (maxBytes !== undefined && (value.length > maxBytes || new TextEncoder().encode(value).length > maxBytes)) return undefined;
  try {
    return schema.safeParse(JSON.parse(value)).data;
  } catch {
    return undefined;
  }
}
const mode = z.enum(modes);
const defaultMode = 'background';

/**
 * A swarm's size and pace as the worker reads them (milkflint.priorities'
 * p2p_min_peers and p2p_min_kbit), with its defaults and limits.
 */
export const SWARM = {
  peers: { option: 'p2p_min_peers', usual: 10, min: 3, max: 100 },
  kbit: { option: 'p2p_min_kbit', usual: 2000, min: 100, max: 1_000_000 },
} as const;

/** The peers box as a count, or undefined when it isn't a whole number in range. */
export function swarmPeers(text: string): number | undefined {
  if (!/^\d{1,3}$/.test(text)) return undefined;
  const n = Number(text);
  return n >= SWARM.peers.min && n <= SWARM.peers.max ? n : undefined;
}

/** The Mbit/s box in kbit/s, or undefined when it isn't a number in range (to 0.1 Mbit/s). */
export function swarmKbit(text: string): number | undefined {
  if (!/^\d{1,4}(\.\d{1,3})?$/.test(text)) return undefined;
  const kbit = Math.round(Number(text) * 1000);
  return kbit >= SWARM.kbit.min && kbit <= SWARM.kbit.max ? kbit : undefined;
}

/** milkflint.priorities' line speed, in kbit/s */
export const LINE_DOWN = 'line_down';
const MOST_KBIT = 10_000_000;

/** The line speed box in kbit/s, or undefined when it isn't a speed. */
export function lineKbit(text: string): number | undefined {
  if (!/^\d{1,5}(\.\d{1,3})?$/.test(text)) return undefined;
  const kbit = Math.round(Number(text) * 1000);
  return kbit >= 1 && kbit <= MOST_KBIT ? kbit : undefined;
}

/** A saved whole number of an option, as text: its usual value when unset, undefined when it isn't one in range. */
function savedWhole(s: Section | undefined, of: (typeof SWARM)[keyof typeof SWARM]): number | undefined {
  const text = s?.[of.option];
  if (text === undefined) return of.usual;
  if (typeof text !== 'string' || !/^\d{1,7}$/.test(text)) return undefined;
  const n = Number(text);
  return n >= of.min && n <= of.max ? n : undefined;
}

export function trustProblem(values: string[]): string | undefined {
  if (values.length > 64) return tx('priorities', 'priorities.chooseUpTo64Exceptions');
  if (values.some((s) => s.includes('/') || !isSourceAddress(s)))
    return tx('priorities', 'priorities.chooseIndividualIPOrMACAddressesFor');
  if (new Set(values.map(deviceKey)).size !== values.length) return tx('priorities', 'priorities.removeDuplicateTrustExceptions');
  return undefined;
}

export function prioritiesOf(milk: Section[] | undefined): {
  fields: Omit<PriorityForm, SaveOnly>;
  invalid: { automatic: boolean; custom: boolean; shared: boolean };
} {
  const s = milk?.find((x) => x['.name'] === 'priorities');
  const line = str(s, LINE_DOWN);
  const rules = readJson(s?.['rules'] === undefined ? '[]' : str(s, 'rules'), z.array(rule), maxRuleBytes);
  const presets = readJson(s?.['presets'] === undefined ? '[]' : str(s, 'presets'), z.array(presetSchema));
  const exceptions = readJson(
    s?.['trust_exceptions'] === undefined ? '[]' : str(s, 'trust_exceptions'),
    z.array(z.string()),
    4096,
  );
  return {
    fields: {
      ...prioritiesOn(milk),
      p2p: mode.safeParse(str(s, 'p2p')).data ?? defaultMode,
      downloads: mode.safeParse(str(s, 'downloads')).data ?? defaultMode,
      p2pPeers: String(savedWhole(s, SWARM.peers) ?? SWARM.peers.usual),
      p2pMinMbit: String((savedWhole(s, SWARM.kbit) ?? SWARM.kbit.usual) / 1000),
      rules: rules ?? [],
      presets: presets ?? [],
      trustDevices: bool(s, 'trust_devices', true),
      trustExceptions: exceptions ?? [],
      watchPriority: bool(s, 'watch_priority', true),
      // one that isn't a speed stays as it is, for the box to say so
      lineMbit: line === undefined ? '' : /^\d{1,8}$/.test(line) ? String(Number(line) / 1000) : line,
    },
    invalid: {
      custom: presets === undefined || rules === undefined,
      // Match the worker's scalar options. Only omission permits a default.
      shared:
        exceptions === undefined ||
        ['enabled', 'automatic', 'custom', 'trust_devices', 'watch_priority'].some(
          (k) => s?.[k] !== undefined && s[k] !== '0' && s[k] !== '1',
        ),
      automatic:
        ['p2p', 'downloads'].some((k) => !mode.safeParse(s?.[k] ?? defaultMode).success) ||
        savedWhole(s, SWARM.peers) === undefined ||
        savedWhole(s, SWARM.kbit) === undefined,
    },
  };
}
