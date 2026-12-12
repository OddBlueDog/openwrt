// The router returns cumulative, named LAN packet and byte counters. Keep only the
// latest two minutes in this page. A reading is not an individual packet.
export const historySeconds = 120;
type Counts = Record<string, number>;
interface Interval {
  time: number;
  seconds: number;
  packets: Counts;
  bytes: Counts | undefined;
}
export interface MatchHistory {
  at: number;
  hits: Counts;
  bytes: Counts | undefined;
  intervals: Interval[];
}

export function recordMatches(previous: MatchHistory | undefined, at: number, hits: Counts, bytes?: Counts): MatchHistory {
  if (previous?.at === at) return previous;
  const start = { at, hits, bytes, intervals: [] };
  if (previous === undefined || at < previous.at) return start;
  const seconds = (at - previous.at) / 1000;
  const names = Object.keys(hits);
  // Counter names are assigned by position. Start afresh on reload or reset.
  if (names.length !== Object.keys(previous.hits).length) return start;
  const packets: Counts = {};
  const amounts: Counts | undefined = bytes === undefined ? undefined : {};
  if ((bytes === undefined) !== (previous.bytes === undefined)) return start;
  for (const key of names) {
    const before = previous.hits[key];
    const current = hits[key];
    if (before === undefined || current === undefined || current < before) return start;
    if (current > before) packets[key] = current - before;
    if (amounts !== undefined) {
      const b = bytes?.[key];
      const prev = previous.bytes?.[key];
      if (b === undefined || prev === undefined || b < prev) return start;
      if (b > prev) amounts[key] = b - prev;
    }
  }
  const time = at / 1000;
  const intervals = previous.intervals.filter((r) => r.time > time - historySeconds);
  // Focus changes and failed reads can leave a gap. Do not attribute a
  // hidden tab's traffic to the instant the user returned.
  if (seconds <= 5 && seconds >= 0.5 && names.length > 0) intervals.push({ time, seconds, packets, bytes: amounts });
  return { at, hits, bytes, intervals: intervals.slice(-60) };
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
  for (const interval of history.intervals) {
    let count = 0;
    for (const [key, value] of Object.entries(interval.packets)) {
      // A trust reset can be followed by a classification of the same packet.
      if (selected === 'all' ? key === 'ignored_client' : selected !== key) continue;
      count += value;
      recent.push({ time: interval.time, key, count: value });
    }
    points.push([interval.time, count / interval.seconds]);
    if (interval.bytes !== undefined) {
      const amount =
        selected === 'all'
          ? Object.entries(interval.bytes).reduce((a, [key, b]) => (key === 'ignored_client' ? a : a + b), 0)
          : (interval.bytes[selected] ?? 0);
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
