// What the USB storage page reads and writes (see ARCHITECTURE.md).
import { useMutation, useQueryClient, type UseMutationResult } from '@tanstack/react-query';
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import {
  ejectDrive,
  getFolders,
  getStatus,
  loadStorage,
  rescanMedia,
  setSharePassword,
  type StorageData,
  type StorageStatus,
} from './api';

export const storageQueries = {
  settings: (): RouterQuery<StorageData | null> => settingsQuery(['storage', 'settings'], loadStorage),
  /** the drives and the services, live: a drive plugged in shows within seconds */
  status: (): LiveQuery<StorageStatus> => liveQuery(['storage', 'status'], getStatus, 5000),
  folders: (path: string): RouterQuery<string[]> => settingsQuery(['storage', 'folders', path], () => getFolders(path)),
};

function useStatusMutation<V>(fn: (v: V) => Promise<void>, secret = false): UseMutationResult<void, Error, V> {
  const client = useQueryClient();
  return useMutation({
    mutationFn: fn,
    ...(secret && { gcTime: 0 }),
    onSettled: () => client.invalidateQueries({ queryKey: storageQueries.status().queryKey }),
  });
}

/** The sharing password. Not kept once nothing watches it: its variables hold the password. */
export const useSetSharePassword = (): UseMutationResult<void, Error, { password: string; account: string }> =>
  useStatusMutation(setSharePassword, true);

export const useEjectDrive = (): UseMutationResult<void, Error, string> => useStatusMutation(ejectDrive);

export const useRescanMedia = (): UseMutationResult<void, Error, void> => useStatusMutation(rescanMedia);
