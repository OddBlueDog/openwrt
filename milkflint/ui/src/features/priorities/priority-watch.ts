// A watch is a bounded view of the two existing histories. No router calls,
// wall-clock ticks, or resets. Freeze the last good figures on interruption.
import { classNames, directions, type ClassIndex, type Side } from '../sqm/priority-classes';
import type { Restoration } from './priority-diagnostics';
import type { MatchHistory } from './priority-history';
import { busySummary } from '../sqm/priority-load';
import type { QueueHistory } from '../sqm/priority-queues';
import type { PriorityReadings } from './priority-readings';
import { counter, maxGap } from '../sqm/priority-samples';
import { duration, performanceText, rateText, utilisation } from '../sqm/priority-figures';
import { formatBytes, formatNumber } from '@/lib/format';
import { delayMs } from '../sqm/cake';
import type { PriorityRule } from './priority-presets';
import { priorityMap } from './priority-match';

const watchMs = 30_000;
interface Coverage {
  start: number;
  end: number;
  seconds: number;
  samples: number;
}

function coverage(rows: readonly { at: number; seconds: number }[]): Coverage | undefined {
  const first = rows[0],
    last = rows.at(-1);
  if (!first || !last) return undefined;
  return {
    start: first.at - 1000 * first.seconds,
    end: last.at,
    seconds: rows.reduce((sum, r) => sum + r.seconds, 0),
    samples: rows.length,
  };
}
function matched(history: MatchHistory | undefined, key: string, since: number) {
  if (!history || !counter(history.hits[key])) return undefined;
  const rows = history.intervals.filter((r) => r.at > since);
  const span = coverage(rows);
  if (!span) return undefined;
  let packets = 0;
  let bytes: number | undefined = 0;
  let seen: number | undefined;
  for (const r of rows) {
    packets += r.packets[key] ?? 0;
    if ((r.packets[key] ?? 0) > 0) seen = r.at;
    const amount = r.bytes?.[key];
    bytes = bytes === undefined || amount === undefined ? undefined : bytes + amount;
  }
  return { ...span, packets, bytes, seen };
}
function measured(line: QueueHistory | undefined, tin: ClassIndex, since: number) {
  if (!line) return undefined;
  const rows = line.intervals.filter((r) => r.at > since);
  const span = coverage(rows);
  if (!span) return undefined;
  const complete = line.mode === 'diffserv4' && rows.every((r) => r.classes[tin]?.arrived !== undefined);
  const rate = complete ? (rows.reduce((n, r) => n + (r.classes[tin]?.arrived ?? 0), 0) * 8) / span.seconds : undefined;
  const use = rows.every((r) => r.share !== undefined)
    ? rows.reduce((n, r) => n + (r.share ?? 0) * r.seconds, 0) / span.seconds
    : undefined;
  const waits = complete ? rows.flatMap((r) => r.classes[tin]?.avg ?? []) : [];
  const waiting = complete && rows.some((r) => r.classes[tin]?.waiting === true);
  return {
    ...span,
    rate,
    use,
    mode: line.mode,
    limit: line.limit,
    queues: line.source.queues.length,
    waiting,
    wait: waits.length > 0 && !waiting ? Math.max(...waits) : undefined,
    busy: busySummary(complete ? rows : [], tin),
  };
}
export function evidence(
  readings: PriorityReadings,
  index: number,
  tin: ClassIndex,
  lanStart = -Infinity,
  queueStart = -Infinity,
): Evidence {
  const matches = matched(readings.lan.history, 'rule_' + String(index), lanStart);
  const { lines, enabled } = readings.queues;
  const Download = enabled.Download ? measured(lines.Download, tin, queueStart) : undefined;
  const Upload = enabled.Upload ? measured(lines.Upload, tin, queueStart) : undefined;
  const spans = [matches, Download, Upload].flatMap((s) => (s ? [s] : []));
  const overlap =
    spans.length > 1
      ? Math.max(0, Math.min(...spans.map((s) => s.end)) - Math.max(...spans.map((s) => s.start))) / 1000
      : undefined;
  return { matches, Download, Upload, overlap };
}
export interface Evidence {
  matches: ReturnType<typeof matched>;
  Download: ReturnType<typeof measured>;
  Upload: ReturnType<typeof measured>;
  overlap: number | undefined;
}
export interface Watch {
  phase: 'Watching' | 'Complete' | 'Interrupted' | 'Cancelled';
  version: number;
  started: number;
  lanStart: number | undefined;
  queueStart: number | undefined;
  lastLan: number | undefined;
  lastQueue: number | undefined;
  gaps: number;
  result: Evidence;
  observed: Side[];
  reply: Restoration | undefined;
}

