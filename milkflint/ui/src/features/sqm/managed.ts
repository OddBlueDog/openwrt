// Traffic priorities (../priorities) is a page of its own and works without
// Smart Queue. While it's on, though, the internet's queue has to sort by
// mark, so it sets some of that queue's options and remembers what they were.
// Both pages' saves come through here: whichever is saved first, and
// whichever is turned on or off later, the two leave the queue the same way.
import { z } from 'zod';
import { bool, type Section, str } from '@/lib/api/uci';
import { withOpts, words } from './gso';
import type { SqmData } from './model';

/** Traffic priorities as saved, as far as the internet's queue is concerned. */
export interface Priorities {
  /** on, automatic or custom */
  on: boolean;
  /** it has set this queue up, so its settings name one */
  attached: boolean;
  /**
   * More than one queue that could be the internet's: Your line edits the
   * first, as it always has. Traffic priorities ties its settings to one
   * queue, and can't tell which.
   */
  several: boolean;
  /** one of the others is on */
  othersShape: boolean;
  /** its settings name another queue than the internet's */
  issue: string | undefined;
}

const section = (milk: readonly Section[] | undefined): Section | undefined => milk?.find((s) => s['.name'] === 'priorities');

// A list that isn't empty. One that can't be read counts too, as it's there.
function filled(s: Section | undefined, option: string): boolean {
  if (s?.[option] === undefined) return false;
  const text = str(s, option);
  if (text === undefined) return true;
  try {
    const value: unknown = JSON.parse(text);
    return !Array.isArray(value) || value.length > 0;
  } catch {
    return true;
  }
}

/** Whether Traffic priorities is on, and in which ways, as the worker reads it. */
export function prioritiesOn(milk: readonly Section[] | undefined): { automatic: boolean; custom: boolean } {
  const s = section(milk);
  const enabled = bool(s, 'enabled');
  return {
    automatic: enabled && bool(s, 'automatic', true),
    // Older enabled configurations ran custom rules as well as recognition.
    custom: enabled && bool(s, 'custom', filled(s, 'rules') || filled(s, 'presets')),
  };
}

// Match the worker's lookup. A PPPoE move changes the device while keeping
// the queue's name. Only fall back to a device if needed.
function bindingIssue(sqm: readonly Section[], line: Section | undefined, s: Section | undefined): string | undefined {
  const name = str(s, 'queue');
  const dev = str(s, 'interface');
  // no queue at all, or none it has set up: a save sets that right
  if (line === undefined || (name === undefined && dev === undefined)) return undefined;
  const queues = sqm.filter((q) => q['.type'] === 'queue');
  const bound = queues.find((q) => q['.name'] === name) ?? queues.find((q) => dev !== undefined && str(q, 'interface') === dev);
  return bound === line
    ? undefined
    : 'Traffic priorities refer to a different or missing queue. Check milkflint.priorities and the internet queue in LuCI.';
}

/** `lines`: the queues that could be the internet's, the one this page edits first. */
export function prioritiesFor(
  sqm: readonly Section[] | undefined,
  milk: readonly Section[] | undefined,
  lines: readonly Section[],
): Priorities {
  const s = section(milk);
  const { automatic, custom } = prioritiesOn(milk);
  const on = automatic || custom;
  return {
    on,
    attached: on && (str(s, 'queue') !== undefined || str(s, 'restore') !== undefined),
    several: lines.length > 1,
    othersShape: lines.slice(1).some((q) => bool(q, 'enabled')),
    issue: on && sqm !== undefined ? bindingIssue(sqm, lines[0], s) : undefined,
  };
}

/** Why priorities can't be on together with a queue that shapes, while several could be the internet's. */
export const SEVERAL_QUEUES =
  'Several internet queues are configured, and traffic priorities work with one. Turn traffic priorities off, or check the queues’ interfaces in LuCI.';

const diffserv = ['besteffort', 'diffserv3', 'diffserv4', 'diffserv8', 'precedence'];
const wash = ['wash', 'nowash'];
const download = [...diffserv, ...wash];

