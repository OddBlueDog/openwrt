// What Backup & reset does (see ARCHITECTURE.md): a backup download, and the
// restart or factory reset after which the page waits for the router and
// reloads.
import { useIsMutating, useMutation, type UseMutationResult } from '@tanstack/react-query';
import { askToRestart, saveBackup, waitForRouterAndReload } from './api';

const SAVE = ['backup-reset', 'save'];

/** Save the settings to a file in the browser's downloads. */
export function useSaveBackup(): UseMutationResult<void, Error, void> {
  return useMutation({ mutationKey: SAVE, mutationFn: saveBackup });
}

/** Whether a backup is on its way: what restarts the router has to wait for it. */
export function useSavingBackup(): boolean {
  return useIsMutating({ mutationKey: SAVE }) > 0;
}

/** Restart the router, or erase everything; then wait for it to come back and reload the page. */
export function useRestart(): UseMutationResult<never, Error, 'restart' | 'reset'> {
  return useMutation({
    mutationFn: async (what: 'restart' | 'reset') => {
      await askToRestart(what);
      return waitForRouterAndReload();
    },
  });
}
