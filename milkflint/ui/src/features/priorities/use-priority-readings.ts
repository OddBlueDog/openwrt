import { useState } from 'react';
import { useLive } from '@/lib/query/use-live';
import type { QueueRead, ReadState } from '../sqm/priority-readings';
import { useReadState } from '../sqm/use-queue-readings';
import { isOn, type PriorityData } from './model';
import { type LanRead, type PriorityReadings, readLan } from './priority-readings';
import { priorityQueries } from './queries';

const reloadGrace = 15000;

/** `version`: which reading of the settings `data` is. */
export function usePriorityReadings(
  data: PriorityData,
  version: number,
  dirty: boolean,
  saving: boolean,
  queues: QueueRead,
  available = true,
): PriorityReadings {
  const enabled = available && isOn(data.form);
  const query = useLive({ ...priorityQueries.status(), enabled });
  const sample = enabled ? query.data : undefined;
  const now = useReadState(sample?.at, query.error);
  const state = saving ? 'Paused' : dirty ? 'Unsaved changes' : !enabled ? 'Paused' : now;
  const fresh = now === 'Ready';
  const [previous, store] = useState<{
    lan: LanRead;
    version: number;
    saving: boolean;
    state: ReadState;
    fresh: boolean;
    savedAt: number | undefined;
  }>();
  const reset = previous !== undefined && (previous.version !== version || previous.saving !== saving);
  // The worker starts again about a second after a save that changes its
  // plan, and procd can take a few more on a busy router.
  const savedAt = previous?.saving === true && !saving ? query.data?.at : previous?.savedAt;
  const expected = savedAt !== undefined && sample?.at !== undefined && sample.at - savedAt <= reloadGrace;
  if (previous && !reset && previous.lan.at === sample?.at && previous.fresh === fresh && previous.state === state)
    return { queues, lan: previous.lan, version, saving };
  // A successful settings refresh releases a changed generation. Discard
  // in-flight answers from before the refresh and require a new pair.
  const lan = readLan(reset ? undefined : previous?.lan, sample, reset ? 'Paused' : state, fresh, expected);
  store({ lan, version, saving, state, fresh, savedAt });
  return { queues, lan, version, saving };
}
