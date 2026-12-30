import { tx } from '@/i18n/core';
// What the Processes page and sheet read and write (see ARCHITECTURE.md).
// Both share the single ['processes', 'list'] cache key so the router's
// milkflint.processes method is never polled twice.
import { type UseMutationResult, useMutation, useQueryClient } from '@tanstack/react-query';
import { getProcesses, type ProcessList, type ProcessSignal, sendProcessSignal } from '@/lib/api/processes';
import { type Every, type LiveQuery, liveQuery } from '@/lib/query/options';

/** Delay before the second reading so CPU share appears quickly after opening. */
export const PROCESS_FIRST_MS = 1_000;
/** Steady polling interval once two readings have established CPU shares. */
export const PROCESS_EVERY_MS = 3_000;

export const processesQueries = {
  list: (every: Every<ProcessList> = PROCESS_EVERY_MS): LiveQuery<ProcessList> =>
    liveQuery(['processes', 'list'], getProcesses, every),
};

export interface SignalRequest {
  pid: number;
  signal: ProcessSignal;
  start: number;
}

/**
 * Deliver SIGHUP, SIGTERM or SIGKILL to a user-space process, then refresh the
 * process list shortly after so the kernel has reaped or updated it.
 */
export function useSendProcessSignal(): UseMutationResult<void, Error, SignalRequest> {
  const client = useQueryClient();
  return useMutation({
    mutationFn: async ({ pid, signal, start }) => {
      const res = await sendProcessSignal(pid, signal, start);
      if (!res.ok) throw new Error(res.error ?? tx('processes', 'queries.couldntDeliverTheSignalToThatProcess'));
    },
    onSuccess: () => {
      window.setTimeout(() => {
        void client.invalidateQueries({ queryKey: processesQueries.list().queryKey });
      }, 300);
    },
  });
}