/** Whether the queue has options that Traffic priorities would replace, or that keep it from working. */
export function priorityConflict(data: SqmData): boolean {
  const iq = words(data.iqdiscOpts);
  const eq = words(data.eqdiscOpts);
  const current = data.priorities.on;
  const conflicts = (w: string[]): boolean =>
    w.filter((k) => diffserv.includes(k)).at(-1) !== 'diffserv4' && (current || w.some((k) => diffserv.includes(k)));
  return (
    data.queue !== undefined &&
    (conflicts(iq) ||
      conflicts(eq) ||
      iq.filter((k) => k === 'wash' || k === 'nowash').at(-1) === 'nowash' ||
      data.squash.squash_dscp === '0' ||
      // sqm's own default clears downloads' marks before CAKE (squash_ingress
      // 1): a first save replaces it without that being anyone's choice lost
      (current && data.squash.squash_ingress === '1') ||
      (str(data.queue, 'qdisc') !== 'cake' &&
        // the worker wants cake by name; before the first save an unset one is sqm's default
        (current || str(data.queue, 'qdisc') !== undefined)) ||
      (current && (!data.form.prioritise || !data.form.restoreDscp || data.squash.squash_ingress !== '0')))
  );
}

const keys = [
  'qdisc',
  'script',
  'squash_ingress',
  'squash_dscp',
  'iqdisc_opts',
  'eqdisc_opts',
  'qdisc_advanced',
  'qdisc_really_really_advanced',
] as const;
const advancedFlags: readonly string[] = ['qdisc_advanced', 'qdisc_really_really_advanced'];
const snapshot = z.record(z.string(), z.tuple([z.string().nullable(), z.string()]));
type Snapshot = z.infer<typeof snapshot>;
/** Options a save sets, or takes out where undefined. */
export type Edits = Record<string, string | undefined>;

function recorded(s: Section | undefined): Snapshot {
  try {
    return snapshot.safeParse(JSON.parse(str(s, 'restore') ?? '{}')).data ?? {};
  } catch {
    return {};
  }
}

// Keep each LuCI choice independent, even when wash, Diffserv and unrelated
// options share a string. A repair also needs this comparison before taking
// its new snapshot, or it can lose the original mode on the next disable.
function restoredOption(key: string, current: string | undefined, [old, installed]: Snapshot[string]): string | undefined {
  if (current === installed) return old ?? undefined;
  if (key !== 'iqdisc_opts' && key !== 'eqdisc_opts') return current;
  let result = current;
  for (const managed of key === 'iqdisc_opts' ? [diffserv, wash] : [diffserv]) {
    const group = (v: string | undefined): string[] => words(v).filter((w) => managed.includes(w));
    if (group(current).join(' ') === group(installed).join(' ')) {
      const restored = withOpts(result, managed, group(old ?? undefined));
      result = restored === '' ? undefined : restored;
    }
  }
  return result;
}

/** A save's changes to the internet's queue and to milkflint.cake, which manageQueue adds to. */
export interface QueueEdits {
  values: Record<string, string>;
  unset: string[];
  cake: Edits;
}

/** What a save leaves Traffic priorities as. */
export interface Managed {
  on: boolean;
  /** put the recommended queue options back, whatever LuCI made of them */
  repair?: boolean;
  /** the internet's queue after the save; undefined: there's none */
  queue: { name: string; device: string; isNew?: boolean } | undefined;
}

/**
 * The queue's options with Traffic priorities on or off after a save, put
 * into `edits`. Returns the options of milkflint.priorities that go with
 * them: which queue it is, and exactly what was installed over what, so that
 * turning it off can respect later edits.
 */
