// What Firmware upgrade reads and does (see ARCHITECTURE.md). The router
// runs every step and keeps where it is; the page asks once a second while
// something is under way, so a reload or a lost connection changes nothing.
// Only the upload is the page's own, and waiting for the router's restart to
// reload into the new firmware (routerHealth stays a plain call).
import { useMutation, type UseMutationResult, useQueryClient } from '@tanstack/react-query';
import { type Board, getBoard, getInfo, type SystemInfo } from '@/lib/api/system';
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import { UbusError, UbusStatus, UnreachableError } from '@/lib/ubus';
import { type RestartPhase, waitForRouterAndReload } from '../backup-reset/api';
import {
  cancelDownload,
  checkImage,
  discardImage,
  dismissLast,
  downloadPackages,
  fetchRelease,
  getChanges,
  getOwnFiles,
  getReleases,
  getStatus,
  type Install,
  startUpgrade,
  uploadImage,
} from './api';
import type { OwnFiles, Releases, Status } from './model';

/** How soon to ask again: at once while something runs, else now and then (another tab may start something). */
const pace = (s: Status | undefined): number => {
  if (s === undefined) return 2_000;
  if (s.stage === 'fetching' || s.stage === 'checking' || s.stage === 'downloading' || s.stage === 'starting') return 1_000;
  return s.retry.busy || (s.last !== null && !s.last.finished) ? 2_000 : 30_000;
};

export const upgradeQueries = {
  /** the board and the firmware it runs, every minute */
  board: (gone = false): LiveQuery<Board> & { enabled: boolean } => ({
    ...liveQuery(['upgrade', 'board'], getBoard, 60_000),
    enabled: !gone,
  }),
  /** how long the router has been up: read once, after an upgrade's reload */
  info: (): RouterQuery<SystemInfo> => settingsQuery(['upgrade', 'info'], getInfo),
  /**
   * the image, its packages and the step under way. `gone`: the router is
   * restarting, so it isn't asked: the first answer after that would end the
   * session here before the page has reloaded.
   */
  status: (gone = false): LiveQuery<Status> & { enabled: boolean } => ({
    ...liveQuery(['upgrade', 'status'], getStatus, pace),
    enabled: !gone,
  }),
  /** what this image's own packages change */
  changes: (sha256: string): RouterQuery<Awaited<ReturnType<typeof getChanges>>> =>
    settingsQuery(['upgrade', 'changes', sha256], getChanges),
  /** the user's own files, looked for once per image: none until there is one */
  ownFiles: (sha256: string | undefined): RouterQuery<OwnFiles> & { enabled: boolean } => ({
    ...settingsQuery(['upgrade', 'files', sha256 ?? ''], getOwnFiles),
    enabled: sha256 !== undefined,
  }),
};

/** A step the router takes: the page asks where it is straight after, however it went. */
function useStep<T, V>(run: (value: V) => Promise<T>): UseMutationResult<T, Error, V> {
  const client = useQueryClient();
  return useMutation({
    mutationFn: run,
    onSettled: () => client.invalidateQueries({ queryKey: upgradeQueries.status().queryKey }),
  });
}

export interface SendImage {
  file: File;
  /** how far the upload got, 0–1 */
  onProgress: (fraction: number) => void;
  signal: AbortSignal;
}

/** Send an image up (reporting how far it got) and have the router look at it. */
export function useSendImage(): UseMutationResult<void, Error, SendImage> {
  return useStep(async ({ file, onProgress, signal }: SendImage) => {
    await uploadImage(file, onProgress, signal);
    signal.throwIfAborted();
    await checkImage(file.name);
  });
}

/** Look at the image that's there again: its packages' feeds may answer now. */
export function useCheckAgain(): UseMutationResult<void, Error, void> {
  return useStep(() => checkImage());
}

/** Look for a newer release: a mutation, not a query, so nothing ever asks GitHub by itself. */
export function useReleases(): UseMutationResult<Releases, Error, void> {
  return useMutation({ mutationFn: getReleases });
}

export function useFetchRelease(): UseMutationResult<void, Error, string> {
  return useStep(fetchRelease);
}

export function useDownload(): UseMutationResult<void, Error, string[]> {
  return useStep(downloadPackages);
}

export function useCancel(): UseMutationResult<void, Error, void> {
  return useStep(cancelDownload);
}

export function useDiscardImage(): UseMutationResult<void, Error, void> {
  return useStep(discardImage);
}

export function useDismissLast(): UseMutationResult<void, Error, void> {
  return useStep(dismissLast);
}

export interface Taken {
  /** when the call ended: only a later answer can say that the upgrade stopped */
  at: number;
  /** the router's answer never came */
  lost: boolean;
}

/** No answer isn't a no: the connection went, or the router took longer than a call may. */
const unanswered = (error: unknown): boolean =>
  error instanceof UnreachableError || (error instanceof UbusError && error.code === UbusStatus.timeout);

/**
 * Hand the image to sysupgrade. A call that got no answer isn't a refusal:
 * the router may be going down already, or still be at it, so it ends as if
 * it had been taken, and the status says how it went.
 */
export function useStartUpgrade(): UseMutationResult<Taken, Error, Install> {
  const client = useQueryClient();
  return useStep(async (install: Install) => {
    let lost = false;
    try {
      await startUpgrade(install);
    } catch (error) {
      if (!unanswered(error)) {
        // it may be about one of the files, which has changed or gone since
        void client.invalidateQueries({ queryKey: ['upgrade', 'files'] });
        throw error;
      }
      lost = true;
    }
    return { at: Date.now(), lost };
  });
}

export interface Follow {
  onPhase: (phase: RestartPhase) => void;
  /** the router said it stopped before it began */
  signal: AbortSignal;
  /** whether the page is still there: if not, a router that never went down reloads nothing */
  here: () => boolean;
}

/** Wait for the router to restart, then reload the page: for whoever started the upgrade, this page or another. */
export function useFollowUpgrade(): UseMutationResult<never, Error, Follow> {
  return useMutation({
    mutationFn: ({ onPhase, signal, here }: Follow) => waitForRouterAndReload(onPhase, undefined, signal, here),
  });
}
