// The save flow every settings page uses (applyChanges in lib/api/uci.ts
// says what a save does), as a mutation: saves run one at a time across the
// whole app (rpcd stages per session, so two interleaved would mix their
// changes), and once one is applied every query is refreshed, so the page
// shows what the router now has without asking.
import { type QueryClient, useMutation, useQueryClient } from '@tanstack/react-query';
import { useCallback, useState } from 'react';
import { applyChanges, applyMove, type Change } from '@/lib/api/uci';
import { getSessionId } from '@/lib/ubus';
import { errorMessage } from '@/lib/utils';

export type ApplyState =
  | { phase: 'idle' }
  | { phase: 'applying' }
  | { phase: 'done'; nothingChanged: boolean; note?: string | undefined; title?: string | undefined }
  | { phase: 'moved'; url: string }
  | { phase: 'failed'; message: string; title?: string | undefined };

/** For a change with something worth saying once it's applied (a radar check that keeps a network off for a while). */
export interface ApplyOptions {
  note?: string;
}

/** Every UCI save shares this scope: one runs after the other, never interleaved. */
export const APPLY_SCOPE = { id: 'uci-apply' };

/**
 * How long a save waits for the pages' reads to come back before it's done.
 * They usually do well within it; a router out of reach just after the save
 * (a new Wi-Fi password, a web server restart) mustn't keep it "Applying…"
 * and the next save waiting. The reads go on after it.
 */
export const REFRESH_WAIT_MS = 2000;

/** Every save in APPLY_SCOPE must release the next one even if a read hangs. */
export async function refreshAfterApply(client: QueryClient): Promise<void> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    await Promise.race([
      client.invalidateQueries(),
      new Promise((resolve) => {
        timer = setTimeout(resolve, REFRESH_WAIT_MS);
      }),
    ]);
  } finally {
    clearTimeout(timer);
  }
}

export function useApply(onApplied?: () => void): {
  state: ApplyState;
  /** resolves with how it ended (done or failed), for a sheet that closes only once its save went through */
  apply: (changes: readonly Change[], options?: ApplyOptions) => Promise<ApplyState>;
  /** resolves with how it ended (moved or failed), for a sheet that closes only once the move went through */
  applyAndMove: (changes: readonly Change[], newUrl: string) => Promise<ApplyState>;
  reset: () => void;
} {
  const client = useQueryClient();
  // Mutations may wait behind a save all the way through signing out.
  const [session] = useState(getSessionId);
  const [state, setState] = useState<ApplyState>({ phase: 'idle' });
  const { mutateAsync: save } = useMutation({
    scope: APPLY_SCOPE,
    mutationFn: (changes: readonly Change[]) => applyChanges(changes, session),
    // its changes carry passwords: not kept once it's done
    gcTime: 0,
    // part of the save: the next one waits until the pages have what this one wrote (or REFRESH_WAIT_MS)
    onSuccess: async ({ nothingChanged }) => {
      if (!nothingChanged) await refreshAfterApply(client);
    },
  });
  const { mutateAsync: move } = useMutation({
    scope: APPLY_SCOPE,
    mutationFn: (changes: readonly Change[]) => applyMove(changes, session),
    gcTime: 0,
  });

  const apply = useCallback(
    async (changes: readonly Change[], options?: ApplyOptions): Promise<ApplyState> => {
      setState({ phase: 'applying' });
      let end: ApplyState;
      try {
        const { nothingChanged } = await save(changes);
        end = { phase: 'done', nothingChanged, note: nothingChanged ? undefined : options?.note };
        setState(end);
        if (!nothingChanged) onApplied?.();
      } catch (err) {
        end = { phase: 'failed', message: errorMessage(err) };
        setState(end);
      }
      return end;
    },
    [save, onApplied],
  );

  // Changes that move the router (new LAN address): the user continues at
  // the new address.
  const applyAndMove = useCallback(
    async (changes: readonly Change[], newUrl: string): Promise<ApplyState> => {
      let end: ApplyState;
      try {
        await move(changes);
        end = { phase: 'moved', url: newUrl };
      } catch (err) {
        end = { phase: 'failed', message: errorMessage(err) };
      }
      setState(end);
      return end;
    },
    [move],
  );

  const reset = useCallback(() => {
    setState({ phase: 'idle' });
  }, []);

  return { state, apply, applyAndMove, reset };
}
