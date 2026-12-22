import { useMutation, useQueryClient, type UseMutationResult } from '@tanstack/react-query';
import { type LiveQuery, liveQuery } from '@/lib/query/options';
import { upgradeQueries } from '../upgrade/queries';
import { forgetPackages, getPackageStatus, type PackageStatus, rememberPackages, restorePackages } from './api';

const pace = (s: PackageStatus | undefined): number => (s !== undefined && (s.progress.busy || s.installing) ? 2_000 : 60_000);

export const packageStatusQuery = (): LiveQuery<PackageStatus> => liveQuery(['packages', 'restore'], getPackageStatus, pace);

/** Something done with the packages an upgrade left behind: this page and the Upgrade page both show it. */
function useLeftBehind(run: (names: string[]) => Promise<void>): UseMutationResult<void, Error, string[]> {
  const client = useQueryClient();
  return useMutation({
    mutationFn: run,
    onSettled: () =>
      Promise.all(
        [packageStatusQuery().queryKey, upgradeQueries.status().queryKey].map((queryKey) =>
          client.invalidateQueries({ queryKey }),
        ),
      ),
  });
}

/** Install these again, from the router's software sources. */
export function useRestorePackages(): UseMutationResult<void, Error, string[]> {
  return useLeftBehind(restorePackages);
}

/** Take these off the list, or keep the next upgrade from putting them on it. */
export function useForgetPackages(): UseMutationResult<void, Error, string[]> {
  return useLeftBehind(forgetPackages);
}

/** Take that back, for packages that are still installed. */
export function useRememberPackages(): UseMutationResult<void, Error, string[]> {
  return useLeftBehind(rememberPackages);
}
