// What each device is moving now, for Busiest devices (its card and its
// tile) and the traffic map: Wi-Fi devices from Home's samples (their
// stations' counters, every 2 s), wired ones from the bytes of their
// connections through the router (the Connections widget's summary, every
// 10 s or so, slower when reading it costs more). Which devices Busiest
// devices lists (All, Wi-Fi, LAN) is kept in this browser.
import { useState } from 'react';
import { useLive } from '@/lib/query/use-live';
import { type ByteSample, ratesBetween } from '@/lib/rates';
import { storedValue } from '@/lib/stored';
import { pollDelay } from '../lan/connections';
import type { ConnectionsSummary } from './connections-summary';
import { type BusyDevice, busyDevices, type BusyFilter, wiredSums } from './model';
import { dashboardQueries } from './queries';
import type { Dashboard } from './use-dashboard';

const FIRST_RATE_MS = 2000;

export const busyFilter = storedValue<BusyFilter>(
  'milkflint.home.busiest',
  (v) => (v === 'wifi' || v === 'lan' ? v : 'all'),
  () => 'all',
);

type WiredRow = Parameters<typeof busyDevices>[1][number];

/** Each wired device's traffic now, from its connections through the router; asked for while `enabled`. */
export function useWiredRates(enabled: boolean): {
  rows: readonly WiredRow[];
  /** The first answer isn't in yet. */
  waiting: boolean;
  /** Not asked for, or the router couldn't say: nothing is known, which isn't the same as nothing moving. */
  unknown: boolean;
} {
  // each answer counted once, by when it came: the rates are between it and the one before
  const [sums, setSums] = useState<{
    answers: number;
    /** It couldn't say the first time: said until it can, not "measuring" at each try. */
    failed: boolean;
    at: number | undefined;
    last: Map<string, ByteSample>;
    rows: WiredRow[];
  }>(() => ({
    answers: 0,
    failed: false,
    at: undefined,
    last: new Map(),
    rows: [],
  }));
  // a rate takes two answers: the second soon after the first
  const every = (data: ConnectionsSummary | undefined): number =>
    sums.answers < 2 ? FIRST_RATE_MS : pollDelay(10_000, data?.c.cost_ms);
  const wired = useLive({ ...dashboardQueries.connections(every), enabled });
  const at = wired.at;
  if (enabled && wired.data !== undefined && at !== undefined && at !== sums.at) {
    // after a long gap (the tab was hidden) a rate would be the whole gap's, not now's: it starts again
    const again = sums.at !== undefined && at - sums.at > 3 * pollDelay(10_000, wired.data.c.cost_ms);
    const now = new Map<string, ByteSample>();
    const rows = wiredSums(wired.data.c.devices, wired.data.names).map((w) => {
      const sample: ByteSample = { kind: 'wired', down: w.received, up: w.sent, at };
      now.set(w.key, sample);
      const r = ratesBetween(again ? undefined : sums.last.get(w.key), sample, true);
      return { key: w.key, mac: w.mac, name: w.name, ip: w.ip, down: r.down, up: r.up };
    });
    setSums({ answers: again ? 1 : sums.answers + 1, failed: false, at, last: now, rows });
  } else if (enabled && sums.at === undefined && wired.error !== undefined && !sums.failed) {
    setSums({ ...sums, failed: true });
  }
  const none = sums.at === undefined;
  // one reading missed keeps the last; after two in a row it isn't what they're doing now
  const tried = wired.next === undefined ? undefined : wired.next - every(wired.data);
  const lost = wired.error !== undefined && at !== undefined && tried !== undefined && tried - at > 1.5 * every(wired.data);
  const unknown = !enabled || lost || (none && sums.failed);
  return { rows: unknown ? NONE : sums.rows, waiting: none && !unknown, unknown };
}
const NONE: readonly WiredRow[] = [];

export function useBusyDevices(d: Dashboard): {
  filter: BusyFilter;
  rows: BusyDevice[];
  /** Wired devices are asked for, and the first answer isn't in yet. */
  waiting: boolean;
} {
  const filter = busyFilter.use();
  const wired = useWiredRates(filter !== 'wifi' && d.wifiIncomplete !== true);
  return { filter, rows: busyDevices(d.clients, wired.rows, filter), waiting: wired.waiting };
}
