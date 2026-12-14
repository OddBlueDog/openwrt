// Interpretation of local CAKE observations. No packet latency, loss or
// attribution to a client can be inferred from these samples.
import { SHAPING_BUSY } from '../dashboard/model';
import type { ClassIndex } from './priority-classes';
import type { QueueInterval } from './priority-queues';

export interface Load {
  high: number;
  low: number;
  busy: boolean;
}
export const quiet: Load = { high: 0, low: 0, busy: false };

export function nextLoad(previous: Load, share: number | undefined): Load {
  if (share === undefined) return quiet;
  const high = share >= SHAPING_BUSY ? previous.high + 1 : 0;
  const low = share < 0.7 ? previous.low + 1 : 0;
  return { high, low, busy: high >= 3 || (previous.busy && low < 2) };
}

export interface Streak {
  high: number;
  recovered: number;
  seconds: number;
  warning: boolean;
  background: boolean;
  target: number;
}

// Count a run on this specific child. The first two qualifying readings
// are provisional until the direction crosses the busy threshold too.
export function nextStreak(
  previous: Streak | undefined,
  share: number | undefined,
  seconds: number,
  avg: number | undefined,
  target: number | undefined,
  background: boolean,
): Streak | undefined {
  if (share === undefined || avg === undefined || target === undefined || target <= 0) return undefined;
  const before = previous?.target === target ? previous : undefined;
  const high = share >= SHAPING_BUSY && avg > 2 * target;
  const recovered = avg <= target ? (before?.recovered ?? 0) + 1 : 0;
  if (!high && (before?.warning !== true || recovered >= 2)) return undefined;
  const count = high ? (before?.high ?? 0) + 1 : 0;
  return {
    high: count,
    recovered,
    target,
    warning: count >= 3 || before?.warning === true,
    seconds: (before?.seconds ?? 0) + (high ? seconds : 0),
    background: before?.background === true || (high && background),
  };
}

export function busySummary(
  intervals: readonly QueueInterval[],
  tin: ClassIndex,
): { count: number; duration: number; busy: number; stale: boolean; median: number | undefined; highest: number | undefined } {
  const waits: number[] = [];
  let duration = 0;
  let busy = 0;
  let stale = false;
  for (const row of intervals) {
    if (!row.busy || row.share === undefined || row.share < SHAPING_BUSY) continue;
    busy++;
    const sample = row.classes[tin];
    if (sample?.waiting === true) stale = true;
    if (sample?.avg === undefined || sample.waiting) continue;
    waits.push(sample.avg);
    duration += row.seconds;
  }
  waits.sort((a, b) => a - b);
  const n = waits.length;
  const enough = n >= 5 && duration >= 10 && !stale;
  const middle = Math.floor(n / 2);
  const median = ((waits[middle] ?? 0) + (waits[Math.floor((n - 1) / 2)] ?? 0)) / 2;
  return { count: n, duration, busy, stale, median: enough ? median : undefined, highest: enough ? waits.at(-1) : undefined };
}
