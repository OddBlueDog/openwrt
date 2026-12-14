// Custom and automatic priorities share Smart Queue's single UCI change set. Record
// exactly what enabling installed so switching off can respect later edits.
import { z } from 'zod';
import { bool, type Change, type Section, sectionChanges, str } from '@/lib/api/uci';
import { maxRuleBytes, presetSchema, rule } from './priority-presets';
import { deviceKey, isSourceAddress } from './priority-devices';
export { newRule, ruleProblem, type PriorityRule } from './priority-presets';
import { withOpts, words } from './gso';
import type { SqmData, SqmForm } from './model';

export const modes = ['off', 'observe', 'background'] as const;
export const priorityFields = {
  automatic: z.boolean(),
  custom: z.boolean(),
  p2p: z.enum(modes),
  downloads: z.enum(modes),
  /** what makes peers on one local port a swarm: how many, and how fast together (Mbit/s, one way) */
  p2pPeers: z.string(),
  p2pMinMbit: z.string(),
  rules: z.array(rule),
  presets: z.array(presetSchema),
  trustDevices: z.boolean(),
  trustExceptions: z.array(z.string()),
  watchPriority: z.boolean(),
  repair: z.boolean(),
};

function readJson<T>(value: string | undefined, schema: z.ZodType<T>, maxBytes?: number): T | undefined {
  if (value === undefined) return undefined;
  // The worker checks the stored UTF-8 bytes, before JSON parsing.
  if (maxBytes !== undefined && (value.length > maxBytes || new TextEncoder().encode(value).length > maxBytes)) return undefined;
  try {
    return schema.safeParse(JSON.parse(value)).data;
  } catch {
    return undefined;
  }
}
const mode = z.enum(modes);
const defaultMode = 'background';

/**
 * A swarm's size and pace as the worker reads them (milkflint.priorities'
 * p2p_min_peers and p2p_min_kbit), with its defaults and limits.
 */
export const SWARM = {
  peers: { option: 'p2p_min_peers', usual: 10, min: 3, max: 100 },
  kbit: { option: 'p2p_min_kbit', usual: 2000, min: 100, max: 1_000_000 },
} as const;

/** The peers box as a count, or undefined when it isn't a whole number in range. */
export function swarmPeers(text: string): number | undefined {
  if (!/^\d{1,3}$/.test(text)) return undefined;
  const n = Number(text);
  return n >= SWARM.peers.min && n <= SWARM.peers.max ? n : undefined;
}

/** The Mbit/s box in kbit/s, or undefined when it isn't a number in range (to 0.1 Mbit/s). */
export function swarmKbit(text: string): number | undefined {
  if (!/^\d{1,4}(\.\d{1,3})?$/.test(text)) return undefined;
  const kbit = Math.round(Number(text) * 1000);
  return kbit >= SWARM.kbit.min && kbit <= SWARM.kbit.max ? kbit : undefined;
}

/** A saved whole number of an option, as text: its usual value when unset, undefined when it isn't one in range. */
function savedWhole(s: Section | undefined, of: (typeof SWARM)[keyof typeof SWARM]): number | undefined {
  const text = s?.[of.option];
  if (text === undefined) return of.usual;
  if (typeof text !== 'string' || !/^\d{1,7}$/.test(text)) return undefined;
  const n = Number(text);
  return n >= of.min && n <= of.max ? n : undefined;
}

export function trustProblem(values: string[]): string | undefined {
  if (values.length > 64) return 'Choose up to 64 exceptions.';
  if (values.some((s) => s.includes('/') || !isSourceAddress(s)))
    return 'Choose individual IP or MAC addresses for trust exceptions.';
  if (new Set(values.map(deviceKey)).size !== values.length) return 'Remove duplicate trust exceptions.';
  return undefined;
}

