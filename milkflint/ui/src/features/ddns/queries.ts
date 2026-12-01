// What the Dynamic DNS page reads and writes (see ARCHITECTURE.md).
import { useMutation, useQueryClient, type UseMutationResult } from '@tanstack/react-query';
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import { type DdnsData, getDdnsLog, getDdnsStatus, loadDdns, syncDdns, updateDdns } from './api';
import type { DdnsStatus } from './model';

export const ddnsQueries = {
  settings: (): RouterQuery<DdnsData> => settingsQuery(['ddns', 'settings'], loadDdns),
  status: (): LiveQuery<DdnsStatus> => liveQuery(['ddns', 'status'], getDdnsStatus, 10_000),
  log: (section: string): RouterQuery<string[]> => settingsQuery(['ddns', 'log', section], () => getDdnsLog(section)),
};

/** Sync /etc/init.d/ddns after UCI edits so nothing runs when all entries are off. */
export function useSyncDdns(): UseMutationResult<Awaited<ReturnType<typeof syncDdns>>, Error, void> {
  const client = useQueryClient();
  return useMutation({
    mutationFn: syncDdns,
    onSettled: async () => {
      await Promise.all([
        client.invalidateQueries({ queryKey: ddnsQueries.settings().queryKey }),
        client.invalidateQueries({ queryKey: ddnsQueries.status().queryKey }),
      ]);
    },
  });
}

/** Force an immediate update for one DDNS service section. */
export function useUpdateDdns(): UseMutationResult<void, Error, string> {
  const client = useQueryClient();
  return useMutation({
    mutationFn: updateDdns,
    onSettled: async (_data, _err, section) => {
      await Promise.all([
        client.invalidateQueries({ queryKey: ddnsQueries.status().queryKey }),
        client.invalidateQueries({ queryKey: ddnsQueries.log(section).queryKey }),
      ]);
    },
  });
}
