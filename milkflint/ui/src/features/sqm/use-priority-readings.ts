import { focusManager } from '@tanstack/react-query';
import { useEffect, useState, useSyncExternalStore } from 'react';
import type { CakeQdisc } from '@/lib/api/stats';
import { useLive } from '@/lib/query/use-live';
import type { SqmData } from './model';
import { type PriorityReadings, type ReadState, readLan, readQueues } from './priority-readings';
import { maxGap } from './priority-samples';
import { sqmQueries } from './queries';

const reloadGrace = 15000;
const subscribe = (notify: () => void) => focusManager.subscribe(notify);
const focused = () => focusManager.isFocused();

// One expiry alarm for both sources, never a poll. Preserve the cutoff
// across a hidden tab so a cached answer cannot serve as the next baseline.
function useExpiry(wan: number | undefined, lan: number | undefined) {
  const visible = useSyncExternalStore(subscribe, focused);
  const [cutoff, expire] = useState(() => performance.now() - maxGap);
  useEffect(() => {
    const next = Math.min(...[wan, lan].filter((t): t is number => t !== undefined && t > cutoff));
    if (!Number.isFinite(next) || !visible) return;
    const timer = window.setTimeout(
      () => {
        expire(next);
      },
      Math.max(0, next + maxGap - performance.now() + 1),
    );
    return () => {
      window.clearTimeout(timer);
    };
  }, [wan, lan, cutoff, visible]);
  return (at: number | undefined, error: unknown): ReadState => {
    if (!visible || error !== undefined || (at !== undefined && at <= cutoff)) return 'Updates paused';
    return at === undefined ? 'Waiting for readings' : 'Ready';
  };
}

interface NetworkRead {
  at: number;
  queuesOk: boolean;
  qdiscs: CakeQdisc[];
}
export function usePriorityReadings(
  data: SqmData,
  version: number,
  dirty: boolean,
  saving: boolean,
  net: NetworkRead | undefined,
  error: unknown,
  visible = true,
  available = true,
): PriorityReadings {
  const enabled = available && visible && data.form.enabled && (data.form.automatic || data.form.custom);
  const query = useLive({ ...sqmQueries.priorities(), enabled });
  const sample = enabled ? query.data : undefined;
  const state = useExpiry(net?.at, sample?.at);
  const wan = state(net?.at, error);
  const lan = state(sample?.at, query.error);
  const queueState = saving ? 'Paused' : wan === 'Ready' && net?.queuesOk !== true ? 'Unavailable' : wan;
  const lanState = saving ? 'Paused' : dirty ? 'Unsaved changes' : !enabled || !data.form.enabled ? 'Paused' : lan;
  const [previous, store] = useState<
    PriorityReadings & { queueState: ReadState; lanState: ReadState; fresh: boolean; savedAt: number | undefined }
  >();
  const reset = previous !== undefined && (previous.version !== version || previous.saving !== saving);
  // The worker starts again about a second after a save that changes its
  // plan, and procd can take a few more on a busy router.
  const latest = Math.max(net?.at ?? 0, query.data?.at ?? 0);
  const savedAt = previous?.saving === true && !saving && latest > 0 ? latest : previous?.savedAt;
  const expected = savedAt !== undefined && sample?.at !== undefined && sample.at - savedAt <= reloadGrace;
  if (
    previous &&
    !reset &&
    (!visible || previous.lan.at === sample?.at) &&
    previous.queues.at === net?.at &&
    previous.queueState === queueState &&
    previous.fresh === (lan === 'Ready') &&
    previous.lanState === lanState
  )
    return previous;
  // A successful settings refresh releases a changed generation. Discard
  // in-flight answers from before the refresh and require a new pair.
  const read = readQueues(reset ? undefined : previous?.queues, data, net?.at, net?.qdiscs ?? [], reset ? 'Paused' : queueState);
  const waiting = read.state === 'Paused' || read.state === 'Updates paused' || read.state === 'Waiting for readings';
  const last = waiting ? (previous?.queues.last ?? previous?.queues.lines) : undefined;
  const queues = last === read.last ? read : { ...read, last };
  // A visit to the other panel stops the classifier observer. Keep a
  // clean history in memory so a brief visit does not erase the chart.
  // recordMatches skips a rate across a gap longer than five seconds.
  const matches =
    available && !visible && !dirty && !saving && previous && !reset
      ? previous.lan
      : readLan(reset ? undefined : previous?.lan, sample, reset ? 'Paused' : lanState, lan === 'Ready', expected);
  const current = { queues, lan: matches, version, saving, queueState, lanState, fresh: lan === 'Ready', savedAt };
  store(current);
  return current;
}
