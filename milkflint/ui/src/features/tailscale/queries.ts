// What the Tailscale page reads and does (see ARCHITECTURE.md). Signing in
// and out and the settings' saves change the status, so each asks for it
// again.
import { useMutation, type UseMutationResult, useQueryClient } from '@tanstack/react-query';
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import { check, getExitNodes, getLink, getStatus, loadTailscale, login, type LoginChoice, logout, ping } from './api';
import type { TailscaleData } from './build';
import type { CheckReply, ExitNode, PingReply, TailscaleStatus } from './model';

/** While someone is signing in the page should notice at once; after that a glance is enough. */
export function statusEvery(status: TailscaleStatus | undefined): number {
  if (status?.state === 'running') return 5000;
  return status?.state === 'off' ? 10_000 : 2000;
}

export const tailscaleQueries = {
  settings: (): RouterQuery<TailscaleData> => settingsQuery(['tailscale', 'settings'], loadTailscale),
  status: (): LiveQuery<TailscaleStatus> => liveQuery(['tailscale', 'status'], getStatus, statusEvery),
  /** the page to sign in on, while the status says one is waiting; a control server may change it */
  link: (waiting: boolean): LiveQuery<string | null> & { enabled: boolean } => ({
    ...liveQuery(['tailscale', 'link'], getLink, 5000),
    enabled: waiting,
    // the last sign-in's is no good any more
    gcTime: 0,
  }),
  /** the devices offering to be one, while one is being chosen */
  exitNodes: (): LiveQuery<ExitNode[]> => liveQuery(['tailscale', 'exit-nodes'], getExitNodes, 15_000),
};

/** Sign the router in, with a page to open or a key. */
export function useLogin(): UseMutationResult<string | null, Error, LoginChoice> {
  const client = useQueryClient();
  return useMutation({
    mutationFn: login,
    // its variables may hold an auth key: gone with the page, not kept a while after it
    gcTime: 0,
    // awaited, so it's still pending until the status says there's a page to open
    onSettled: async () => {
      client.removeQueries({ queryKey: ['tailscale', 'link'] });
      await client.invalidateQueries({ queryKey: ['tailscale', 'status'] });
    },
  });
}

export function useLogout(): UseMutationResult<void, Error, void> {
  const client = useQueryClient();
  return useMutation({
    mutationFn: logout,
    onSettled: () => client.invalidateQueries({ queryKey: ['tailscale', 'status'] }),
  });
}

export function usePing(): UseMutationResult<PingReply, Error, string> {
  return useMutation({ mutationFn: ping });
}

export function useCheck(): UseMutationResult<CheckReply, Error, void> {
  return useMutation({ mutationFn: check });
}
