// What the DNS filter page reads and writes (see ARCHITECTURE.md). Every
// action goes through useFilterWrite, which asks the status and the lists
// again once it went through.
import { keepPreviousData, useMutation, type UseMutationResult, useQueryClient } from '@tanstack/react-query';
import { useEffect, useRef } from 'react';
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import { type Live, useLive } from '@/lib/query/use-live';
import {
  type DnsFilterData,
  type DnsFilterStatus,
  getHours,
  getLastLookups,
  getRules,
  getStatus,
  getTop,
  type Hours,
  loadSettings,
  type LastLookups,
  type RulesCheck,
  type TopList,
  type TopRow,
} from './api';
import { type LookupsView, lookupsView, type Updating } from './model';

/** The figures change by the minute: read that often while the page is open. */
const FIGURES_MS = 60_000;

/** The last lookups shown at first, read every 10 s; more, after "Show more" (up to 2,000), every 30 s. */
const RECENT_FAST = 50;

export const dnsFilterQueries = {
  /** what the filter is doing, every 5 s on its page */
  status: (): LiveQuery<DnsFilterStatus> => liveQuery(['dnsfilter', 'status'], getStatus, 5000),
  /** the same read for Home, every 15 s: one cache with the page's */
  statusEvery15s: (): LiveQuery<DnsFilterStatus> => liveQuery(['dnsfilter', 'status'], getStatus, 15_000),
  settings: (): RouterQuery<DnsFilterData> => settingsQuery(['dnsfilter', 'settings'], loadSettings),
  rules: (): RouterQuery<{ text: string; check: RulesCheck }> => settingsQuery(['dnsfilter', 'rules'], getRules),
  hours: (): LiveQuery<Hours> => liveQuery(['dnsfilter', 'hours'], getHours, FIGURES_MS),
  top: (list: TopList): LiveQuery<TopRow[]> => liveQuery(['dnsfilter', 'top', list], () => getTop(list), FIGURES_MS),
  /** the newest `count` lookups kept, every 10 s (30 s for more than 50); the last answer stays while more are asked for */
  recent: (count: number): LiveQuery<LastLookups> => ({
    ...liveQuery(['dnsfilter', 'recent', count], () => getLastLookups(count), count > RECENT_FAST ? 30_000 : 10_000),
    placeholderData: keepPreviousData,
  }),
};

export type Lookups = Live<Hours> & {
  /** the chart, once there's an answer */
  view: LookupsView | undefined;
};

/** The hours and the chart made of them: one read for the page's chart and Home's tile and widget (read only while `enabled`). */
export function useLookups(enabled = true): Lookups {
  const live = useLive({ ...dnsFilterQueries.hours(), enabled });
  const { data, at } = live;
  return { ...live, view: data === undefined || at === undefined ? undefined : lookupsView(data, at / 1000) };
}

/**
 * Once a round of updates ends (the status's `updating` back to null), what
 * it changed is read again: the lists' results and sizes. The status that
 * said so has the new last update already (the router writes it first). An
 * older router never sends `updating`: nothing is read again.
 */
export function useAfterRound(updating: Updating | null | undefined): void {
  const client = useQueryClient();
  const was = useRef<Updating | null>(updating ?? null);
  useEffect(() => {
    const now = updating ?? null;
    if (was.current !== null && now === null) void client.invalidateQueries({ queryKey: ['dnsfilter', 'settings'] });
    was.current = now;
  }, [updating, client]);
}

/** An action (`mutateAsync(() => pause(600))`): the status and the lists are read again once it went through. */
export function useFilterWrite<R = unknown>(): UseMutationResult<R, Error, () => Promise<R>> {
  const client = useQueryClient();
  return useMutation({
    mutationFn: (write: () => Promise<R>) => write(),
    onSuccess: () => client.invalidateQueries({ queryKey: ['dnsfilter'] }),
  });
}
