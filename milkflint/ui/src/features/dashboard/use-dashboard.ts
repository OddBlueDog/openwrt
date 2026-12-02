// Everything Home shows, kept current: the readings every POLL_MS, worked
// out into figures once per reading (keyed by when it came, so a re-render
// never adds a sample twice), seeded from the router's in-RAM history on mount
// and tab focus, with the wired devices and the board's ports read slower.
import { useQuery } from '@tanstack/react-query';
import { useState } from 'react';
import { type Live, useLive } from '@/lib/query/use-live';
import { dashboardQueries } from './queries';
import { type Carry, type Dashboard, mergeHistory, nextDashboard, seedSamples, startCarry } from './readings';

export type { CakeDirection, Client, Dashboard, Radio, Sample } from './readings';
export { HISTORY, POLL_MS } from './readings';

export function useDashboard(): Live<Dashboard> {
  const readings = useLive(dashboardQueries.readings());
  const historyQuery = useLive(dashboardQueries.history());
  const neighbors = useQuery(dashboardQueries.neighbors());
  const builtin = useQuery(dashboardQueries.builtinPorts());
  const [state, setState] = useState<{
    at: number | undefined;
    historyAt: number | undefined;
    dashboard: Dashboard | undefined;
    carry: Carry;
  }>(() => ({
    at: undefined,
    historyAt: undefined,
    dashboard: undefined,
    carry: startCarry(),
  }));

  // First figures wait for the wired devices, ports and router-side RAM history
  // (all batched into the same initial HTTP request by lib/ubus.ts).
  const ready = !neighbors.isPending && !builtin.isPending && !historyQuery.loading;
  const hasNewHistory =
    historyQuery.data !== undefined &&
    historyQuery.data !== null &&
    historyQuery.at !== undefined &&
    historyQuery.at !== state.historyAt;
  const hasNewReading = readings.data !== undefined && ready && readings.at !== state.at;

  if (hasNewReading || (hasNewHistory && state.dashboard !== undefined)) {
    let carry = state.carry;
    let historyAt = state.historyAt;
    if (hasNewHistory && historyQuery.data !== null && historyQuery.data !== undefined && historyQuery.at !== undefined) {
      const seeded = seedSamples(historyQuery.data, historyQuery.at / 1000);
      carry = { ...carry, history: mergeHistory(carry.history, seeded) };
      historyAt = historyQuery.at;
    }
    if (hasNewReading && readings.data !== undefined) {
      const next = nextDashboard(readings.data, neighbors.data ?? undefined, builtin.data ?? undefined, carry);
      setState({ at: readings.at, historyAt, dashboard: next.dashboard, carry: next.carry });
    } else if (state.dashboard !== undefined) {
      setState({
        at: state.at,
        historyAt,
        dashboard: { ...state.dashboard, history: carry.history },
        carry,
      });
    }
  }
  return {
    data: state.dashboard,
    error: readings.error,
    loading: state.dashboard === undefined && readings.error === undefined,
    refresh: readings.refresh,
    at: readings.at,
    next: readings.next,
  };
}
