// The Smart Queue page's live view, every 2 s: each shaping direction's CAKE
// (./cake.ts) with its queues in order, each queue's rate and the CPU it runs
// on, from the same reading Performance Tuning's lanes use. Traffic
// priorities reads the queues alone.
import { hookQueries } from '@/hooks/queries';
import { type NetworkLive, queueKey, useNetworkLive } from '@/hooks/use-network-live';
import { useLive } from '@/lib/query/use-live';
import { type Direction, type DirectionSummary, summarize } from './cake';
import { directions as sides } from './priority-classes';
import type { SqmData } from './model';
import type { QueueHistory } from './priority-queues';
import type { PriorityReadings } from './priority-readings';
import { usePriorityReadings } from './use-priority-readings';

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
  dirty: boolean,
  saving: boolean,
  priorities = true,
  available = true,
  /** Whether what's on screen shows the CPUs, rings and threads; without it only the queues are read. */
  pipeline = true,
): { data: SqmLive | undefined; error: unknown; readings: PriorityReadings } {
  const { data, error: fullError } = useNetworkLive(2000, pipeline);
  // Traffic priorities shows queues and classes only. Reading those alone
  // spares the router a walk over its threads and interrupts, and a
  // process, every two seconds the tab is open.
  const light = useLive({ ...hookQueries.queueSample(2000), enabled: !pipeline });
  // Either source can hold an answer from an earlier visit: the newer one
  // is the reading, so the histories never step back in time.
  const queues = light.data !== undefined && (data === undefined || light.data.at > data.at) ? light.data : data;
  const error = pipeline ? fullError : light.error;
  const readings = usePriorityReadings(saved, version, dirty, saving, queues, error, priorities, available);
  // The readings drop their histories while a save runs or an answer is
  // late, so that nothing is measured across the gap. What Your line shows
  // stays up meanwhile: the queues are still there, and taking the cards
  // away would close what the reader had open.
  const shown = readings.queues.last ?? readings.queues.lines;
  if (data === undefined) return { data: undefined, error, readings };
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
  return { data: { directions, net: data }, error, readings };
}
