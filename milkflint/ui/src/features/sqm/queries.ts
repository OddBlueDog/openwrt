// What the Smart Queue page reads (see ARCHITECTURE.md). Its live view is
// the shared network reading (hooks/use-network-live, ./live.ts), and what
// sch_cake's round-trip measurement is doing (./rtt.ts).
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import { type AutorateLine, getAutorate, getCakeRtt, loadSqm } from './api';
import type { SqmData } from './model';
import type { RttLive } from './rtt';

export const VARYING_MS = 2_000;
/** A line turned to varying elsewhere shows within this. */
const NOT_VARYING_MS = 30_000;

export const sqmQueries = {
  settings: (): RouterQuery<SqmData> => settingsQuery(['sqm', 'settings'], loadSqm),
  /** the varying lines' speeds and delay now; `expected`: one is set to vary, and the daemon may only be starting */
  autorate: (expected = false): LiveQuery<AutorateLine[] | null> =>
    liveQuery(['sqm', 'autorate'], getAutorate, (lines) => (expected || (lines?.length ?? 0) > 0 ? VARYING_MS : NOT_VARYING_MS)),
  /** sch_cake's round-trip measurement now, every `every` ms */
  rtt: (every: number): LiveQuery<RttLive> => liveQuery(['sqm', 'rtt', every], getCakeRtt, every),
};