export function prioritiesOf(milk: Section[] | undefined): {
  fields: Pick<SqmForm, keyof typeof priorityFields>;
  invalid: { automatic: boolean; custom: boolean; shared: boolean };
} {
  const s = milk?.find((x) => x['.name'] === 'priorities');
  const enabled = bool(s, 'enabled');
  const automatic = enabled && bool(s, 'automatic', true);
  const rules = readJson(s?.['rules'] === undefined ? '[]' : str(s, 'rules'), z.array(rule), maxRuleBytes);
  const presets = readJson(s?.['presets'] === undefined ? '[]' : str(s, 'presets'), z.array(presetSchema));
  const exceptions = readJson(
    s?.['trust_exceptions'] === undefined ? '[]' : str(s, 'trust_exceptions'),
    z.array(z.string()),
    4096,
  );
  return {
    fields: {
      automatic,
      // Legacy enabled configurations ran custom rules as well as recognition.
      custom: enabled && bool(s, 'custom', rules?.length !== 0 || presets?.length !== 0),
      p2p: mode.safeParse(str(s, 'p2p')).data ?? defaultMode,
      downloads: mode.safeParse(str(s, 'downloads')).data ?? defaultMode,
      p2pPeers: String(savedWhole(s, SWARM.peers) ?? SWARM.peers.usual),
      p2pMinMbit: String((savedWhole(s, SWARM.kbit) ?? SWARM.kbit.usual) / 1000),
      rules: rules ?? [],
      presets: presets ?? [],
      trustDevices: bool(s, 'trust_devices', true),
      trustExceptions: exceptions ?? [],
      watchPriority: bool(s, 'watch_priority', true),
      repair: false,
    },
    invalid: {
      custom: presets === undefined || rules === undefined,
      // Match the worker's scalar options. Only omission permits a default.
      shared:
        exceptions === undefined ||
        ['enabled', 'automatic', 'custom', 'trust_devices', 'watch_priority'].some(
          (k) => s?.[k] !== undefined && s[k] !== '0' && s[k] !== '1',
        ),
      automatic:
        ['p2p', 'downloads'].some((k) => !mode.safeParse(s?.[k] ?? defaultMode).success) ||
        savedWhole(s, SWARM.peers) === undefined ||
        savedWhole(s, SWARM.kbit) === undefined,
    },
  };
}

