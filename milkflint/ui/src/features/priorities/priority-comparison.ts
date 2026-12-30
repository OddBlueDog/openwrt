import { tx } from '@/i18n/core';
import type { PriorityData } from './model';
import type { ClassIndex, Side } from '../sqm/priority-classes';
import type { Evidence } from './priority-watch';

export interface SavedRun {
  tin: ClassIndex;
  evidence: Evidence;
  note: string;
  settings: string;
}

export function comparisonSettings(data: PriorityData): string {
  const offload = data.sqm.offloading;
  return [
    !data.sqm.form.enabled || data.sqm.form.restoreDscp
      ? tx('priorities', 'priorityComparison.restorationOn')
      : tx('priorities', 'priorityComparison.restorationOff'),
    offload === undefined
      ? tx('priorities', 'priorityComparison.offloadUnknown')
      : offload.hardware
        ? tx('priorities', 'priorityComparison.hardwareOffload')
        : offload.software
          ? tx('priorities', 'priorityComparison.softwareOffload')
          : tx('priorities', 'priorityComparison.offloadOff'),
  ].join(' · ');
}

// Compare measurements, never infer that a rule caused the difference.
// Similar mean load alone is insufficient without comparable busy coverage.
export function comparableWaits(saved: SavedRun, current: SavedRun, side: Side): [number, number] | undefined {
  if (saved.evidence === current.evidence || saved.tin !== current.tin || saved.settings !== current.settings) return undefined;
  const a = saved.evidence[side],
    b = current.evidence[side];
  if (
    !a ||
    !b ||
    a.mode !== 'diffserv4' ||
    b.mode !== a.mode ||
    a.limit === undefined ||
    a.limit !== b.limit ||
    a.queues !== b.queues ||
    a.use === undefined ||
    b.use === undefined ||
    Math.abs(a.use - b.use) > 0.05 ||
    Math.abs(a.seconds - b.seconds) > 5 ||
    Math.abs(a.busy.duration - b.busy.duration) > 5 ||
    a.busy.highest === undefined ||
    b.busy.highest === undefined
  )
    return undefined;
  return [a.busy.highest, b.busy.highest];
}