export function startWatch(started: number, version: number): Watch {
  return {
    phase: 'Watching',
    started,
    version,
    lanStart: undefined,
    queueStart: undefined,
    lastLan: undefined,
    lastQueue: undefined,
    gaps: 0,
    observed: [],
    reply: undefined,
    result: { matches: undefined, Download: undefined, Upload: undefined, overlap: undefined },
  };
}

export function observe(w: Watch, readings: PriorityReadings, index: number, tin: ClassIndex, reply?: Restoration): Watch {
  if (w.phase !== 'Watching') return w;
  const { lan, queues, saving, version } = readings;
  const interrupted = (): Watch => ({ ...w, phase: 'Interrupted', gaps: w.gaps + 1 });
  if (
    saving ||
    version !== w.version ||
    lan.changed ||
    lan.state === 'Unsaved changes' ||
    lan.state === 'Paused' ||
    lan.state === 'Updates paused' ||
    queues.state === 'Updates paused'
  )
    return interrupted();
  const l = lan.history?.at;
  const q = queues.state === 'Ready' ? queues.at : undefined;
  if (w.lastLan !== undefined && (l === undefined || l - w.lastLan > maxGap || (l !== w.lastLan && !lan.history?.latest)))
    return interrupted();
  if (
    w.lastQueue !== undefined &&
    (q === undefined ||
      q - w.lastQueue > maxGap ||
      (q !== w.lastQueue &&
        w.observed.some((side) => {
          const line = queues.lines[side];
          const before = w.result[side];
          return !line?.latest || (before !== undefined && before.limit !== line.limit);
        })))
  )
    return interrupted();
  if (w.lastLan === l && w.lastQueue === q) return w;
  const lanStart = w.lanStart ?? (l !== undefined && l > w.started ? l : undefined);
  const queueStart = w.queueStart ?? (q !== undefined && q > w.started ? q : undefined);
  const lastLan = lanStart === undefined ? undefined : l;
  const lastQueue = queueStart === undefined ? undefined : q;
  if (lastLan === w.lastLan && lastQueue === w.lastQueue) return w;
  const result = evidence(readings, index, tin, lanStart ?? Infinity, queueStart ?? Infinity);
  const observed =
    lastQueue === undefined ? [] : directions.filter((side) => queues.enabled[side] && queues.lines[side] !== undefined);
  const first = Math.min(lanStart ?? Infinity, queueStart ?? Infinity);
  const complete = Math.max(lastLan ?? 0, lastQueue ?? 0) - first >= watchMs;
  return { ...w, lanStart, queueStart, lastLan, lastQueue, result, observed, reply, phase: complete ? 'Complete' : 'Watching' };
}

export function coverageText(span: Coverage): string {
  return duration(span.seconds) + ' · ' + String(span.samples) + ' intervals';
}

export function matchFinding(m: Evidence['matches']): string {
  if (!m) return 'No complete readings';
  return (
    formatNumber(m.packets) +
    ' outgoing matches · ' +
    formatNumber(m.packets / m.seconds, 1) +
    ' packets/s' +
    (m.bytes === undefined ? '' : ' · ' + formatBytes(m.bytes)) +
    ' · ' +
    coverageText(m)
  );
}

export function queueFinding(q: Evidence[Side]): string {
  if (!q) return 'No complete readings';
  const state = q.rate === undefined ? 'Class unavailable' : q.rate === 0 ? 'No arrivals' : rateText(q.rate) + ' arriving';
  return [
    q.mode ?? 'Unknown mode',
    state,
    q.use === undefined ? 'Limit use unknown' : utilisation(q.use) + ' line use',
    q.waiting ? 'Traffic waiting, delay may be old' : 'Highest average ' + delayMs(q.wait),
    coverageText(q),
  ].join(' · ');
}

// Explicit allow-list. Never format a device, free-form rule, status message,
// workload note or address into the export.
export function report(
  index: number,
  rule: PriorityRule,
  result: Evidence,
  reply: Restoration,
  watch: Watch | undefined,
  covered: boolean,
): string {
  const name = classNames[priorityMap[rule.priority].tin];
  return [
    'Rule #' + String(index + 1) + ' · ' + rule.protocol.toUpperCase() + ' · ' + rule.priority + ' · ' + name,
    watch ? watch.phase + ' · ' + String(watch.gaps) + ' gaps' : 'Recent readings',
    'LAN ingress · ' + matchFinding(result.matches),
    ...(covered ? ['Covered by earlier rules'] : []),
    'Reply priority restoration · ' + reply,
    ...directions.flatMap((side) => {
      const q = result[side];
      return [
        side + ' · all devices · ' + queueFinding(q),
        ...(q === undefined
          ? []
          : [performanceText(q.busy) + ' · ' + String(q.busy.count) + ' busy readings · ' + duration(q.busy.duration)]),
      ];
    }),
    ...(result.overlap === undefined ? [] : ['Common observation window · ' + duration(result.overlap)]),
    'Class traffic is shared. It cannot verify individual replies.',
  ].join('\n');
}
