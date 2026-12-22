// The LAN classifier and WAN counters are independent observations. Read
// versions guard association by saved rule position, not by name or MAC.
import type { QueueRead, ReadState } from '../sqm/priority-readings';
import { type MatchHistory, recordMatches } from './priority-history';
import type { PrioritySample } from './queries';

export interface LanRead {
  at: number | undefined;
  good: number | undefined;
  state: ReadState;
  history: MatchHistory | undefined;
  generation: string | undefined;
  changed: boolean;
  status: PrioritySample | undefined;
}
export interface PriorityReadings {
  lan: LanRead;
  queues: QueueRead;
  version: number;
  saving: boolean;
}

/**
 * `expected`: this page has just saved, and the worker installs what it
 * saved a second or two later. The first answer after a save still names
 * the installation it replaces. Take the next one as the new baseline
 * rather than as a change made elsewhere.
 */
export function readLan(
  before: LanRead | undefined,
  sample: PrioritySample | undefined,
  state: ReadState,
  fresh = true,
  expected = false,
): LanRead {
  const at = sample?.at;
  const active = state === 'Ready' || state === 'Unsaved changes';
  const status = active && fresh ? sample : undefined;
  if (
    expected &&
    before?.generation !== undefined &&
    !before.changed &&
    status?.classifier_state === 'active' &&
    (status.generation ?? '') !== '' &&
    status.generation !== before.generation
  ) {
    const installed = readLan(undefined, sample, state, fresh);
    return { ...installed, good: installed.good ?? before.good };
  }
  const generation = before?.generation ?? status?.generation ?? undefined;
  const changed =
    before?.changed === true ||
    (generation !== undefined &&
      status?.generation !== undefined &&
      status.generation !== null &&
      status.generation !== generation);
  const sameBlank = (nextState: ReadState): LanRead => {
    if (
      before !== undefined &&
      before.at === at &&
      before.state === nextState &&
      before.status === status &&
      before.generation === generation &&
      before.changed === changed &&
      before.history === undefined
    )
      return before;
    return { at, good: before?.good, state: nextState, status, generation, changed, history: undefined };
  };
  if (changed || status?.classifier_state === 'off' || status?.classifier_state === 'uncertain') return sameBlank('Paused');
  if (!status || state !== 'Ready') return sameBlank(state);
  if (
    status.counters_ok === false ||
    Object.keys(status.hits).length === 0 ||
    (status.classifier_state === 'active' && (status.generation ?? '') === '')
  )
    return sameBlank('Unavailable');
  if (at === before?.at && before !== undefined)
    return before.state === 'Unsaved changes' ? sameBlank('Waiting for readings') : before;
  const history = recordMatches(before?.history, status.at, status.hits, status.bytes);
  return { at, good: at, state, status, generation, changed, history };
}
