// A shortcut carries a single selection to the next page, even if the
// originating table changes. Only an opaque ticket reaches browser history.
import { useRouter, useRouterState } from '@tanstack/react-router';
import { useCallback, useEffect, useState } from 'react';
import { pageLink } from '@/lib/router';
import { onSignedOut } from '@/lib/session';
import type { Conn } from './lan/connections-api';

export type PriorityEntry =
  | {
      kind: 'device';
      mac: string;
      name?: string | undefined;
      ips: string[];
      confirmedMac?: boolean;
      /** the Wi-Fi repeater it's behind, whose MAC its frames carry: no rule can go by the device's own, nor single it out by that one */
      behind?: { mac: string; name: string } | undefined;
      /** those of `ips` that stay the device's */
      fixed?: string[];
    }
  | { kind: 'connection'; connection: Conn; at: number }
  | { kind: 'wifi'; iface: string };

declare module '@tanstack/react-router' {
  interface HistoryState {
    priorityTicket?: number;
  }
}

let nextTicket = 0;
let pending: { ticket: number; entry: PriorityEntry; expires: number } | undefined;
function forget(): void {
  if (pending !== undefined) window.clearTimeout(pending.expires);
  pending = undefined;
}
onSignedOut(forget);

function useSendSelection(target: 'priorities' | 'wifi-driver', part?: string) {
  const router = useRouter();
  return useCallback(
    (entry: PriorityEntry) => {
      forget();
      const ticket = ++nextTicket;
      pending = { ticket, entry, expires: window.setTimeout(forget, 30_000) };
      const cancelled = () => {
        if (pending?.ticket === ticket) forget();
      };
      void router.navigate({ ...pageLink(target, part), state: { priorityTicket: ticket } }).then(() => {
        if (router.state.location.state.priorityTicket !== ticket) cancelled();
      }, cancelled);
    },
    [router, target, part],
  );
}

export function useOpenPriorities(): (entry: PriorityEntry) => void {
  return useSendSelection('priorities');
}

export function useOpenWifiMap(): (iface: string) => void {
  const open = useSendSelection('wifi-driver', 'priorities');
  return useCallback(
    (iface: string) => {
      open({ kind: 'wifi', iface });
    },
    [open],
  );
}

/** Only the first mount can pick this up. Consume after commit so React's
 * strict rendering and suspense retries can read the same selection. */
export function usePriorityEntry(): PriorityEntry | undefined {
  const ticket = useRouterState({ select: (s) => s.location.state.priorityTicket });
  const [selection] = useState(() => (pending !== undefined && pending.ticket === ticket ? pending : undefined));
  useEffect(() => {
    if (selection !== undefined && pending === selection) forget();
  }, [selection]);
  return selection?.entry;
}
