// What the Smart Queue page reads (see ARCHITECTURE.md). Its live view is
// the shared network reading (hooks/use-network-live, ./live.ts), and what
// sch_cake's round-trip measurement is doing (./rtt.ts).
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import { getCakeRtt, loadSqm } from './api';
import type { SqmData } from './model';
import type { RttLive } from './rtt';

export const sqmQueries = {
  settings: (): RouterQuery<SqmData> => settingsQuery(['sqm', 'settings'], loadSqm),
  /** sch_cake's round-trip measurement now, every `every` ms */
  rtt: (every: number): LiveQuery<RttLive> => liveQuery(['sqm', 'rtt', every], getCakeRtt, every),
};
