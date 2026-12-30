// What the Device control page reads and does (see ARCHITECTURE.md): the
// groups and devices with their firewall rules, what the router has now
// (pauses, extra time, its clock) every 15 s, and this device's own address;
// everything a card does (a pause, extra time, apps, a time limit) is set on
// the router at once.
import { useMutation, useQuery, useQueryClient, type UseMutationResult } from '@tanstack/react-query';
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import { type CatalogApp, type DcData, type DcStatus, getApps, getStatus, loadDeviceControl, whoAmI } from './api';

export const deviceControlQueries = {
  settings: (): RouterQuery<DcData> => settingsQuery(['device-control', 'settings'], loadDeviceControl),
  /** pauses, extra time, the clock, what's online and used today: every 15 s */
  status: (): LiveQuery<DcStatus> => liveQuery(['device-control', 'status'], getStatus, 15_000),
  /** the apps that can be blocked */
  apps: (): RouterQuery<CatalogApp[]> => settingsQuery(['device-control', 'apps'], getApps),
  /** this device's own address, to warn before it cuts itself off */
  me: (): RouterQuery<{ ip?: string | undefined; mac?: string | undefined }> => settingsQuery(['device-control', 'me'], whoAmI),
};

/** An app's name by its id, as the router's catalogue has it. */
export function useAppName(): (id: string) => string {
  const { data } = useQuery(deviceControlQueries.apps());
  return (id) => data?.find((a) => a.id === id)?.name ?? id;
}

/** What a card does on the router (`mutate(() => pause(macs, null))`): the status reads again after, whether it went through or not. */
export function useDeviceAction(): UseMutationResult<void, Error, () => Promise<void>> {
  const client = useQueryClient();
  return useMutation({
    mutationFn: (run: () => Promise<void>) => run(),
    onSettled: () => client.invalidateQueries({ queryKey: deviceControlQueries.status().queryKey }),
  });
}