const diffserv = ['besteffort', 'diffserv3', 'diffserv4', 'diffserv8', 'precedence'];
const wash = ['wash', 'nowash'];
const download = [...diffserv, ...wash];
export function priorityConflict(data: SqmData): boolean {
  const iq = words(data.iqdiscOpts);
  const eq = words(data.eqdiscOpts);
  const current = data.form.automatic || data.form.custom;
  const conflicts = (w: string[]): boolean =>
    w.filter((k) => diffserv.includes(k)).at(-1) !== 'diffserv4' && (current || w.some((k) => diffserv.includes(k)));
  return (
    conflicts(iq) ||
    conflicts(eq) ||
    iq.filter((k) => k === 'wash' || k === 'nowash').at(-1) === 'nowash' ||
    data.squash.squash_dscp === '0' ||
    // sqm's own default clears downloads' marks before CAKE (squash_ingress
    // 1): a first save replaces it without that being anyone's choice lost
    (current && data.squash.squash_ingress === '1') ||
    (data.queue !== undefined &&
      str(data.queue, 'qdisc') !== 'cake' &&
      // the worker wants cake by name; before the first save an unset one is sqm's default
      (current || str(data.queue, 'qdisc') !== undefined)) ||
    (current && (!data.form.prioritise || !data.form.restoreDscp || data.squash.squash_ingress !== '0'))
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
type Edits = Record<string, string | undefined>;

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

/**
 * The mode and download priorities a save with both switches off leaves:
 * what they were before priorities were turned on, unless changed since
 * (in LuCI). Undefined when nothing was recorded.
 */
export function queueAfterOff(data: SqmData): { prioritise: boolean; restoreDscp: boolean; sortDownloads: boolean } | undefined {
  const before = readJson(
    str(
      data.milkflint.find((x) => x['.name'] === 'priorities'),
      'restore',
    ),
    snapshot,
  );
  if (before === undefined) return undefined;
  const script = before['script'];
  const ingress = before['squash_ingress'];
  const current = data.squash.squash_ingress;
  const restore = before['dscp_restore'];
  return {
    prioritise:
      script === undefined
        ? data.form.prioritise
        : restoredOption('script', str(data.queue, 'script'), script) === 'layer_cake.qos',
    sortDownloads: (ingress === undefined ? current : restoredOption('squash_ingress', current, ingress)) === '0',
    restoreDscp: restore !== undefined && data.form.restoreDscp ? restore[0] === '1' : data.form.restoreDscp,
  };
}

export function priorityChanges(
  f: SqmForm,
  data: SqmData,
  values: Record<string, string>,
  unset: string[],
  cake: Edits,
): Change[] {
  const was = data.form;
  const active = f.automatic || f.custom;
  const wasActive = was.automatic || was.custom;
  if (!active && !wasActive) return [];
  const s = data.milkflint.find((x) => x['.name'] === 'priorities');
  const before = readJson(str(s, 'restore'), snapshot) ?? {};
  const saved: Snapshot = {};
  const options: Edits = { enabled: active ? '1' : '0' };
  const write = (k: string, v: string | undefined): void => {
    const pos = unset.indexOf(k);
    if (pos !== -1) unset.splice(pos, 1);
    if (v === undefined || str(data.queue, k) === v) {
      Reflect.deleteProperty(values, k);
      if (v === undefined && str(data.queue, k) !== undefined) unset.push(k);
    } else values[k] = v;
  };
  if (active) {
    Object.assign(options, { queue: f.section ?? 'wan', interface: f.device });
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
    if (was.trustDevices !== f.trustDevices) options['trust_devices'] = f.trustDevices ? '1' : '0';
    if (was.watchPriority !== f.watchPriority) options['watch_priority'] = f.watchPriority ? '1' : '0';
    if (JSON.stringify(was.trustExceptions) !== JSON.stringify(f.trustExceptions))
      options['trust_exceptions'] = f.trustExceptions.length > 0 ? JSON.stringify(f.trustExceptions) : undefined;
    if (JSON.stringify(was.presets) !== JSON.stringify(f.presets))
      options['presets'] = f.presets.length === 0 ? undefined : JSON.stringify(f.presets);
    if (JSON.stringify(was.rules) !== JSON.stringify(f.rules)) options['rules'] = JSON.stringify(f.rules);
    if (!wasActive || f.repair) {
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
          wasActive && pair !== undefined
            ? restoredOption(k, base, pair)
            : (base ?? (data.queue === undefined ? fresh[k] : undefined));
        saved[k] = [original ?? null, next];
        write(k, next);
      }
      const restore = str(
        data.milkflint.find((x) => x['.name'] === 'cake'),
        'dscp_restore',
      );
      saved['dscp_restore'] = [wasActive && restore === '1' ? (before['dscp_restore']?.[0] ?? null) : (restore ?? null), '1'];
      cake['dscp_restore'] = '1';
      options['restore'] = JSON.stringify(saved);
    }
  } else {
    options['restore'] = undefined;
    const now = (k: string): string | undefined => (unset.includes(k) ? undefined : (values[k] ?? str(data.queue, k)));
    for (const k of keys) {
      const pair = before[k];
      if (pair === undefined || advancedFlags.includes(k)) continue;
      const current = now(k);
      const restored = restoredOption(k, current, pair);
      if (restored !== current) write(k, restored);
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
      const restored = restoredOption(k, current, pair);
      if (restored !== current && (optionsAsBefore || restored === '1')) write(k, restored);
    }
    const restore = before['dscp_restore'];
    if (restore !== undefined && was.restoreDscp && f.restoreDscp === was.restoreDscp)
      cake['dscp_restore'] = restore[0] ?? undefined;
  }
  return sectionChanges('milkflint', data.milkflint, 'priorities', options);
}

export function prioritiesField(key: string): boolean {
  return key in priorityFields || key === 'prioritise' || key === 'restoreDscp';
}