export function manageQueue(data: SqmData, edits: QueueEdits, want: Managed): Edits {
  const { values, unset, cake } = edits;
  const { priorities } = data;
  if (!want.on && !priorities.on) return {};
  const before = recorded(section(data.milkflint));
  const pairOfRestore = before['dscp_restore'];
  const restore = str(
    data.milkflint.find((x) => x['.name'] === 'cake'),
    'dscp_restore',
  );
  if (want.on && want.queue !== undefined) {
    const { name, device, isNew = false } = want.queue;
    const options: Edits = { queue: name, interface: device };
    const attached = priorities.attached && !isNew;
    if (attached && want.repair !== true) return options;
    const saved: Snapshot = {};
    const write = (k: string, v: string): void => {
      const pos = unset.indexOf(k);
      if (pos !== -1) unset.splice(pos, 1);
      if (str(data.queue, k) === v) Reflect.deleteProperty(values, k);
      else values[k] = v;
    };
    const defaults: Record<(typeof keys)[number], string> = {
      qdisc: 'cake',
      script: 'layer_cake.qos',
      squash_ingress: '0',
      squash_dscp: '1',
      qdisc_advanced: '1',
      qdisc_really_really_advanced: '1',
      iqdisc_opts: withOpts(unset.includes('iqdisc_opts') ? '' : (values['iqdisc_opts'] ?? data.iqdiscOpts), download, [
        'diffserv4',
        'wash',
      ]),
      eqdisc_opts: withOpts(unset.includes('eqdisc_opts') ? '' : (values['eqdisc_opts'] ?? data.eqdiscOpts), diffserv, [
        'diffserv4',
      ]),
    };
    const fresh: Edits = {
      qdisc: 'cake',
      script: 'piece_of_cake.qos',
      qdisc_advanced: values['qdisc_advanced'],
      qdisc_really_really_advanced: values['qdisc_really_really_advanced'],
    };
    for (const k of keys) {
      const current = str(data.queue, k);
      const next = defaults[k];
      const base =
        k === 'iqdisc_opts' || k === 'eqdisc_opts' ? (unset.includes(k) ? undefined : (values[k] ?? current)) : current;
      const pair = before[k];
      const original =
        attached && pair !== undefined
          ? restoredOption(k, base, pair)
          : (base ?? (data.queue === undefined ? fresh[k] : undefined));
      saved[k] = [original ?? null, next];
      write(k, next);
    }
    // The queue it was with can be gone while milkflint.cake still has what went with it.
    saved['dscp_restore'] = [
      restore === '1' && (attached || pairOfRestore !== undefined) ? (pairOfRestore?.[0] ?? null) : (restore ?? null),
      '1',
    ];
    cake['dscp_restore'] = '1';
    options['restore'] = JSON.stringify(saved);
    return options;
  }

  // off, or on with no queue left to look after
  if (data.queue !== undefined) {
    const now = (k: string): string | undefined => (unset.includes(k) ? undefined : (values[k] ?? str(data.queue, k)));
    const put = (k: string, v: string | undefined): void => {
      const pos = unset.indexOf(k);
      if (pos !== -1) unset.splice(pos, 1);
      if (v === undefined || str(data.queue, k) === v) {
        Reflect.deleteProperty(values, k);
        if (v === undefined && str(data.queue, k) !== undefined) unset.push(k);
      } else values[k] = v;
    };
    for (const k of keys) {
      const pair = before[k];
      if (pair === undefined || advancedFlags.includes(k)) continue;
      const current = now(k);
      const old = restoredOption(k, current, pair);
      if (old !== current) put(k, old);
    }
    // LuCI drops queue options on its next save when the "advanced" switches
    // that show them are off: they go back only with the options as they were
    const optionsAsBefore = (['iqdisc_opts', 'eqdisc_opts'] as const).every(
      (k) => before[k] === undefined || now(k) === (before[k][0] ?? undefined),
    );
    for (const k of advancedFlags) {
      const pair = before[k];
      if (pair === undefined) continue;
      const current = now(k);
      const old = restoredOption(k, current, pair);
      if (old !== current && (optionsAsBefore || old === '1')) put(k, old);
    }
  }
  if (pairOfRestore !== undefined && restore === '1') cake['dscp_restore'] = pairOfRestore[0] ?? undefined;
  return want.on ? { queue: undefined, interface: undefined, restore: undefined } : { restore: undefined };
}
