// What Home's UPS widget, its panel and About read (see ARCHITECTURE.md).
import type { Section } from '@/lib/api/uci';
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import { getReadings, getUps, loadSections, type RawReading, type UpsStatus } from './api';

const WITH_UPS_MS = 5_000;
/** One plugged in while Home is open shows within this. */
const WITHOUT_UPS_MS = 30_000;

export const upsQueries = {
  status: (): LiveQuery<UpsStatus | null> =>
    liveQuery(['ups', 'status'], getUps, (s) => (s === undefined || s === null ? WITHOUT_UPS_MS : WITH_UPS_MS)),
  readings: (): LiveQuery<RawReading[]> => liveQuery(['ups', 'readings'], getReadings, 10_000),
  settings: (): RouterQuery<Section[]> => settingsQuery(['ups', 'settings'], loadSections),
};
