import { tx } from '@/i18n/core';
// The Traffic priorities page's settings and the UCI changes a save makes.
// They work with or without Smart Queue. While it has a queue for the
// internet, a save sets that queue up to sort by mark too (../sqm/managed.ts).
import { z } from 'zod';
import { type Change, sectionChanges } from '@/lib/api/uci';
import { type Edits, manageQueue, priorityConflict, type QueueEdits, severalQueuesText } from '../sqm/managed';
import { hardwareOffloadOff, multiQueueEdits, queueChanges, type SqmData, sqmData, type SqmSources } from '../sqm/model';
import {
  LINE_DOWN,
  lineKbit,
  prioritiesOf,
  priorityFields,
  type PriorityForm,
  SWARM,
  swarmKbit,
  swarmPeers,
  trustProblem,
} from './priorities';
import { priorityContext, type PriorityContext } from './priority-context';
import { libraryProblem, rulesProblem } from './priority-presets';

export type { PriorityForm } from './priorities';

export interface PriorityData {
  form: PriorityForm;
  /** Smart Queue as saved */
  sqm: SqmData;
  context: PriorityContext;
}

/** The page's data from the router's configs. */
export function priorityData(sources: SqmSources): PriorityData {
  const sqm = sqmData(sources);
  return {
    form: {
      ...prioritiesOf(sources.milkflint).fields,
      repair: false,
      multiQueue: sqm.form.multiQueue,
      offloadOff: false,
    },
    sqm,
    context: priorityContext(sources, sqm.form.enabled && !priorityConflict(sqm)),
  };
}

/** Whether the priorities are on, in either way. */
export function isOn(f: Pick<PriorityForm, 'automatic' | 'custom'>): boolean {
  return f.automatic || f.custom;
}

/** Whether Smart Queue's download limit is there for large downloads to be judged against. */
export function queueHasSpeed(sqm: SqmData): boolean {
  return sqm.form.enabled && Number(sqm.form.downloadMbit) > 0;
}

/** Why a draft can't be saved with the priorities on while several queues could be the internet's. */
export function severalIssue(sqm: SqmData, draft: Pick<PriorityForm, 'automatic' | 'custom'>): string | undefined {
  const { several, othersShape } = sqm.priorities;
  return several && (sqm.form.enabled || othersShape) && isOn(draft) ? severalQueuesText() : undefined;
}

export type PriorityErrors = Partial<Record<'rules' | 'p2pPeers' | 'p2pMinMbit' | 'lineMbit', string>>;

/** The page's form and its checks, which need the settings as saved (`data`). */
export function priorityFormSchema(data: PriorityData): z.ZodType<PriorityForm, PriorityForm> {
  return z.object(priorityFields).superRefine((f, ctx) => {
    const e: PriorityErrors = {};
    if (f.automatic && f.p2p !== 'off') {
      // a swarm's size and pace, checked when changed (as saved, they were the worker's to accept)
      if (f.p2pPeers !== data.form.p2pPeers && swarmPeers(f.p2pPeers) === undefined)
        e.p2pPeers = tx('priorities', 'model.aWholeNumberFromTo', { min: String(SWARM.peers.min), max: String(SWARM.peers.max) });
      if (f.p2pMinMbit !== data.form.p2pMinMbit && swarmKbit(f.p2pMinMbit) === undefined)
        e.p2pMinMbit = tx('priorities', 'model.fromToMbitS', {
          value: String(SWARM.kbit.min / 1000),
          value2: String(SWARM.kbit.max / 1000),
        });
    }
    // the worker reads it whatever is on
    if (isOn(f) && f.lineMbit !== '' && lineKbit(f.lineMbit) === undefined)
      e.lineMbit = tx('priorities', 'model.enterYourDownloadSpeedInMbitS');
    if (isOn(f)) {
      const { invalid } = prioritiesOf(data.sqm.milkflint);
      const edited = f.rules !== data.form.rules && JSON.stringify(f.rules) !== JSON.stringify(data.form.rules);
      const checkCustom = f.custom || edited || JSON.stringify(f.presets) !== JSON.stringify(data.form.presets);
      const trustError = trustProblem(f.trustExceptions);
      if (invalid.shared || (f.automatic && invalid.automatic) || (checkCustom && invalid.custom))
        e.rules = tx('priorities', 'model.invalidSavedPrioritiesCheckMilkflintPrioritiesBefore');
      else if (trustError !== undefined) e.rules = trustError;
      else if (checkCustom) {
        const problem = rulesProblem(f.rules) ?? libraryProblem(f.presets);
        if (problem !== undefined)
          e.rules = f.custom ? problem : tx('priorities', 'model.turnOnCustomRulesAndPresetsTo') + problem;
      }
    }
    for (const [path, message] of Object.entries(e)) ctx.addIssue({ code: 'custom', path: [path], message });
  });
}

