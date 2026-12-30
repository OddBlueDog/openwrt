// A line whose speed varies (cellular, satellite, cable at busy times): the
// daemon milkflint-autorate moves Smart Queue's limits between a minimum and a
// maximum, following the delay it measures. The queue's own speeds are then
// the typical ones, and these options of the queue's say the rest
// (rust/crates/milkflint-network/src/autorate).
import { z } from 'zod';
import { tx } from '@/i18n/core';
import { type Change, list, type Section, str } from '@/lib/api/uci';
import { addressListError, isIpv4, writeWithoutZeros } from '@/lib/schemas';

export const varyingFields = {
  speedMode: z.custom<'fixed' | 'varying'>(),
  downloadMinMbit: z.string(),
  downloadMaxMbit: z.string(),
  uploadMinMbit: z.string(),
  uploadMaxMbit: z.string(),
  /** the added delay that counts as the line being full, ms */
  delayMs: z.string(),
  /** the servers the delay is measured to, separated by spaces; '' the daemon's own */
  reflectors: z.string(),
};

export type VaryingForm = z.infer<z.ZodObject<typeof varyingFields>>;

/** A direction of a form that varies: its typical speed's field, and its limits'. */
export const VARYING_DIRECTIONS = [
  { typical: 'downloadMbit', min: 'downloadMinMbit', max: 'downloadMaxMbit', option: 'download' },
  { typical: 'uploadMbit', min: 'uploadMinMbit', max: 'uploadMaxMbit', option: 'upload' },
] as const;

/** The daemon's own threshold, and the choices around it. */
export const SENSITIVITIES = [
  {
    ms: '10',
    get label(): string {
      return tx('sqm', 'varying.latencyFirst');
    },
  },
  {
    ms: '15',
    get label(): string {
      return tx('sqm', 'varying.balanced');
    },
  },
  {
    ms: '25',
    get label(): string {
      return tx('sqm', 'varying.speedFirst');
    },
  },
];
export const DEFAULT_DELAY_MS = '15';

/** The most servers the daemon takes, and the fewest that can ever agree. */
const MOST_REFLECTORS = 16;
const FEWEST_REFLECTORS = 2;

const mbit = (kbit: string | undefined): string => (kbit === undefined ? '' : String(Number(kbit) / 1000));
const kbit = (text: string): number => Math.round(Number(text) * 1000);
const addresses = (text: string): string[] => text.split(/[\s,]+/).filter((a) => a !== '');

export function varyingOf(queue: Section | undefined): VaryingForm {
  return {
    speedMode: str(queue, 'autorate') === '1' ? 'varying' : 'fixed',
    downloadMinMbit: mbit(str(queue, 'autorate_download_min')),
    downloadMaxMbit: mbit(str(queue, 'autorate_download_max')),
    uploadMinMbit: mbit(str(queue, 'autorate_upload_min')),
    uploadMaxMbit: mbit(str(queue, 'autorate_upload_max')),
    delayMs: str(queue, 'autorate_delay') ?? DEFAULT_DELAY_MS,
    reflectors: list(queue, 'autorate_reflector').join(' '),
  };
}

export type VaryingErrors = Partial<Record<Exclude<keyof VaryingForm, 'speedMode'>, string>>;

/** A limit's problem against the typical speed it goes with (kbit/s); `floor` says which limit it is. */
function limitError(text: string, typical: number, floor: boolean): string | undefined {
  const value = kbit(text);
  if (!Number.isFinite(value) || value <= 0) return tx('sqm', 'speed.error.missing');
  if (value > 10_000_000) return tx('sqm', 'speed.error.tooFast');
  // without a typical speed there's nothing to compare with; it has its own error
  if (!(typical > 0)) return undefined;
  if (floor) return value > typical ? tx('sqm', 'varying.error.aboveTypical') : undefined;
  return value < typical ? tx('sqm', 'varying.error.belowTypical') : undefined;
}

function reflectorsError(text: string): string | undefined {
  const all = addresses(text);
  if (all.length === 0) return undefined;
  const wrong = addressListError(all, isIpv4, tx('sqm', 'varying.error.notAnAddress'));
  if (wrong !== undefined) return wrong;
  const different = new Set(all).size;
  if (different < FEWEST_REFLECTORS) return tx('sqm', 'varying.error.tooFewServers');
  return different > MOST_REFLECTORS ? tx('sqm', 'varying.error.tooManyServers', { most: MOST_REFLECTORS }) : undefined;
}

/**
 * The varying settings' problems: none for a fixed speed, or for a draft
 * that leaves them as saved while Smart Queue is off.
 */
export function varyingErrors(
  f: VaryingForm & { enabled: boolean; downloadMbit: string; uploadMbit: string },
  was: VaryingForm,
): VaryingErrors {
  const e: VaryingErrors = {};
  if (f.speedMode !== 'varying') return e;
  const changed = (Object.keys(varyingFields) as (keyof VaryingForm)[]).some((key) => f[key] !== was[key]);
  if (!f.enabled && !changed) return e;
  for (const d of VARYING_DIRECTIONS) {
    // a queue written by hand may vary in one direction alone, and stays so
    const fixed = (v: VaryingForm): boolean => v[d.min] === '' && v[d.max] === '';
    if (was.speedMode === 'varying' && fixed(was) && fixed(f)) continue;
    const typical = kbit(f[d.typical]);
    for (const [key, floor] of [
      [d.min, true],
      [d.max, false],
    ] as const) {
      const error = limitError(f[key], typical, floor);
      if (error !== undefined) e[key] = error;
    }
  }
  const delay = Number(f.delayMs);
  if (/^0\d/.test(f.delayMs)) e.delayMs = writeWithoutZeros(String(delay));
  else if (!Number.isInteger(delay) || delay < 1 || delay > 1000) e.delayMs = tx('sqm', 'varying.error.delay');
  const reflectors = reflectorsError(f.reflectors);
  if (reflectors !== undefined) e.reflectors = reflectors;
  return e;
}

/**
 * What a save writes for the queue named `section`: only what changed, and
 * all of it as a line starts varying. A fixed speed keeps the limits for next
 * time and only says it's fixed.
 */
export function varyingChanges(f: VaryingForm, was: VaryingForm, section: string, isNew: boolean): Change[] {
  const set = (values: Record<string, string | string[]>): Change => ({ op: 'set', config: 'sqm', section, values });
  if (f.speedMode !== 'varying') return !isNew && was.speedMode === 'varying' ? [set({ autorate: '0' })] : [];
  const starting = isNew || was.speedMode !== 'varying';
  const changed = (key: keyof VaryingForm): boolean => starting || f[key] !== was[key];
  const values: Record<string, string | string[]> = {};
  if (starting) values['autorate'] = '1';
  for (const d of VARYING_DIRECTIONS) {
    if (changed(d.min)) values[`autorate_${d.option}_min`] = String(kbit(f[d.min]));
    if (changed(d.max)) values[`autorate_${d.option}_max`] = String(kbit(f[d.max]));
  }
  if (changed('delayMs')) values['autorate_delay'] = f.delayMs;
  const reflectors = [...new Set(addresses(f.reflectors))];
  if (changed('reflectors') && reflectors.length > 0) values['autorate_reflector'] = reflectors;
  const changes = Object.keys(values).length > 0 ? [set(values)] : [];
  if (reflectors.length === 0 && !isNew && was.reflectors !== '' && changed('reflectors'))
    changes.push({ op: 'unset', config: 'sqm', section, options: ['autorate_reflector'] });
  return changes;
}
