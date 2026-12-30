import { tx } from '@/i18n/core';
// What the queues' live figures say is wrong: they aren't as saved, a class
// has more than its share, or traffic waits longer than it should.
import type { Section } from '@/lib/api/uci';
import type { Direction } from './cake';
import type { SqmData } from './model';
import { type ClassIndex, type Side, classNames, directions, sideLabel } from './priority-classes';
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
        evidence: tx('sqm', 'priorityDiagnostics.missingLayout', { direction: sideLabel(side) }),
      });
    if (mode !== undefined && mode !== 'diffserv4')
      issues.push({
        side,
        action: 'settings',
        evidence: tx('sqm', 'priorityDiagnostics.unexpectedMode', { direction: sideLabel(side), mode }),
      });
    if (side === 'Download' && runningWash(d) === false)
      issues.push({
        side,
        action: 'advanced',
        evidence: tx('sqm', 'priorityDiagnostics.downloadWashIsOffOnARunning'),
      });
  }
  return issues;
}

/** How much of the line's speed a Diffserv4 class keeps its priority for (CAKE's tin thresholds). undefined: no share of its own. */
export const classShare: Record<ClassIndex, { fraction: number; words: string } | undefined> = {
  3: {
    fraction: 1 / 4,
    get words(): string {
      return tx('sqm', 'priorityDiagnostics.aQuarter');
    },
  },
  2: {
    fraction: 1 / 2,
    get words(): string {
      return tx('sqm', 'priorityDiagnostics.half');
    },
  },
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
        evidence: tx('sqm', 'priorityDiagnostics.isAboveOfTheLineTheExtra', {
          side: sideLabel(side),
          value: classNames[tin],
          words: share.words,
        }),
      });
    }
  }
  return issues;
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
      evidence: tx('sqm', 'priorityDiagnostics.delay', {
        direction: sideLabel(side),
        queue: queue > 0 ? tx('sqm', 'priorityDiagnostics.queue', { number: queue }) : '',
        name: classNames[tin],
        seconds: seconds.toFixed(1),
        background: background ? 'yes' : 'no',
      }),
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
