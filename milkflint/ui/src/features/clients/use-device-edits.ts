import { tx } from '@/i18n/core';
// Saving a device's settings and forgetting devices, and how the last of
// either went: for All devices, and for Home's traffic map, which opens the
// same panel (./device-panel.tsx).
import { useQueryClient } from '@tanstack/react-query';
import { useState } from 'react';
import { type ApplyState, useApply } from '@/hooks/use-apply';
import type { Change } from '@/lib/api/uci';
import { errorMessage } from '@/lib/utils';
import { forgetDevices } from './api';
import { refreshDevices } from './queries';

export interface DeviceEdits {
  /** The last save's or removal's progress, for ApplyStatus. */
  status: ApplyState;
  busy: boolean;
  save: (changes: Change[]) => void;
  /**
   * Forgets them (their leases and neighbour entries), then saves what goes with them (a name, a limit):
   * one that answers again is left as it is, settings and all.
   */
  remove: (macs: readonly string[], changes: Change[], name?: string) => void;
}

/** What a removal's toast says: who went, and what stayed and why (answering now, or a lease dnsmasq kept: those stay listed). */
function removedState(asked: number, r: { online: string[]; kept: string[] }, name?: string): ApplyState {
  const gone = asked - r.online.length - r.kept.length;
  const notes = [
    ...(r.online.length > 0 ? [tx('clients', 'remove.online', { count: r.online.length })] : []),
    ...(r.kept.length > 0 ? [tx('clients', 'remove.kept', { count: r.kept.length })] : []),
  ];
  return {
    phase: 'done',
    nothingChanged: gone === 0,
    title:
      gone === 0
        ? tx('clients', 'useDeviceEdits.nothingRemoved')
        : name !== undefined && asked === 1
          ? tx('clients', 'useDeviceEdits.removed', { name })
          : tx('clients', 'useDeviceEdits.removedCountPluralOneOther', { count: gone }),
    note: notes.length === 0 ? undefined : notes.join(' '),
  };
}

export function useDeviceEdits(): DeviceEdits {
  // a save refreshes the list (useApply invalidates every read)
  const { state, apply } = useApply();
  const client = useQueryClient();
  // a removal's own progress, shown instead of the last save's until the next save
  const [removal, setRemoval] = useState<ApplyState>();

  const remove = async (macs: readonly string[], changes: Change[], name?: string): Promise<void> => {
    setRemoval({ phase: 'applying' });
    try {
      const r = await forgetDevices(macs);
      if (changes.length > 0 && r.online.length === 0) {
        const end = await apply(changes);
        if (end.phase === 'failed') {
          setRemoval({ ...end, title: tx('clients', 'useDeviceEdits.couldntRemoveIt') });
          return;
        }
      } else {
        await refreshDevices(client);
      }
      setRemoval(removedState(macs.length, r, name));
    } catch (err) {
      setRemoval({ phase: 'failed', title: tx('clients', 'useDeviceEdits.couldntRemove'), message: errorMessage(err) });
    }
  };

  return {
    status: removal ?? state,
    busy: state.phase === 'applying' || removal?.phase === 'applying',
    save: (changes) => {
      setRemoval(undefined);
      void apply(changes);
    },
    remove: (macs, changes, name) => void remove(macs, changes, name),
  };
}
