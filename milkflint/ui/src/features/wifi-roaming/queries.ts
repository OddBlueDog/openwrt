// What the Wi-Fi roaming page reads and writes (see ARCHITECTURE.md).
import { useMutation, useQueryClient, type UseMutationResult } from '@tanstack/react-query';
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import { getRoamingStatus, loadRoaming, type RoamingData, syncRoaming } from './api';
import type { RoamingStatus } from './model';

export const roamingQueries = {
  settings: (): RouterQuery<RoamingData> => settingsQuery(['wifi-roaming', 'settings'], loadRoaming),
  status: (): LiveQuery<RoamingStatus> => liveQuery(['wifi-roaming', 'status'], getRoamingStatus, 10_000),
};

/** Reload Wi-Fi and sync /etc/init.d/usteer after saving roaming settings. */
export function useSyncRoaming(): UseMutationResult<Awaited<ReturnType<typeof syncRoaming>>, Error, void> {
  const client = useQueryClient();
  return useMutation({
    mutationFn: syncRoaming,
    onSettled: async () => {
      await Promise.all([
        client.invalidateQueries({ queryKey: roamingQueries.settings().queryKey }),
        client.invalidateQueries({ queryKey: roamingQueries.status().queryKey }),
      ]);
    },
  });
}
