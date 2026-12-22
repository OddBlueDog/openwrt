// The Smart Queue page's live view, every 2 s: each shaping direction's CAKE
// (./cake.ts) with its queues in order, each queue's rate and the CPU it runs
// on, from the same reading Performance Tuning's lanes use.
import { type NetworkLive, queueKey, useNetworkLive } from '@/hooks/use-network-live';
import { type Direction, type DirectionSummary, summarize } from './cake';
import { directions as sides } from './priority-classes';
import type { SqmData } from './model';
import type { QueueHistory } from './priority-queues';
import type { QueueRead } from './priority-readings';
import { useQueueReadings } from './use-queue-readings';

export interface LiveDirection extends Direction {
  /** each queue's bit rate, in the order of `queues` */
  rates: (number | undefined)[];
  /** the CPU each queue runs on, when an RSS ring pinned to one feeds it */
  cpus: (number | undefined)[];
  /** the direction's rate: its queues' together */
  rate: number | undefined;
  summary: DirectionSummary;
  history: QueueHistory;
}

export interface SqmLive {
  directions: LiveDirection[];
  net: NetworkLive;
}

export function useSqmLive(
  saved: SqmData,
  version: number,
  saving: boolean,
): { data: SqmLive | undefined; error: unknown; queues: QueueRead } {
  const { data, error } = useNetworkLive(2000);
  const queues = useQueueReadings(saved, version, saving, data, error);
  // The readings drop their histories while a save runs or an answer is
  // late, so that nothing is measured across the gap. What the page shows
  // stays up meanwhile: the queues are still there, and taking the cards
  // away would close what the reader had open.
  const shown = queues.last ?? queues.lines;
  if (data === undefined) return { data: undefined, error, queues };
  const cpuOf = new Map(data.queues.map((q) => [q.key, q.cpu]));
  const directions = sides.flatMap((side): LiveDirection[] => {
    const history = shown[side];
    if (!history) return [];
    const { source, children } = history;
    return [
      {
        ...source,
        history,
        rates: source.queues.map((_, i) => children[i]?.rate),
        cpus: source.queues.map((q) => cpuOf.get(queueKey(q))),
        rate: history.latest?.rate,
        summary: summarize(source),
      },
    ];
  });
  return { data: { directions, net: data }, error, queues };
}
