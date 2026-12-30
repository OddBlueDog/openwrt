// The varying lines as the daemon last had them, and the readings of the two
// minutes before, kept here while the page is open: the router keeps none.
import { useState } from 'react';
import { useLive } from '@/lib/query/use-live';
import type { AutorateLine } from './api';
import { sqmQueries, VARYING_MS } from './queries';

export interface VaryingReading {
  /** When it came, epoch ms. */
  at: number;
  lines: readonly AutorateLine[];
}

/** Seconds between two readings, and how many are kept. */
export const VARYING_STEP = VARYING_MS / 1000;
export const VARYING_SLOTS = 60;

const NONE: readonly VaryingReading[] = [];

/** The readings, newest last; none unless `on`. */
export function useVarying(on: boolean): readonly VaryingReading[] {
  const { data, at } = useLive({ ...sqmQueries.autorate(on), enabled: on });
  const [readings, setReadings] = useState(NONE);
  if (!on) {
    if (readings.length > 0) setReadings(NONE);
  } else if (at !== undefined && at !== readings.at(-1)?.at) {
    setReadings([...readings, { at, lines: data ?? [] }].slice(-VARYING_SLOTS));
  }
  return readings;
}
