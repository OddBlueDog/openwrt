// Only leaf CAKEs contribute traffic. Keep one raw direction for the next
// subtraction, never a pipeline or per-child snapshots in chart history.
import type { CakeQdisc, CakeTin } from '@/lib/api/stats';
import type { Direction } from './cake';
import type { ClassIndex } from './priority-classes';
import { type Load, type Streak, nextLoad, nextStreak, quiet } from './priority-load';
import { counter, delta, intervalSeconds, windowOf } from './priority-samples';
import { queueNumber } from './surface';

const modes = { besteffort: 1, diffserv3: 3, diffserv4: 4, diffserv8: 8, precedence: 8 } as const;
export type QueueMode = keyof typeof modes;
export function queueMode(d: Direction): QueueMode | undefined {
  const mode = d.root.options?.diffserv;
  if (mode === undefined || !Object.hasOwn(modes, mode) || d.queues.length === 0) return undefined;
  const known = mode as QueueMode;
  if (
    d.root.kind === 'cake_mq' &&
    (d.root.handle?.endsWith(':') !== true || d.queues.some((q) => q.parent?.split(':')[0] !== d.root.handle?.slice(0, -1)))
  )
    return undefined;
  return d.queues.every((q) => q.options?.diffserv === known && q.tins?.length === modes[known]) ? known : undefined;
}

export interface ClassReading {
  arrived: number | undefined;
  rate: number | undefined;
  backlog: number | undefined;
  drops: number | undefined;
  marks: number | undefined;
  acks: number | undefined;
  avg: number | undefined;
  peak: number | undefined;
  avgQueue: number | undefined;
  peakQueue: number | undefined;
  waiting: boolean;
}
export interface QueueInterval {
  at: number;
  seconds: number;
  transmitted: number | undefined;
  rate: number | undefined;
  share: number | undefined;
  busy: boolean;
  classes: ClassReading[];
}
export interface Advisory {
  queue: number;
  tin: ClassIndex;
  seconds: number;
  background: boolean;
}
export interface QueueHistory {
  at: number;
  source: Direction;
  mode: QueueMode | undefined;
  limit: number | undefined;
  // Only the latest per-child figures are needed by Queues and processors.
  children: { rate: number | undefined; avg: number | undefined; backlog: number | undefined }[];
  load: Load;
  streaks: Map<string, Streak>;
  warnings: Advisory[];
  intervals: QueueInterval[];
  latest: QueueInterval | undefined;
}

function ordered(d: Direction): Direction {
  return { ...d, queues: [...d.queues].sort((a, b) => queueNumber(a) - queueNumber(b)) };
}
function sameQueues(now: Direction, before: Direction): boolean {
  if (
    now.dev !== before.dev ||
    now.root.kind !== before.root.kind ||
    now.root.handle !== before.root.handle ||
    now.root.options?.diffserv !== before.root.options?.diffserv ||
    now.queues.length === 0 ||
    now.queues.length !== before.queues.length
  )
    return false;
  const seen = new Set<number>();
  return now.queues.every((q, i) => {
    const old = before.queues[i];
    if (
      old === undefined ||
      q.parent !== old.parent ||
      q.handle !== old.handle ||
      q.options?.diffserv !== old.options?.diffserv ||
      q.tins?.length !== old.tins?.length
    )
      return false;
    if (now.root.kind === 'cake_mq') {
      const n = queueNumber(q);
      if (n === 0 || seen.has(n) || !/^[\da-f]+:[\da-f]+$/i.test(q.parent ?? '')) return false;
      seen.add(n);
    }
    return true;
  });
}

const sum = (a: number | undefined, b: number | undefined): number | undefined =>
  counter(a) && counter(b) && counter(a + b) ? a + b : undefined;
const bits = (bytes: number | undefined, seconds: number): number | undefined =>
  bytes === undefined ? undefined : (8 * bytes) / seconds;

function emptyClass(): ClassReading {
  return {
    arrived: 0,
    rate: undefined,
    backlog: 0,
    drops: 0,
    marks: 0,
    acks: 0,
    avg: undefined,
    peak: undefined,
    avgQueue: undefined,
    peakQueue: undefined,
    waiting: false,
  };
}

// Arrival counters can increase without a departure. A retained delay in
// that case is no evidence of a short wait.
function addTin(c: ClassReading, t: CakeTin, old: CakeTin, sent: number | undefined, queue: number) {
  const arrived = delta(t.sent_bytes, old.sent_bytes);
  const drops = delta(t.drops, old.drops);
  const acks = delta(t.ack_drops, old.ack_drops);
  c.arrived = sum(c.arrived, arrived);
  c.backlog = sum(c.backlog, t.backlog_bytes);
  c.drops = sum(c.drops, drops);
  c.acks = sum(c.acks, acks);
  c.marks = sum(c.marks, delta(t.ecn_mark, old.ecn_mark));
  const active = arrived !== undefined && arrived > 0;
  const packets = delta(t.sent_packets, old.sent_packets);
  const growth = delta(t.backlog_bytes, old.backlog_bytes) ?? 0;
  const stalled =
    active &&
    (sent === 0 || growth >= arrived || (packets !== undefined && packets > 0 && (drops ?? 0) + (acks ?? 0) >= packets));
  if (stalled || (!active && (t.backlog_bytes ?? 0) > 0)) c.waiting = true;
  const avg = active && !stalled && counter(t.avg_delay_us) ? t.avg_delay_us : undefined;
  const peak = active && !stalled && counter(t.peak_delay_us) ? t.peak_delay_us : undefined;
  if (avg !== undefined && avg > (c.avg ?? -1)) {
    c.avg = avg;
    c.avgQueue = queue;
  }
  if (peak !== undefined && peak > (c.peak ?? -1)) {
    c.peak = peak;
    c.peakQueue = queue;
  }
  return { active, avg, peak };
}

