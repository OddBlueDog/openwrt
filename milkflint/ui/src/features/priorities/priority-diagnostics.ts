import { tx } from '@/i18n/core';
// What the worker's status and the queues' figures say together.
import type { Direction } from '../sqm/cake';
import { priorityConflict } from '../sqm/managed';
import { delayIssue, type Issue, type Lines, runningWash, type Settling } from '../sqm/priority-diagnostics';
import type { PriorityStatus } from './api';
import type { PriorityData, PriorityForm } from './model';

/** Whether it's the worker's to put marks back, as Smart Queue doesn't. */
export function restoredByWorker(restored: PriorityStatus['restored']): boolean {
  return restored === 'router' || restored === 'nowhere' || restored === 'retrying';
}

/** Whether downloads get their connection's mark back, and from what. */
export function restoration(
  { sqm }: PriorityData,
  status: PriorityStatus | undefined,
  down: Direction | undefined,
): 'Configured' | 'Enabled in kernel' | 'Disabled' | 'Unknown' | 'Restored for your network' {
  // the worker does it itself where Smart Queue doesn't, and knows if it could
  if (status?.restored === 'router') return 'Restored for your network';
  if (restoredByWorker(status?.restored)) return 'Disabled';
  if (!sqm.form.enabled) return 'Unknown';
  if (
    !sqm.form.restoreDscp ||
    sqm.squash.squash_ingress === '1' ||
    sqm.squash.squash_dscp === '0' ||
    status?.dscp_learn === false ||
    status?.dscp_restore === false ||
    runningWash(down) === false
  )
    return 'Disabled';
  if (priorityConflict(sqm)) return 'Unknown';
  if (status?.dscp_learn === true && status.dscp_restore === true) return 'Enabled in kernel';
  return 'Configured';
}

export type Restoration = ReturnType<typeof restoration>;

/** A device total does not identify the transport of each connection.
 * In particular the download detector can only demote TCP. */
export function backgroundCount(device: PriorityStatus['devices'][number], saved: PriorityForm): number | undefined {
  if (device.background <= 0 || !saved.automatic) return undefined;
  const swarm = device.p2p > 0 && saved.p2p === 'background';
  const large = device.downloads > 0 && saved.downloads === 'background';
  return swarm || large ? device.background : undefined;
}

export function priorityIssue(
  changed: boolean,
  queues: { lines: Lines; settling: Settling | undefined },
  status: PriorityStatus | undefined,
): Issue | undefined {
  if (changed)
    return { action: 'refresh', evidence: tx('priorities', 'priorityDiagnostics.priorityRulesWereReloadedOutgoingMatchesAre') };
  // the kernel's own switches, which only Smart Queue's queues go by
  if (!restoredByWorker(status?.restored) && (status?.dscp_learn === false || status?.dscp_restore === false))
    return {
      side: 'Download',
      action: 'settings',
      evidence: tx('priorities', 'priorityDiagnostics.replyPriorityRestorationIsDisabledInThe'),
    };
  return queues.settling?.confirmed.find((i) => i.side !== undefined) ?? delayIssue(queues.lines);
}
