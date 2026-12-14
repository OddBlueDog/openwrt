// What the Smart Queue page reads (see ARCHITECTURE.md). Its live view is
// the shared network reading (hooks/use-network-live, ./live.ts), and what
// sch_cake's round-trip measurement is doing (./rtt.ts).
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import { loadFrameAddressNames } from '@/lib/api/names';
import { priorityDevices, type PriorityDevice } from './priority-devices';
import { type PriorityStatus, type PriorityAp, getCakeRtt, getPriorities, getPriorityMaps, loadSqm } from './api';
import type { SqmData } from './model';
import type { RttLive } from './rtt';

export type PrioritySample = PriorityStatus & { at: number };

export const sqmQueries = {
  priorityMaps: (): RouterQuery<PriorityAp[]> => settingsQuery(['sqm', 'priority-maps'], getPriorityMaps),
  priorities: (): LiveQuery<PrioritySample> =>
    liveQuery(['sqm', 'priorities'], async () => ({ ...(await getPriorities()), at: performance.now() }), 2000),
  devices: (): RouterQuery<PriorityDevice[]> =>
    settingsQuery(['sqm', 'priority-devices'], async () => priorityDevices(await loadFrameAddressNames())),
  settings: (): RouterQuery<SqmData> => settingsQuery(['sqm', 'settings'], loadSqm),
  /** sch_cake's round-trip measurement now, every `every` ms */
  rtt: (every: number): LiveQuery<RttLive> => liveQuery(['sqm', 'rtt', every], getCakeRtt, every),
};
