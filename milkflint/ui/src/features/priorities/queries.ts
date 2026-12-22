// What the Traffic priorities page reads (see ARCHITECTURE.md). Smart Queue's
// queues come from its own readings (../sqm/use-queue-readings.ts).
import { loadFrameAddressNames } from '@/lib/api/names';
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import { getPriorities, getPriorityMaps, loadPriorities, type PriorityAp, type PriorityStatus } from './api';
import type { PriorityData } from './model';
import { type PriorityDevice, priorityDevices } from './priority-devices';

export type PrioritySample = PriorityStatus & { at: number };

export const priorityQueries = {
  settings: (): RouterQuery<PriorityData> => settingsQuery(['priorities', 'settings'], loadPriorities),
  maps: (): RouterQuery<PriorityAp[]> => settingsQuery(['priorities', 'maps'], getPriorityMaps),
  status: (): LiveQuery<PrioritySample> =>
    liveQuery(['priorities', 'status'], async () => ({ ...(await getPriorities()), at: performance.now() }), 2000),
  devices: (): RouterQuery<PriorityDevice[]> =>
    settingsQuery(['priorities', 'devices'], async () => priorityDevices(await loadFrameAddressNames())),
};
