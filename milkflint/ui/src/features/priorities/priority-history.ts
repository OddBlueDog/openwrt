// The router returns cumulative, named LAN packet and byte counters. Keep only the
// latest five minutes in this page. A reading is not an individual packet.
import { counter, delta, historySeconds, intervalSeconds, windowOf } from '../sqm/priority-samples';
export { historySeconds } from '../sqm/priority-samples';
type Counts = Record<string, number>;
export interface MatchInterval {
  at: number;
  time: number;
  seconds: number;
  packets: Counts;
  bytes: Counts | undefined;
}
export interface MatchHistory {
  at: number;
  hits: Counts;
  bytes: Counts | undefined;
  intervals: MatchInterval[];
  seen: Counts;
  latest: MatchInterval | undefined;
}

export function recordMatches(previous: MatchHistory | undefined, at: number, hits: Counts, bytes?: Counts): MatchHistory {
  if (previous?.at === at) return previous;
  const start: MatchHistory = { at, hits, bytes, intervals: [], seen: {}, latest: undefined };
  if (previous === undefined || at < previous.at) return start;
  const seconds = intervalSeconds(at, previous.at);
  const names = Object.keys(hits);
  if (names.length === 0 || names.length !== Object.keys(previous.hits).length) return start;
  const packets: Counts = {};
  const amounts: Counts | undefined = bytes === undefined ? undefined : {};
  for (const key of names) {
    const change = delta(hits[key], previous.hits[key]);
    if (change === undefined) return start;
    if (change > 0) packets[key] = change;
    const amount = delta(bytes?.[key], previous.bytes?.[key]);
    if (amount !== undefined && amounts !== undefined) amounts[key] = amount;
    const last = change > 0 && seconds !== undefined ? at : previous.seen[key];
    if (last !== undefined && at - last < 1000 * historySeconds) start.seen[key] = last;
  }
  if (seconds !== undefined) start.latest = { at, time: at / 1000, seconds, packets, bytes: amounts };
  start.intervals = windowOf(start.latest === undefined ? previous.intervals : [...previous.intervals, start.latest], at);
  return start;
}

export function ruleActivity(history: MatchHistory, index: number): RuleActivity | undefined {
  const key = 'rule_' + String(index);
  const hits = history.hits[key];
  const bytes = history.bytes?.[key];
  if (!counter(hits)) return undefined;
  const last = history.seen[key];
  const row = history.latest;
  return {
    hits,
    bytes: counter(bytes) ? bytes : undefined,
    rate: row === undefined ? undefined : (row.packets[key] ?? 0) / row.seconds,
    age: last === undefined ? undefined : (history.at - last) / 1000,
  };
}
export interface RuleActivity {
  hits: number;
  bytes: number | undefined;
  rate: number | undefined;
  age: number | undefined;
}

interface Activity {
  recent: { time: number; key: string; count: number }[];
  points: [number, number][];
  rate: number | undefined;
  bandwidth: [number, number][];
  bps: number | undefined;
  end: number;
}

export function matchActivity(history: MatchHistory, selected: string): Activity {
  const recent: Activity['recent'] = [];
  const points: [number, number][] = [];
  const bandwidth: [number, number][] = [];
  const keys = Object.keys(history.hits).filter((key) => (selected === 'all' ? key !== 'ignored_client' : key === selected));
  for (const interval of history.intervals) {
    if (keys.length === 0) break;
    let count = 0;
    for (const [key, value] of Object.entries(interval.packets)) {
      // A trust reset can be followed by a classification of the same packet.
      if (selected === 'all' ? key === 'ignored_client' : selected !== key) continue;
      count += value;
      recent.push({ time: interval.time, key, count: value });
    }
    points.push([interval.time, count / interval.seconds]);
    const amounts = interval.bytes;
    if (amounts !== undefined && keys.every((k) => amounts[k] !== undefined)) {
      const amount = keys.reduce((a, key) => a + (amounts[key] ?? 0), 0);
      bandwidth.push([interval.time, (8 * amount) / interval.seconds]);
    }
  }
  const end = history.at / 1000;
  const last = points.at(-1);
  const rate = last?.[0] === end ? last[1] : undefined;
  const latest = bandwidth.at(-1);
  const bps = latest?.[0] === end ? latest[1] : undefined;
  return { points, recent: recent.slice(-30).reverse(), rate, end, bandwidth, bps };
}
