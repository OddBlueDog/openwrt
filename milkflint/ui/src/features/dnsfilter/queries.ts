// What the DNS filter page reads and writes (see ARCHITECTURE.md). Every
// action goes through useFilterWrite, which asks the status and the lists
// again once it went through.
import { keepPreviousData, useMutation, type UseMutationResult, useQuery, useQueryClient } from '@tanstack/react-query';
import { useEffect, useRef } from 'react';
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import { type Live, useLive } from '@/lib/query/use-live';
import {
  type Checked,
  checkName,
  type DnsFilterData,
  type DnsFilterStatus,
  getHours,
  getLastLookups,
  getRules,
  getStatus,
  getTop,
  type Hours,
  loadHousehold,
  loadSettings,
  type LastLookups,
  type RulesCheck,
  type TopList,
  type TopRow,
} from './api';
import { type LookupsView, lookupsView, type Updating } from './model';
import { everyone, type Household, type Who } from './who';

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
  household: (): RouterQuery<Household> => settingsQuery(['dnsfilter', 'household'], loadHousehold),
  /** A one-off lookup, refreshed if the user changes the rules. */
  check: (name: string, kind: string, who?: string): RouterQuery<Checked> =>
    settingsQuery(['dnsfilter', 'check', name, kind, who ?? ''], () => checkName(name, kind, who)),
  hours: (): LiveQuery<Hours> => liveQuery(['dnsfilter', 'hours'], getHours, FIGURES_MS),
  top: (list: TopList): LiveQuery<TopRow[]> => liveQuery(['dnsfilter', 'top', list], () => getTop(list), FIGURES_MS),
  /** the newest `count` lookups kept, every 10 s (30 s for more than 50); the last answer stays while more are asked for */
  recent: (count: number): LiveQuery<LastLookups> => ({
    ...liveQuery(['dnsfilter', 'recent', count], () => getLastLookups(count), count > RECENT_FAST ? 30_000 : 10_000),
    placeholderData: keepPreviousData,
  }),
};

const NO_HOUSEHOLD: Household = { networks: [], devices: [] };

/**
 * The household, and who in it has filtering of their own, by the settings
 * given (the page's). The devices' names come with a second read: until
 * then, and if it fails, their addresses stand in.
 */
export function useHousehold(): { household: Household; milkflint: DnsFilterData['sections']; who: Who[] } {
  const milkflint = useQuery(dnsFilterQueries.settings()).data?.sections ?? [];
  const household = useQuery(dnsFilterQueries.household()).data ?? NO_HOUSEHOLD;
  return { household, milkflint, who: everyone(milkflint, household.devices) };
}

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
 * older router may only report the index checksum.
 */
export function useAfterRound(updating: Updating | null | undefined, index: string | null | undefined): void {
  const client = useQueryClient();
  const was = useRef<Updating | null>(updating ?? null);
  const serving = useRef(index);
  useEffect(() => {
    const now = updating ?? null;
    // An update can finish entirely between polls. The active checksum
    // also changes on fallback, which can change the displayed verdict.
    const changed = index !== undefined && serving.current !== undefined && index !== serving.current;
    if (changed) void client.invalidateQueries({ queryKey: ['dnsfilter', 'check'] });
    if ((was.current !== null || changed) && now === null) {
      void client.invalidateQueries({ queryKey: ['dnsfilter', 'settings'] });
    }
    if (index !== undefined) serving.current = index;
    was.current = now;
  }, [updating, index, client]);
}

/** Whether the filter is answering the devices' lookups now; undefined until its status is read. */
export function useFiltering(): boolean | undefined {
  const { data } = useLive(dnsFilterQueries.statusEvery15s());
  return data === undefined ? undefined : data.enabled && data.front !== null && data.state?.redirect === true;
}

/** An action (`mutateAsync(() => pause(600))`): the status and the lists are read again once it went through. */
export function useFilterWrite<R = unknown>(): UseMutationResult<R, Error, () => Promise<R>> {
  const client = useQueryClient();
  return useMutation({
    mutationFn: (write: () => Promise<R>) => write(),
    onSuccess: () => client.invalidateQueries({ queryKey: ['dnsfilter'] }),
  });
}
