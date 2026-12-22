// The internet queue's readings from answer to answer: Smart Queue's page
// and Traffic priorities both show them.
import { focusManager } from '@tanstack/react-query';
import { useEffect, useState, useSyncExternalStore } from 'react';
import { hookQueries } from '@/hooks/queries';
import type { CakeQdisc } from '@/lib/api/stats';
import { useLive } from '@/lib/query/use-live';
import type { SqmData } from './model';
import { type QueueRead, type ReadState, readQueues } from './priority-readings';
import { maxGap } from './priority-samples';

const subscribe = (notify: () => void) => focusManager.subscribe(notify);
const focused = () => focusManager.isFocused();

// One expiry alarm, never a poll. Preserve the cutoff across a hidden tab so
// a cached answer cannot serve as the next baseline.
export function useReadState(at: number | undefined, error: unknown): ReadState {
  const visible = useSyncExternalStore(subscribe, focused);
  const [cutoff, expire] = useState(() => performance.now() - maxGap);
  useEffect(() => {
    if (at === undefined || at <= cutoff || !visible) return;
    const timer = window.setTimeout(
      () => {
        expire(at);
      },
      Math.max(0, at + maxGap - performance.now() + 1),
    );
    return () => {
      window.clearTimeout(timer);
    };
  }, [at, cutoff, visible]);
  if (!visible || error !== undefined || (at !== undefined && at <= cutoff)) return 'Updates paused';
  return at === undefined ? 'Waiting for readings' : 'Ready';
}

interface NetworkRead {
  at: number;
  queuesOk: boolean;
  qdiscs: CakeQdisc[];
}

/** `version`: which reading of the settings `data` is. `net`: the last answer about the queues. */
export function useQueueReadings(
  data: SqmData,
  version: number,
  saving: boolean,
  net: NetworkRead | undefined,
  error: unknown,
): QueueRead {
  const wan = useReadState(net?.at, error);
  const state = saving ? 'Paused' : wan === 'Ready' && net?.queuesOk !== true ? 'Unavailable' : wan;
  const [previous, store] = useState<{ queues: QueueRead; version: number; saving: boolean; state: ReadState }>();
  const reset = previous !== undefined && (previous.version !== version || previous.saving !== saving);
  if (previous && !reset && previous.queues.at === net?.at && previous.state === state) return previous.queues;
  // A successful settings refresh releases a changed generation. Discard
  // in-flight answers from before the refresh and require a new pair.
  const read = readQueues(reset ? undefined : previous?.queues, data, net?.at, net?.qdiscs ?? [], reset ? 'Paused' : state);
  const waiting = read.state === 'Paused' || read.state === 'Updates paused' || read.state === 'Waiting for readings';
  const last = waiting ? (previous?.queues.last ?? previous?.queues.lines) : undefined;
  const queues = last === read.last ? read : { ...read, last };
  store({ queues, version, saving, state });
  return queues;
}

/**
 * The queues alone, for Traffic priorities: that spares the router a walk
 * over its threads and interrupts, and a process, every two seconds. Not
 * asked for while no queue shapes.
 */
export function useLineQueues(data: SqmData, version: number, saving: boolean): QueueRead {
  const { data: net, error } = useLive({ ...hookQueries.queueSample(2000), enabled: data.form.enabled });
  return useQueueReadings(data, version, saving, data.form.enabled ? net : undefined, error);
}
