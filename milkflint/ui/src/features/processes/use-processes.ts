// Shared live process reader for both System -> Processes and ProcessesSheet.
// Powered by TanStack Query (processesQueries.list): reads once on open, again
// after 1 s so CPU shares appear promptly, then every 3 s; stops while paused,
// hidden or when an older firmware lacks milkflint.processes. Each resume or
// long background gap starts a fresh baseline so CPU is never averaged across
// the pause, while keeping the last snapshot visible until the new pair lands.
import { focusManager, useQuery } from '@tanstack/react-query';
import { useCallback, useState, useSyncExternalStore } from 'react';
import { type Snapshot, snapshot } from '@/components/processes/model';
import { isProcessesUnsupported, type ProcessList } from '@/lib/api/processes';
import { PROCESS_EVERY_MS, PROCESS_FIRST_MS, processesQueries } from './queries';

/** Longer than this between two samples (e.g. tab hidden) resets the baseline instead of averaging over the gap. */
const MAX_SAMPLE_GAP_S = 15;

interface SampleState {
  at: number | undefined;
  base: ProcessList | undefined;
  shown: Snapshot | undefined;
  needsFreshBase: boolean;
  warming: boolean;
  wasPaused: boolean;
}

export interface LiveProcesses {
  snap: Snapshot | undefined;
  error: unknown;
  fetching: boolean;
  at: number | undefined;
  next: number | undefined;
  refresh: () => void;
}

const subscribeFocus = (listener: () => void): (() => void) => focusManager.subscribe(listener);
const focused = (): boolean => focusManager.isFocused();

export function useProcessesLive(paused: boolean): LiveProcesses {
  const [samples, setSamples] = useState<SampleState>(() => ({
    at: undefined,
    base: undefined,
    shown: undefined,
    needsFreshBase: true,
    warming: true,
    wasPaused: paused,
  }));

  if (paused !== samples.wasPaused) {
    setSamples((s) => ({
      ...s,
      wasPaused: paused,
      needsFreshBase: true,
      warming: !paused ? true : s.warming,
    }));
  }

  const every = samples.shown?.cpu === undefined || samples.warming ? PROCESS_FIRST_MS : PROCESS_EVERY_MS;

  const query = useQuery({
    ...processesQueries.list(every),
    enabled: !paused,
    refetchInterval: (q) => {
      if (paused) return false;
      if (q.state.error !== null && isProcessesUnsupported(q.state.error)) return false;
      return every;
    },
  });

  if (
    query.data !== undefined &&
    query.dataUpdatedAt !== 0 &&
    (query.dataUpdatedAt !== samples.at || query.data !== samples.base)
  ) {
    const incoming = query.data;
    const at = query.dataUpdatedAt;
    if (samples.needsFreshBase || samples.base === undefined) {
      setSamples((s) => ({
        ...s,
        at,
        base: incoming,
        // keep what's on screen across a pause/resume until the second post-resume reading lands;
        // a manual Refresh while paused updates the visible rows immediately
        shown: paused ? snapshot(undefined, incoming) : (s.shown ?? snapshot(undefined, incoming)),
        needsFreshBase: false,
        warming: true,
      }));
    } else {
      const gap = incoming.uptime - samples.base.uptime;
      if (gap < 0 || gap > MAX_SAMPLE_GAP_S) {
        setSamples((s) => ({
          ...s,
          at,
          base: incoming,
          shown: paused ? snapshot(undefined, incoming) : (s.shown ?? snapshot(undefined, incoming)),
          needsFreshBase: false,
          warming: true,
        }));
      } else {
        const nextSnap = snapshot(samples.base, incoming);
        setSamples((s) => ({
          ...s,
          at,
          base: incoming,
          shown: nextSnap,
          needsFreshBase: false,
          warming: nextSnap.cpu === undefined,
        }));
      }
    }
  }

  const visible = useSyncExternalStore(subscribeFocus, focused);
  const { refetch } = query;
  const refresh = useCallback(() => {
    void refetch();
  }, [refetch]);

  const at = query.dataUpdatedAt === 0 ? undefined : query.dataUpdatedAt;
  const last = Math.max(query.dataUpdatedAt, query.errorUpdatedAt);
  const error: unknown = query.error ?? undefined;
  const next =
    paused || !visible || last === 0 || (error !== undefined && isProcessesUnsupported(error)) ? undefined : last + every;

  return {
    snap: samples.shown,
    error,
    fetching: query.isFetching,
    at,
    next,
    refresh,
  };
}
