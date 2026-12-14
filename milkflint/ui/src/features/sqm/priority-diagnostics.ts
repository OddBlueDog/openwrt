import type { Section } from '@/lib/api/uci';
import type { PriorityStatus } from './api';
import type { Direction } from './cake';
import type { SqmData, SqmForm } from './model';
import { priorityConflict } from './priorities';
import { type ClassIndex, type Side, classNames, directions } from './priority-classes';
import type { QueueHistory } from './priority-queues';
import { intervalSeconds } from './priority-samples';
import { shapingProblems } from './running';
import type { CakeQdisc } from '@/lib/api/stats';

export type Lines = Record<Side, QueueHistory | undefined>;

export function expected(data: SqmData, side: Side): boolean {
  return data.form.enabled && Number(side === 'Download' ? data.form.downloadMbit : data.form.uploadMbit) > 0;
}

export function runningWash(d: Direction | undefined): boolean | undefined {
  if (d === undefined || d.queues.length === 0) return undefined;
  const values = [d.root, ...d.queues].map((q) => q.options?.wash);
  return values.includes(false) ? false : values.every((v) => v === true) ? true : undefined;
}

export function restoration(
  data: SqmData,
  status: PriorityStatus | undefined,
  down: Direction | undefined,
): 'Configured' | 'Enabled in kernel' | 'Disabled' | 'Unknown' {
  if (
    !data.form.restoreDscp ||
    data.squash.squash_ingress === '1' ||
    data.squash.squash_dscp === '0' ||
    status?.dscp_learn === false ||
    status?.dscp_restore === false ||
    runningWash(down) === false
  )
    return 'Disabled';
  if (priorityConflict(data)) return 'Unknown';
  if (status?.dscp_learn === true && status.dscp_restore === true) return 'Enabled in kernel';
  return 'Configured';
}

export type Restoration = ReturnType<typeof restoration>;

/** A device total does not identify the transport of each connection.
 * In particular the download detector can only demote TCP. */
export function backgroundCount(device: PriorityStatus['devices'][number], saved: SqmForm): number | undefined {
  if (device.background <= 0 || !saved.automatic) return undefined;
  const swarm = device.p2p > 0 && saved.p2p === 'background';
  const large = device.downloads > 0 && saved.downloads === 'background';
  return swarm || large ? device.background : undefined;
}

export interface Issue {
  evidence: string;
  action: 'settings' | 'advanced' | 'queues' | 'refresh' | 'activity';
  side?: Side;
  queue?: number;
  /** the class an 'activity' issue is about */
  tin?: ClassIndex;
}
export function runtimeIssues(data: SqmData, lines: Lines): Issue[] {
  const issues: Issue[] = [];
  for (const side of directions) {
    const d = lines[side]?.source;
    if (!expected(data, side) || d === undefined) continue;
    const mode = lines[side]?.mode;
    if (mode === undefined)
      issues.push({
        side,
        action: 'settings',
        evidence: side + ' class layout is missing or inconsistent. Unable to confirm Diffserv4.',
      });
    if (mode !== undefined && mode !== 'diffserv4')
      issues.push({
        side,
        action: 'settings',
        evidence: side + ' runs ' + mode + ' instead of Diffserv4. Per-priority reporting is unavailable.',
      });
    if (side === 'Download' && runningWash(d) === false)
      issues.push({
        side,
        action: 'advanced',
        evidence: 'Download wash is off on a running queue. Restoring priorities requires wash.',
      });
  }
  return issues;
}

/** How much of the line's speed a Diffserv4 class keeps its priority for (CAKE's tin thresholds). undefined: no share of its own. */
export const classShare: Record<ClassIndex, { fraction: number; words: string } | undefined> = {
  3: { fraction: 1 / 4, words: 'a quarter' },
  2: { fraction: 1 / 2, words: 'half' },
  1: undefined,
  0: undefined,
};

/** A class arriving faster than the share of the line it keeps its priority for. The text is the same from reading to reading, so it can be timed. */
export function shareIssues(lines: Lines): Issue[] {
  const issues: Issue[] = [];
  for (const side of directions as readonly Side[]) {
    const line = lines[side];
    if (line?.mode !== 'diffserv4' || line.limit === undefined) continue;
    for (const tin of [3, 2] as const) {
      const share = classShare[tin];
      const rate = line.latest?.classes.at(tin)?.rate;
      if (share === undefined || rate === undefined || rate <= share.fraction * line.limit) continue;
      issues.push({
        side,
        tin,
        action: 'activity',
        evidence: `${side} · ${classNames[tin]} is above ${share.words} of the line. The extra loses its priority.`,
      });
    }
  }
  return issues;
}

export function priorityIssue(
  changed: boolean,
  queues: { lines: Lines; settling: Settling | undefined },
  status: PriorityStatus | undefined,
): Issue | undefined {
  if (changed) return { action: 'refresh', evidence: 'Priority rules were reloaded. Outgoing matches are paused.' };
  if (status?.dscp_learn === false || status?.dscp_restore === false)
    return { side: 'Download', action: 'settings', evidence: 'Reply priority restoration is disabled in the kernel.' };
  return queues.settling?.confirmed.find((i) => i.side !== undefined) ?? delayIssue(queues.lines);
}

export function delayIssue(lines: Lines): Issue | undefined {
  for (const side of directions) {
    const warning = lines[side]?.warnings[0];
    if (!warning) continue;
    const { queue, tin, seconds, background } = warning;
    return {
      side,
      queue,
      action: 'queues',
      evidence:
        side +
        (queue > 0 ? ' queue ' + String(queue) : '') +
        ' · ' +
        classNames[tin] +
        ' · Above reference for ' +
        seconds.toFixed(1) +
        ' s.' +
        (background ? ' Background traffic was also present on that queue.' : ''),
    };
  }
  return undefined;
}

export interface Settling {
  at: number;
  first: Map<string, number>;
  confirmed: Issue[];
}
// Only uninterrupted successful samples count towards the restart grace
// period. Different mismatches can appear and clear independently.
export function settle(before: Settling | undefined, at: number, issues: Issue[]): Settling {
  const first = new Map<string, number>();
  const confirmed: Issue[] = [];
  const contiguous = before !== undefined && intervalSeconds(at, before.at) !== undefined;
  for (const issue of issues) {
    const since = contiguous ? (before.first.get(issue.evidence) ?? at) : at;
    first.set(issue.evidence, since);
    if (at - since >= 10000) confirmed.push(issue);
  }
  return { at, first, confirmed };
}

export function shapeIssues(queue: Section | undefined, qdiscs: readonly CakeQdisc[]): Issue[] {
  return shapingProblems(queue, qdiscs).map((evidence) => ({ evidence, action: 'advanced' }));
}
