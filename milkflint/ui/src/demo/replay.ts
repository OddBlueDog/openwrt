// Replays a recorded call's answers as time goes on. A call sampled several
// times answers with the sample for the time since the demo started, looping
// over the recording. Counters (numbers that only grew while recording: bytes,
// packets, uptime, the router's clock) are drawn between samples and carry
// on growing at the recorded rate from one loop to the next, so rates and
// charts move as on a router. Times are moved to now.
import type { Entry, Sample } from './recording';

/** How much a counter grew over the recording; null where a value isn't a counter. */
type Growth = number | null | Growth[] | { [key: string]: Growth };

const isObject = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === 'object' && !Array.isArray(v);

// What tells a list's items apart (a process's pid, a device's address, a
// lookup's name); an item with none of these is told by all its text.
const IDENTITY = ['pid', 'id', 'key', 'mac', 'addr', 'address', 'ip', 'ifname', 'name', 'device', 'src', 'dst'];

/**
 * True if a list's item at one place is the same item in every sample.
 * Lists sorted by a figure (the busiest, the last lookups, processes) move
 * their items along between samples: another item at the same place isn't
 * a counter that grew, and drawing between the two would make up figures.
 */
function sameItem(items: readonly Record<string, unknown>[]): boolean {
  const first = items[0];
  if (first === undefined) return true;
  let keys = IDENTITY.filter((k) => k in first);
  if (keys.length === 0) keys = Object.keys(first).filter((k) => typeof first[k] === 'string' || typeof first[k] === 'boolean');
  return items.every((x) => keys.every((k) => x[k] === first[k]));
}

function growthOf(values: readonly unknown[]): Growth {
  const first = values[0];
  if (typeof first === 'number') {
    const numbers = values.filter((v): v is number => typeof v === 'number');
    if (numbers.length !== values.length) return null;
    if (!numbers.every((v, i) => v >= (numbers[i - 1] ?? v))) return null;
    const grew = (numbers.at(-1) ?? first) - first;
    return grew > 0 ? grew : null;
  }
  if (Array.isArray(first)) {
    if (!values.every((v) => Array.isArray(v) && v.length === first.length)) return null;
    return first.map((_, i) => {
      const items = values.map((v) => (v as unknown[])[i]);
      return items.every(isObject) && !sameItem(items) ? null : growthOf(items);
    });
  }
  if (isObject(first)) {
    if (!values.every(isObject)) return null;
    return Object.fromEntries(Object.keys(first).map((k) => [k, growthOf(values.map((v) => v[k]))]));
  }
  return null;
}

// Epoch times in seconds or milliseconds (2017 to 2039); a byte count can fall
// in that range too, so not under a name that says it counts something.
const COUNTS = /bytes|packets|pkts|drops|rx|tx|count|total|octets|errors/i;
function shifted(v: number, key: string, shift: number): number {
  if (COUNTS.test(key)) return v;
  if (v >= 1.5e9 && v <= 2.2e9) return Number.isInteger(v) ? v + Math.round(shift) : v + shift;
  if (v >= 1.5e12 && v <= 2.2e12) return v + Math.round(shift * 1000);
  return v;
}

/**
 * `a` with its counters moved `f` of the way to `b`, plus `loops` times
 * their growth over a whole loop (`scale` times their recorded growth).
 */
function blend(a: unknown, b: unknown, f: number, g: Growth, loops: number, scale: number, shift: number, key: string): unknown {
  if (typeof a === 'number') {
    if (typeof g === 'number' && typeof b === 'number') {
      const v = a + (b - a) * f + loops * g * scale;
      return shifted(Number.isInteger(a) ? Math.round(v) : v, key, shift);
    }
    return shifted(a, key, shift);
  }
  if (Array.isArray(a)) {
    const gs = Array.isArray(g) ? g : [];
    const bs = Array.isArray(b) ? b : [];
    return a.map((v, i) => blend(v, bs[i], f, gs[i] ?? null, loops, scale, shift, key));
  }
  if (isObject(a)) {
    const gs = isObject(g) ? (g as Record<string, Growth>) : {};
    const bs = isObject(b) ? b : {};
    return Object.fromEntries(Object.entries(a).map(([k, v]) => [k, blend(v, bs[k], f, gs[k] ?? null, loops, scale, shift, k)]));
  }
  return a;
}

const growths = new WeakMap<Entry, { growth: Growth; data: unknown[] }>();

/** The answer `entry` gives `elapsed` ms into the demo, times moved by `shift` s. */
export function answerAt(entry: Entry, elapsed: number, shift: number): Sample['r'] {
  const { samples } = entry;
  const last = samples[samples.length - 1];
  const first = samples[0];
  if (first === undefined || last === undefined) return [4];
  // the times read as now: the recording's at this call's first sample, not at its start
  shift -= first.t / 1000;
  if ('error' in first.r || first.r[0] !== 0 || last.t <= first.t) {
    // one answer, so nothing in it grows: its times keep up with the clock instead
    const r = first.r;
    return Array.isArray(r) && r.length > 1 ? [r[0], blend(r[1], undefined, 0, null, 0, 0, shift + elapsed / 1000, '')] : r;
  }
  let known = growths.get(entry);
  if (known === undefined) {
    const data = samples.map((s) => (Array.isArray(s.r) ? s.r[1] : undefined));
    known = { growth: growthOf(data), data };
    growths.set(entry, known);
  }
  // the loop: the recording plus one step, so its end runs on into its start
  const recorded = last.t - first.t;
  const step = recorded / (samples.length - 1);
  const span = recorded + step;
  const loops = Math.floor(elapsed / span);
  const pos = elapsed - loops * span;
  let k = 0;
  while (k + 1 < samples.length && (samples[k + 1]?.t ?? Infinity) - first.t <= pos) k++;
  const at = (samples[k]?.t ?? 0) - first.t;
  // how far along to the next sample: by this gap's own length, as samples
  // came every 2 s on one page and minutes apart between pages
  const next = samples[k + 1];
  const gap = next === undefined ? step : next.t - first.t - at;
  const f = gap > 0 ? Math.min(1, (pos - at) / gap) : 1;
  const scale = span / recorded;
  const a = known.data[k];
  if (k + 1 < samples.length) return [0, blend(a, known.data[k + 1], f, known.growth, loops, scale, shift, '')];
  // between the last sample and the next loop's first: counters go on
  // growing at the recorded rate, everything else stays as last recorded
  return [0, blend(a, a, 0, known.growth, loops + (f * step) / span, scale, shift, '')];
}
