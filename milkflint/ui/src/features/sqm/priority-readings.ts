// What the internet's queues are doing, reading by reading.
import type { CakeQdisc } from '@/lib/api/stats';
import { str } from '@/lib/api/uci';
import { savedDirections } from './cake';
import type { SqmData } from './model';
import { type Lines, type Settling, expected, runtimeIssues, settle, shapeIssues, shareIssues } from './priority-diagnostics';
import { recordQueues } from './priority-queues';

export type ReadState = 'Waiting for readings' | 'Unavailable' | 'Updates paused' | 'Paused' | 'Unsaved changes' | 'Ready';
export interface QueueRead {
  at: number | undefined;
  good: number | undefined;
  lines: Lines;
  /** For display only: the lines last read, kept while a save or a late answer leaves `lines` empty. */
  last?: Lines | undefined;
  enabled: Record<keyof Lines, boolean>;
  state: ReadState;
  settling: Settling | undefined;
}
export function readQueues(
  before: QueueRead | undefined,
  data: SqmData,
  at: number | undefined,
  qdiscs: readonly CakeQdisc[],
  state: ReadState,
): QueueRead {
  const lines: Lines = { Download: undefined, Upload: undefined };
  const enabled = { Download: expected(data, 'Download'), Upload: expected(data, 'Upload') };
  const blank = { at, good: before?.good, lines, enabled, state, settling: undefined };
  if (at === undefined || state !== 'Ready') return blank;
  const device = str(data.queue, 'interface');
  if (device === undefined || device === '') return { ...blank, state: 'Unavailable' };
  if (at === before?.at) return before;
  for (const d of savedDirections(qdiscs, device)) {
    const side = d.download ? 'Download' : 'Upload';
    lines[side] = recordQueues(before?.lines[side], at, d);
  }
  const issues = shapeIssues(data.queue, qdiscs);
  if (data.priorities.on) issues.push(...runtimeIssues(data, lines), ...shareIssues(lines));
  return { at, good: at, state, lines, enabled, settling: settle(before?.settling, at, issues) };
}
