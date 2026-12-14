// What the LAN & DHCP page reads (see ARCHITECTURE.md).
import { type QueryClient, useQueryClient } from '@tanstack/react-query';
import { useSyncExternalStore } from 'react';
import { type AddressName, loadAddressNames } from '@/lib/api/names';
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import { onSignedOut } from '@/lib/session';
import { loadLan, loadLanNetworks } from './api';
import { type Connections, getConnections } from './connections-api';
import { pollDelay } from './connections';
import { loadLeases } from './leases';
import type { LanForm } from './model';

export type Leases = Awaited<ReturnType<typeof loadLeases>>;
export type ConnectionsArgs = Parameters<typeof getConnections>[0];

export const lanQueries = {
  settings: (): RouterQuery<LanForm> => settingsQuery(['lan', 'settings'], loadLan),
  /** every other network's range, which a new address for the router stays clear of */
  networks: (): RouterQuery<Awaited<ReturnType<typeof loadLanNetworks>>> => settingsQuery(['lan', 'networks'], loadLanNetworks),
  /** who holds an address now, every 30 s */
  leases: (): LiveQuery<Leases> => liveQuery(['lan', 'leases'], loadLeases, 30_000),
  /** names for addresses, to label connections */
  addressNames: (): RouterQuery<Map<string, AddressName>> => settingsQuery(['lan', 'address-names'], loadAddressNames),
  /**
   * The connection list for what's asked (`asked`: the device, family and
   * words chosen), every 5 s or longer when the router took long to answer.
   * `args` gives the call's arguments when it's made: they depend on the last
   * answer (the device's addresses, the owners the words name), which doesn't
   * make it another read.
   */
  connections: (asked: string, args: () => ConnectionsArgs): LiveQuery<Connections> =>
    liveQuery(
      ['lan', 'connections', asked],
      () => getConnections(args()),
      (last) => pollDelay(5000, last?.cost_ms),
    ),
};

// One manual reader per session. An address filter narrows the response, but
// still costs a walk of the connection table. Closing the sheet, a different
// filter or a second click must never restart that work while it's busy.
let gates = new WeakMap<QueryClient, ReturnType<typeof snapshotGate>>();
const activeGates = new Set<ReturnType<typeof snapshotGate>>();
onSignedOut(() => {
  for (const gate of activeGates) gate.clear();
  activeGates.clear();
  gates = new WeakMap();
});

function snapshotGate() {
  let until = 0;
  let shown = 0;
  const listeners = new Set<() => void>();
  let timer: ReturnType<typeof setTimeout> | undefined;
  const remaining = () => Math.max(0, Math.ceil((until - performance.now()) / 1000));
  const stopTimer = () => {
    clearTimeout(timer);
    timer = undefined;
    activeGates.delete(gate);
  };
  const schedule = () => {
    stopTimer();
    // Only a visible countdown needs a timer. It never starts a read.
    if (listeners.size === 0 || !Number.isFinite(until)) return;
    const left = until - performance.now();
    if (left <= 0) return;
    const step = left % 1000;
    activeGates.add(gate);
    timer = setTimeout(tick, Math.max(1, step === 0 ? 1000 : step));
  };
  const tick = () => {
    const next = remaining();
    if (next !== shown) {
      shown = next;
      for (const notify of listeners) notify();
    }
    schedule();
  };
  const gate = {
    remaining,
    snapshot: () => shown,
    inFlight: () => !Number.isFinite(until),
    clear: () => {
      stopTimer();
      listeners.clear();
    },
    subscribe: (notify: () => void) => {
      shown = remaining();
      listeners.add(notify);
      schedule();
      return () => {
        listeners.delete(notify);
        if (listeners.size === 0) stopTimer();
      };
    },
    wait: (ms: number) => {
      until = performance.now() + ms;
      const next = remaining();
      if (next !== shown) {
        shown = next;
        for (const notify of listeners) notify();
      }
      schedule();
    },
  };
  return gate;
}

function gateFor(client: QueryClient) {
  let gate = gates.get(client);
  if (gate === undefined) {
    gate = snapshotGate();
    gates.set(client, gate);
  }
  return gate;
}

/** Seconds until a new manual connection read, infinity while one is running. */
export function usePriorityCooldown(): number {
  const gate = gateFor(useQueryClient());
  return useSyncExternalStore(gate.subscribe, gate.snapshot);
}

/** A single snapshot for the rule finder, never a live query. The sheet
 * owns its results. No connection addresses or rows stay in the cache. */
export async function readPrioritySnapshot(client: QueryClient, args: ConnectionsArgs): Promise<Connections> {
  const gate = gateFor(client);
  const left = gate.remaining();
  if (left > 0) {
    throw new Error(
      gate.inFlight()
        ? 'Wait for the current connection reading to finish before refreshing.'
        : 'Wait ' + String(left) + ' s before reading connections again.',
    );
  }
  gate.wait(Infinity);
  let delay = 5000;
  const key = ['lan', 'priority-snapshot'];
  const read = () => getConnections(args);
  try {
    const snapshot = await client.query({
      queryKey: key,
      queryFn: read,
      gcTime: 0,
      retry: false,
    });
    if (gates.get(client) !== gate) throw new Error('The session has changed. Read connections again.');
    if (Number.isFinite(snapshot.cost_ms)) delay = pollDelay(delay, snapshot.cost_ms);
    return snapshot;
  } finally {
    if (gates.get(client) === gate) client.removeQueries({ queryKey: key, exact: true });
    gate.wait(delay);
  }
}