/** The changes that save the form: only what changed, as milkflint.priorities has it, and what goes with it in the queue. */
export function toChanges(f: PriorityForm, data: PriorityData): Change[] {
  const { sqm } = data;
  const was = data.form;
  const active = isOn(f);
  const wasActive = isOn(was);
  const edits: QueueEdits = { values: {}, unset: [], cake: {} };
  const options: Edits = {};
  if (active || wasActive) options['enabled'] = active ? '1' : '0';
  if (active) {
    if (!wasActive || f.automatic !== was.automatic || f.custom !== was.custom) {
      options['automatic'] = f.automatic ? '1' : '0';
      options['custom'] = f.custom ? '1' : '0';
    }
    if (f.automatic) {
      Object.assign(options, { p2p: f.p2p, downloads: f.downloads });
      // the swarm's size and pace: written when changed, and only when not the usual
      const peers = swarmPeers(f.p2pPeers);
      const kbit = swarmKbit(f.p2pMinMbit);
      if (f.p2pPeers !== was.p2pPeers && peers !== undefined)
        options[SWARM.peers.option] = peers === SWARM.peers.usual ? undefined : String(peers);
      if (f.p2pMinMbit !== was.p2pMinMbit && kbit !== undefined)
        options[SWARM.kbit.option] = kbit === SWARM.kbit.usual ? undefined : String(kbit);
    }
    if (f.lineMbit !== was.lineMbit) {
      const kbit = lineKbit(f.lineMbit);
      options[LINE_DOWN] = kbit === undefined ? undefined : String(kbit);
    }
    if (was.trustDevices !== f.trustDevices) options['trust_devices'] = f.trustDevices ? '1' : '0';
    if (was.watchPriority !== f.watchPriority) options['watch_priority'] = f.watchPriority ? '1' : '0';
    if (JSON.stringify(was.trustExceptions) !== JSON.stringify(f.trustExceptions))
      options['trust_exceptions'] = f.trustExceptions.length > 0 ? JSON.stringify(f.trustExceptions) : undefined;
    if (JSON.stringify(was.presets) !== JSON.stringify(f.presets))
      options['presets'] = f.presets.length === 0 ? undefined : JSON.stringify(f.presets);
    if (JSON.stringify(was.rules) !== JSON.stringify(f.rules)) options['rules'] = JSON.stringify(f.rules);
  }
  if (f.multiQueue !== was.multiQueue) multiQueueEdits(sqm, edits, f.multiQueue);
  // which of several queues is the internet's isn't guessed: they stay as they are
  if (!active || !sqm.priorities.several) {
    const { section, device } = sqm.form;
    Object.assign(
      options,
      manageQueue(sqm, edits, {
        on: active,
        repair: f.repair,
        queue: section === undefined ? undefined : { name: section, device },
      }),
    );
  }
  return [
    ...queueChanges(sqm.form.section, edits),
    ...sectionChanges('milkflint', sqm.milkflint, 'priorities', options),
    ...sectionChanges('milkflint', sqm.milkflint, 'cake', edits.cake),
    ...(f.offloadOff ? hardwareOffloadOff(sqm) : []),
  ];
}