function transmission(q: CakeQdisc, before: CakeQdisc | undefined) {
  return delta(q.bytes, before?.bytes);
}

/** `varying`: the line's speed is moved as it goes, so a new limit doesn't end what's been recorded. */
export function recordQueues(
  previous: QueueHistory | undefined,
  at: number,
  direction: Direction,
  varying = false,
): QueueHistory {
  if (previous?.at === at) return previous;
  const source = ordered(direction);
  const mode = queueMode(source);
  const bandwidth = source.root.options?.bandwidth;
  const limit = typeof bandwidth === 'number' && counter(bandwidth) && bandwidth > 0 ? bandwidth * 8 : undefined;
  const start: QueueHistory = {
    at,
    source,
    mode,
    limit,
    children: [],
    load: quiet,
    streaks: new Map(),
    warnings: [],
    intervals: [],
    latest: undefined,
  };
  const seconds = previous && intervalSeconds(at, previous.at);
  if (previous === undefined || seconds === undefined || !sameQueues(source, previous.source) || mode !== previous.mode)
    return start;
  const sent = source.queues.map((q, i) => transmission(q, previous.source.queues[i]));
  const transmitted = sent.reduce(sum, 0);
  const rate = bits(transmitted, seconds);
  const stable = varying || limit === previous.limit;
  const share = rate !== undefined && stable && limit !== undefined ? rate / limit : undefined;
  const load = nextLoad(previous.load, share);
  const classes = Array.from({ length: mode === undefined ? 0 : modes[mode] }, emptyClass);
  // Publish these only after the final child has been checked. A reset
  // encountered late in the traversal invalidates the entire comparison.
  const streaks = new Map<string, Streak>();
  const warnings: Advisory[] = [];
  const children: QueueHistory['children'] = [];
  const missingAvg = new Set<number>();
  const missingPeak = new Set<number>();
  for (const [i, q] of source.queues.entries()) {
    const before = previous.source.queues[i];
    const n = queueNumber(q);
    if (counter(before?.bytes) && q.bytes !== undefined && sent[i] === undefined) return start;
    const child: QueueHistory['children'][number] = {
      rate: bits(sent[i], seconds),
      avg: undefined,
      backlog: classes.length > 0 ? 0 : undefined,
    };
    children.push(child);
    let background = false;
    for (const [j, c] of classes.entries()) {
      const t = q.tins?.[j];
      const old = before?.tins?.[j];
      if (!t || !old) return start;
      if (counter(old.sent_bytes) && t.sent_bytes !== undefined && (!counter(t.sent_bytes) || t.sent_bytes < old.sent_bytes))
        return start;
      const { avg, peak, active } = addTin(c, t, old, sent[i], n);
      child.backlog = sum(child.backlog, t.backlog_bytes);
      if (avg !== undefined) child.avg = Math.max(child.avg ?? 0, avg);
      if (active && avg === undefined) missingAvg.add(j);
      if (active && peak === undefined) missingPeak.add(j);
      if (j === 0) background = active || (t.backlog_bytes ?? 0) > 0;
      if (mode !== 'diffserv4' || (j !== 2 && j !== 3)) continue;
      const key = String(n) + '/' + String(j);
      const streak = nextStreak(previous.streaks.get(key), share, seconds, avg, t.target_us, background);
      if (!streak) continue;
      streaks.set(key, streak);
      if (streak.warning) warnings.push({ queue: n, tin: j, seconds: streak.seconds, background: streak.background });
    }
  }
  for (const [j, c] of classes.entries()) {
    c.rate = bits(c.arrived, seconds);
    if (c.rate === undefined || missingAvg.has(j)) c.avg = c.avgQueue = undefined;
    if (c.rate === undefined || missingPeak.has(j)) c.peak = c.peakQueue = undefined;
  }
  const latest = { at, seconds, transmitted, rate, share, busy: load.busy, classes };
  const rows = stable ? previous.intervals : [];
  // Once the third consecutive reading confirms the busy period, shade
  // from its beginning. Never let a new reading mutate a retained watch.
  const qualified = load.high === 3 ? rows.map((r, i) => (i >= rows.length - 2 ? { ...r, busy: true } : r)) : rows;
  return { ...start, children, streaks, warnings, load, latest, intervals: windowOf([...qualified, latest], at) };
}
