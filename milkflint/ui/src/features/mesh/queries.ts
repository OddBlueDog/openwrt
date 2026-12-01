// What the Mesh page reads and writes (see ARCHITECTURE.md).
import { useMutation, useQueryClient, type UseMutationResult } from '@tanstack/react-query';
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import { getMeshStatus, loadMesh, type MeshData, syncMesh } from './api';
import type { MeshStatus } from './model';

export const meshQueries = {
  settings: (): RouterQuery<MeshData> => settingsQuery(['mesh', 'settings'], loadMesh),
  status: (): LiveQuery<MeshStatus> => liveQuery(['mesh', 'status'], getMeshStatus, 10_000),
};

/** Sync /etc/init.d/mesh11sd after saving so nothing runs when mesh is off. */
export function useSyncMesh(): UseMutationResult<Awaited<ReturnType<typeof syncMesh>>, Error, void> {
  const client = useQueryClient();
  return useMutation({
    mutationFn: syncMesh,
    onSettled: async () => {
      await Promise.all([
        client.invalidateQueries({ queryKey: meshQueries.settings().queryKey }),
        client.invalidateQueries({ queryKey: meshQueries.status().queryKey }),
      ]);
    },
  });
}
