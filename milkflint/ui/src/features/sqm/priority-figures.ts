import { formatBitrate, formatNumber } from '@/lib/format';
import { delayMs } from './cake';
import type { SqmData } from './model';
import { classNames, classOrder, type Side } from './priority-classes';
import { expected } from './priority-diagnostics';
import type { busySummary } from './priority-load';
import type { ClassReading, QueueHistory } from './priority-queues';
import type { QueueRead } from './priority-readings';

export const utilisation = (share: number): string => formatNumber(share * 100, 1) + '%';
export const duration = (s: number): string => formatNumber(s, 1) + ' s';
export const rateText = (n: number | undefined): string => (n === undefined ? '—' : formatBitrate(n));
export const arrivalText = (r: ClassReading | undefined): string =>
  r?.rate === 0 && r.backlog === 0 ? 'Idle' : rateText(r?.rate);
export const queueText = (n: number | undefined): string => ((n ?? 0) > 0 ? ' · Q' + String(n) : '');

export function queueLabel(data: SqmData, queues: QueueRead, side: Side): string {
  if (!expected(data, side)) return 'Off';
  if (queues.state !== 'Ready') return queues.state;
  const line = queues.lines[side];
  if (line?.mode === undefined) return 'Unavailable';
  if (line.mode === 'besteffort') return 'Single class';
  if (line.mode !== 'diffserv4') return line.mode;
  return line.latest ? 'Diffserv4' : 'Waiting for readings';
}

export function directionText(data: SqmData, queues: QueueRead, side: Side): string {
  const label = queueLabel(data, queues, side);
  const row = queues.lines[side]?.latest;
  if (label !== 'Diffserv4' || !row) return label;
  const busiest = classOrder.reduce((best, i) => ((row.classes[i]?.rate ?? -1) > (row.classes[best]?.rate ?? -1) ? i : best));
  const c = row.classes[busiest];
  const load = row.share === undefined ? rateText(row.rate) : utilisation(row.share);
  if (row.classes.some((t) => t.waiting)) return load + ' · Traffic waiting';
  if (row.classes.every((t) => t.rate === 0 && t.backlog === 0)) return 'Idle';
  if (row.classes.some((t) => t.rate === undefined)) return load + ' · Incomplete';
  return c?.rate !== undefined && c.rate > 0 ? load + ' · ' + classNames[busiest] + ' ' + delayMs(c.avg) : load + ' · Incomplete';
}

export function performanceText(summary: ReturnType<typeof busySummary>): string {
  if (summary.stale) return 'Traffic waiting, delay may be old';
  if (summary.highest === undefined) return 'Too little busy traffic to assess';
  return 'Median ' + delayMs(summary.median) + ' · highest ' + delayMs(summary.highest);
}

export function busier(down: QueueHistory | undefined, up: QueueHistory | undefined): Side {
  const a = down?.latest,
    b = up?.latest;
  if (a?.share === undefined && b?.share === undefined) return (b?.rate ?? -1) > (a?.rate ?? -1) ? 'Upload' : 'Download';
  return (b?.share ?? -1) > (a?.share ?? -1) ? 'Upload' : 'Download';
}
