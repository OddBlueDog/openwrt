import { tx } from '@/i18n/core';
// Smart Queue's advanced settings: what sqm-scripts and CAKE take for the
// internet port's queue, as LuCI has them, in one sheet. Each direction's
// CAKE keywords (sqm's iqdisc_opts for the download, eqdisc_opts for the
// upload) are read into settings by group, since CAKE takes the last of a
// group ("diffserv3 ... besteffort" is besteffort); keywords no setting
// covers stay as Other options. A save writes only what changed: an
// unchanged group keeps its place and its words in the opts, and an
// unchanged sqm option isn't written.
//
// sqm-scripts gives CAKE "diffserv3 nat" in both directions, then
// piece_of_cake.qos adds besteffort, layer_cake.qos besteffort on the
// download while squash_ingress is on (its default), and both add wash to
// the download while squash_dscp is on (its default). The opts come last.
// The fq_codel-only options (limits, targets, ECN) don't apply to CAKE.
//
// The sheet's experimental download setting is sch_cake's module parameter,
// saved in milkflint.cake (./cake-extras.ts): it changes no sqm option, and
// takes effect without a restart.
import { z } from 'zod';
import { bool, type Change, type Section, sectionChanges, str } from '@/lib/api/uci';
import { type Priority, savedPriority } from '@/lib/steering-priority';
import { cakeExtrasOf, cakeExtrasOptions, CAKE_EXTRA_MAX, isCakeExtra } from './cake-extras';
import { takesWhole, type Whole, wholeOf, wholeValue, words } from './gso';
import { type LinkPresetDef, presetOverhead } from './model';
import { type MultiQueue, multiQueueOf, multiQueueValue, usesMultiQueue } from './multi-queue';

export type Direction = 'down' | 'up';

/** CAKE's keyword groups this sheet has a setting for */
const GROUPS = {
  diffserv: ['besteffort', 'diffserv3', 'diffserv4', 'diffserv8', 'precedence'],
  isolation: ['flowblind', 'srchost', 'dsthost', 'hosts', 'flows', 'dual-srchost', 'dual-dsthost', 'triple-isolate'],
  nat: ['nat', 'nonat'],
  wash: ['wash', 'nowash'],
  ingress: ['ingress', 'egress'],
  ackFilter: ['ack-filter', 'ack-filter-aggressive', 'no-ack-filter'],
  gso: ['split-gso', 'no-split-gso'],
  rtt: ['rtt', 'datacentre', 'lan', 'metro', 'regional', 'internet', 'oceanic', 'satellite', 'interplanetary'],
  memlimit: ['memlimit'],
  autorate: ['autorate-ingress'],
  fwmark: ['fwmark'],
  ptm: ['ptm'],
} as const;
type Group = keyof typeof GROUPS;
const GROUP_NAMES = Object.keys(GROUPS) as Group[];

/** keywords followed by a value */
const TAKES_VALUE = new Set(['rtt', 'memlimit', 'fwmark', 'mpu', 'overhead']);
/** keywords sqm-scripts writes itself: not for Other options */
const SQM_OWN = new Set(['bandwidth', 'unlimited']);

export const RTT_PRESETS = [
  'datacentre',
  'lan',
  'metro',
  'regional',
  'internet',
  'oceanic',
  'satellite',
  'interplanetary',
] as const;

const directionFields = z.object({
  /** '': the script's (see scriptTins) */
  diffserv: z.string(),
  /** '': CAKE's own, triple-isolate */
  isolation: z.string(),
  /** '': sqm's, nat */
  nat: z.custom<'' | 'nat' | 'nonat'>(),
  /** '': the default (the download's follows squash_dscp, the upload's doesn't wash) */
  wash: z.custom<'' | 'wash' | 'nowash'>(),
  /** '': CAKE's egress mode; ingress counts the download's drops towards the speed */
  ingress: z.custom<'' | 'ingress' | 'egress'>(),
  ackFilter: z.custom<'' | 'ack-filter' | 'ack-filter-aggressive' | 'no-ack-filter'>(),
  /** '': CAKE's (split) */
  gso: z.custom<'' | 'split-gso' | 'no-split-gso'>(),
  /** '': CAKE's 100 ms; a preset's name, or a time ("50ms") */
  rtt: z.string(),
  /** '': CAKE's own */
  memlimit: z.string(),
  autorate: z.boolean(),
  fwmark: z.string(),
  ptm: z.boolean(),
  /** the keywords no setting covers, as typed */
  extra: z.string(),
});

export type DirectionForm = z.infer<typeof directionFields>;

const advancedFields = z.object({
  down: directionFields,
  up: directionFields,
  /** whether the download's CAKE takes GRO packets whole (./gso.ts); manages its gso group */
  whole: z.custom<Whole>(),
  /** multi-queue CAKE for the download (./multi-queue.ts): sqm's use_mq and milkflint.cake.multi_queue */
  multiQueue: z.custom<MultiQueue>(),
  /** experimental: how far ahead of the shaper a new flow's packet may go, µs; '' off (milkflint.cake.sparse_ahead) */
  sparseAhead: z.string(),
  /** how late the shaper may send, so that packets leave together, µs; '' 0 (milkflint.cake.wake_slack) */
  wakeSlack: z.string(),
  /** ifb hands a shaped download back straight from CAKE's dequeue (milkflint.cake.ifb_direct, "0" off) */
  ifbDirect: z.boolean(),
  script: z.string(),
  /** squash_dscp: the download's CAKE clears DSCP marks (sqm's default) */
  squashDscp: z.boolean(),
  /** squash_ingress: the download's CAKE ignores DSCP for its tins (sqm's default) */
  squashIngress: z.boolean(),
  linklayer: z.string(),
  overhead: z.string(),
  /** tcMPU; '' unset */
  mpu: z.string(),
  /** linklayer_adaptation_mechanism; '' unset (default: CAKE's own for CAKE) */
  llam: z.string(),
  /** tcMTU, tcTSIZE: tc_stab's; '' unset */
  mtu: z.string(),
  tsize: z.string(),
  /** use_mq_egress: '' like the download (use_mq) */
  mqEgress: z.custom<'' | '1' | '0'>(),
  debug: z.boolean(),
  /** verbosity; '' sqm's (5) */
  verbosity: z.string(),
});

export type AdvancedForm = z.infer<typeof advancedFields>;

/** Every field of the sheet's form, by name. */
export const advancedFieldNames = advancedFields.keyof().options;

export interface AdvancedData {
  form: AdvancedForm;
  section: string;
  /**
   * the device it shapes; the download's CAKE is on its ifb. Where the queue
   * has no interface saved, the one the Smart Queue page shows for it (sqmData's)
   */
  device: string;
  queue: Section;
  milkflint: Section[];
  downloadKbit: number;
  uploadKbit: number;
  /** use_mq as saved; the form's multiQueue gives the same at this speed until it's changed */
  useMq: boolean;
  /** Keep devices' priorities on downloads sets squash_dscp and squash_ingress */
  dscpRestore: boolean;
  /** the internet connection is PPPoE: Automatic multi-queue's threshold is its (./multi-queue.ts) */
  pppoe: boolean;
  /** Performance Tuning's priority: Automatic's thresholds go with it (@/lib/steering-priority) */
  priority: Priority;
}

interface Item {
  group: Group | 'extra';
  words: string[];
}

const groupOf = (word: string): Group | undefined => GROUP_NAMES.find((g) => (GROUPS[g] as readonly string[]).includes(word));

/** opts as items: a keyword with its value, by group */
function itemsOf(opts: string | undefined): Item[] {
  const w = words(opts);
  const items: Item[] = [];
  for (let i = 0; i < w.length; i++) {
    const word = w[i] ?? '';
    const takes = TAKES_VALUE.has(word) && i + 1 < w.length;
    items.push({ group: groupOf(word) ?? 'extra', words: takes ? [word, w[++i] ?? ''] : [word] });
  }
  return items;
}

/** a direction's settings from its opts: the last of each group, as CAKE takes it */
export function directionOf(opts: string | undefined): DirectionForm {
  const items = itemsOf(opts);
  const last = (g: Group): string[] | undefined => items.findLast((i) => i.group === g)?.words;
  const one = (g: Group): string => last(g)?.[0] ?? '';
  const value = (g: Group): string => last(g)?.[1] ?? '';
  const rtt = last('rtt');
  return {
    diffserv: one('diffserv'),
    isolation: one('isolation'),
    nat: one('nat') as DirectionForm['nat'],
    wash: one('wash') as DirectionForm['wash'],
    ingress: one('ingress') as DirectionForm['ingress'],
    ackFilter: one('ackFilter') as DirectionForm['ackFilter'],
    gso: one('gso') as DirectionForm['gso'],
    rtt: rtt === undefined ? '' : rtt[0] === 'rtt' ? (rtt[1] ?? '') : (rtt[0] ?? ''),
    memlimit: value('memlimit'),
    autorate: last('autorate') !== undefined,
    fwmark: value('fwmark'),
    ptm: last('ptm') !== undefined,
    extra: items
      .filter((i) => i.group === 'extra')
      .flatMap((i) => i.words)
      .join(' '),
  };
}

/** a group's words for a direction's settings */
function groupWords(d: DirectionForm, g: Group): string[] {
  switch (g) {
    case 'rtt':
      return d.rtt === '' ? [] : (RTT_PRESETS as readonly string[]).includes(d.rtt) ? [d.rtt] : ['rtt', d.rtt];
    case 'memlimit':
      return d.memlimit === '' ? [] : ['memlimit', d.memlimit];
    case 'fwmark':
      return d.fwmark === '' ? [] : ['fwmark', d.fwmark];
    case 'autorate':
      return d.autorate ? ['autorate-ingress'] : [];
    case 'ptm':
      return d.ptm ? ['ptm'] : [];
    case 'diffserv':
    case 'isolation':
    case 'nat':
    case 'wash':
    case 'ingress':
    case 'ackFilter':
    case 'gso':
      return d[g] === '' ? [] : [d[g]];
  }
}

/**
 * The direction's opts with the changed settings: a changed group's words
 * go (all of them) and its new ones go at the end; the rest stay as they
 * were. undefined: nothing changed.
 */
export function optsWith(current: string | undefined, was: DirectionForm, now: DirectionForm): string | undefined {
  let items = itemsOf(current);
  let changed = false;
  for (const g of GROUP_NAMES) {
    const wanted = groupWords(now, g);
    if (wanted.join(' ') === groupWords(was, g).join(' ')) continue;
    changed = true;
    items = items.filter((i) => i.group !== g);
    if (wanted.length > 0) items.push({ group: g, words: wanted });
  }
  if (words(now.extra).join(' ') !== words(was.extra).join(' ')) {
    changed = true;
    items = [...items.filter((i) => i.group !== 'extra'), { group: 'extra', words: words(now.extra) }];
  }
  return changed ? items.flatMap((i) => i.words).join(' ') : undefined;
}

/**
 * @param pppoe the internet connection is PPPoE: Automatic multi-queue's threshold is its (./multi-queue.ts)
 * @param device the queue's device, as sqmData has it (its form's): the queue's interface, or the internet connection's while none is saved
 */
export function advancedData(queue: Section, milkflint: Section[], pppoe: boolean, device: string): AdvancedData {
  const downloadKbit = Number(str(queue, 'download') ?? '0');
  const iq = str(queue, 'iqdisc_opts');
  const mqEgress = str(queue, 'use_mq_egress');
  const cake = milkflint.find((s) => s['.name'] === 'cake');
  const priority = savedPriority(milkflint);
  return {
    form: {
      down: directionOf(iq),
      up: directionOf(str(queue, 'eqdisc_opts')),
      whole: wholeOf(
        str(
          milkflint.find((s) => s['.name'] === 'gro'),
          'whole',
        ),
        iq,
        downloadKbit,
        priority,
      ),
      multiQueue: multiQueueOf(str(cake, 'multi_queue'), bool(queue, 'use_mq'), downloadKbit, pppoe, priority),
      ...cakeExtrasOf(str(cake, 'sparse_ahead'), str(cake, 'wake_slack'), str(cake, 'ifb_direct')),
      script: str(queue, 'script') ?? '',
      squashDscp: str(queue, 'squash_dscp') !== '0',
      squashIngress: str(queue, 'squash_ingress') !== '0',
      linklayer: str(queue, 'linklayer') ?? 'none',
      overhead: str(queue, 'overhead') ?? '0',
      mpu: str(queue, 'tcMPU') ?? '',
      llam: str(queue, 'linklayer_adaptation_mechanism') ?? '',
      mtu: str(queue, 'tcMTU') ?? '',
      tsize: str(queue, 'tcTSIZE') ?? '',
      mqEgress: mqEgress === '1' || mqEgress === '0' ? mqEgress : '',
      debug: bool(queue, 'debug_logging'),
      verbosity: str(queue, 'verbosity') ?? '',
    },
    section: queue['.name'],
    device,
    queue,
    milkflint,
    downloadKbit,
    uploadKbit: Number(str(queue, 'upload') ?? '0'),
    useMq: bool(queue, 'use_mq'),
    dscpRestore: str(cake, 'dscp_restore') === '1',
    pppoe,
    priority,
  };
}

/**
 * The form with a connection type's link options filled in, for a queue on
 * this device (the line tab's Fill in for): its overhead there, and CAKE's own
 * compensation. Nothing is saved until the sheet is.
 */
export function fillLinkPreset(f: AdvancedForm, p: LinkPresetDef, device: string): AdvancedForm {
  return {
    ...f,
    linklayer: p.linklayer,
    overhead: presetOverhead(p, device),
    mpu: p.mpu ?? '',
    // the presets are CAKE's own compensation
    llam: ['', 'default', 'cake'].includes(f.llam) ? f.llam : '',
    down: { ...f.down, ptm: p.ptm === true },
    up: { ...f.up, ptm: p.ptm === true },
  };
}

export type AdvancedErrors = Partial<Record<string, string>>;

/** Whether the download runs multi-queue CAKE with these settings. */
export function downloadMq(f: AdvancedForm, data: AdvancedData): boolean {
  return usesMultiQueue(data.downloadKbit, f.multiQueue, data.pppoe, data.priority);
}

const TIME = /^\d+(?:\.\d+)?(?:us|ms|s)$/;
const SIZE = /^\d+(?:\.\d+)?(?:b|k|kb|kbit|m|mb|mbit|g|gb|gbit)?$/i;
const MARK = /^(?:0x[0-9a-f]{1,8}|\d{1,10})$/i;
const int = (v: string, min: number, max: number): boolean => /^-?\d+$/.test(v) && Number(v) >= min && Number(v) <= max;

/** errors by field: "down.rtt", "overhead", ... */
/** The sheet's form and its checks, which need the queue as saved (`data`). Fields are named as the form has them: down.rtt, overhead. */
export function advancedFormSchema(data: AdvancedData): z.ZodType<AdvancedForm, AdvancedForm> {
  return advancedFields.superRefine((f, ctx) => {
    const e: AdvancedErrors = {};
    // the kernel refuses it with multi-queue CAKE, and the download then goes unshaped
    if (f.down.autorate && downloadMq(f, data)) e['down.autorate'] = tx('sqm', 'advanced.error.autorate');
    for (const dir of ['down', 'up'] as const) {
      const d = f[dir];
      if (d.rtt !== '' && !(RTT_PRESETS as readonly string[]).includes(d.rtt) && !TIME.test(d.rtt))
        e[`${dir}.rtt`] = tx('sqm', 'advanced.error.rtt');
      if (d.memlimit !== '' && !SIZE.test(d.memlimit)) e[`${dir}.memlimit`] = tx('sqm', 'advanced.error.memlimit');
      if (d.fwmark !== '' && !MARK.test(d.fwmark)) e[`${dir}.fwmark`] = tx('sqm', 'advanced.error.fwmark');
      const extra = words(d.extra);
      const taken = extra.find((w) => groupOf(w) !== undefined || SQM_OWN.has(w));
      const last = extra.at(-1);
      if (taken !== undefined)
        e[`${dir}.extra`] = SQM_OWN.has(taken)
          ? tx('sqm', 'advanced.sqmSetsItself', { taken })
          : tx('sqm', 'advanced.hasItsOwnSettingAbove', { taken });
      else if (last !== undefined && TAKES_VALUE.has(last))
        e[`${dir}.extra`] = tx('sqm', 'advanced.needsAValueAfterIt', { last });
      else if (extra.some((w) => !/^[\w.:-]+$/.test(w))) e[`${dir}.extra`] = tx('sqm', 'advanced.error.keywords');
    }
    if (!int(f.overhead, -64, 256)) e['overhead'] = tx('sqm', 'advanced.error.overhead');
    if (f.mpu !== '' && !int(f.mpu, 0, 256)) e['mpu'] = tx('sqm', 'advanced.error.mpu');
    if (f.mtu !== '' && !int(f.mtu, 0, 65535)) e['mtu'] = tx('sqm', 'advanced.error.mtu');
    if (f.tsize !== '' && !int(f.tsize, 1, 65535)) e['tsize'] = tx('sqm', 'advanced.error.tsize');
    // as cake-shaper takes them: anything else it ignores, and runs with 0
    for (const key of ['sparseAhead', 'wakeSlack'] as const)
      if (!isCakeExtra(f[key])) e[key] = tx('sqm', 'advanced.microseconds1To', { SPARSE_AHEAD_MAX: String(CAKE_EXTRA_MAX) });
    for (const [name, message] of Object.entries(e)) {
      if (message !== undefined) ctx.addIssue({ code: 'custom', path: name.split('.'), message });
    }
  });
}

/** A direction's settings as saved: the GRO choice sets the download's gso group, when CAKE doesn't already do what it gives. */
function directionWith(f: AdvancedForm, data: AdvancedData, dir: Direction): DirectionForm {
  if (dir === 'up' || f.whole === data.form.whole) return f[dir];
  const whole = takesWhole(data.downloadKbit, f.whole, data.priority);
  return whole === (data.form.down.gso === 'no-split-gso') ? f.down : { ...f.down, gso: whole ? 'no-split-gso' : '' };
}

/** The changes that save the sheet: only what changed. */
export function advancedChanges(f: AdvancedForm, data: AdvancedData): Change[] {
  const was = data.form;
  const values: Record<string, string> = {};
  const unset: string[] = [];
  const put = (option: string, value: string, wasValue: string): void => {
    if (value === wasValue) return;
    if (value === '') unset.push(option);
    else values[option] = value;
  };

  put('script', f.script, was.script);
  if (!data.dscpRestore) {
    if (f.squashDscp !== was.squashDscp) values['squash_dscp'] = f.squashDscp ? '1' : '0';
    if (f.squashIngress !== was.squashIngress) values['squash_ingress'] = f.squashIngress ? '1' : '0';
    // LuCI keeps these only in its advanced mode: without it, its next save drops them
    if (('squash_dscp' in values || 'squash_ingress' in values) && str(data.queue, 'qdisc_advanced') !== '1')
      values['qdisc_advanced'] = '1';
  }
  put('linklayer', f.linklayer, was.linklayer);
  put('overhead', f.overhead, was.overhead);
  put('tcMPU', f.mpu, was.mpu);
  put('linklayer_adaptation_mechanism', f.llam, was.llam);
  put('tcMTU', f.mtu, was.mtu);
  put('tcTSIZE', f.tsize, was.tsize);
  // LuCI shows these only in its advanced link-layer mode
  if (Object.keys(values).some((k) => ['tcMPU', 'linklayer_adaptation_mechanism', 'tcMTU', 'tcTSIZE'].includes(k)))
    values['linklayer_advanced'] = '1';
  // as the page wrote it: use_mq for what the choice gives at this speed, the choice itself in milkflint
  if (f.multiQueue !== was.multiQueue) values['use_mq'] = downloadMq(f, data) ? '1' : '0';
  put('use_mq_egress', f.mqEgress, was.mqEgress);
  if (f.debug !== was.debug) values['debug_logging'] = f.debug ? '1' : '0';
  put('verbosity', f.verbosity, was.verbosity);

  for (const [key, dir] of [
    ['iqdisc_opts', 'down'],
    ['eqdisc_opts', 'up'],
  ] as const) {
    const opts = optsWith(str(data.queue, key), was[dir], directionWith(f, data, dir));
    if (opts === undefined) continue;
    if (opts !== '') {
      values[key] = opts;
      // LuCI shows these options only in its advanced mode
      for (const mode of ['qdisc_advanced', 'qdisc_really_really_advanced'])
        if (str(data.queue, mode) !== '1') values[mode] = '1';
    } else if (str(data.queue, key) !== undefined) {
      unset.push(key);
    }
  }

  const changes: Change[] = [];
  if (Object.keys(values).length > 0) changes.push({ op: 'set', config: 'sqm', section: data.section, values });
  if (unset.length > 0) changes.push({ op: 'unset', config: 'sqm', section: data.section, options: unset });
  if (f.whole !== was.whole) changes.push(...sectionChanges('milkflint', data.milkflint, 'gro', { whole: wholeValue(f.whole) }));
  // milkflint.cake: the multi-queue choice, and sch_cake's and ifb's own settings, each only when it changed
  const extras = cakeExtrasOptions(f);
  const cake: Record<string, string | undefined> = {
    ...(f.multiQueue === was.multiQueue ? {} : { multi_queue: multiQueueValue(f.multiQueue) }),
    ...(f.sparseAhead === was.sparseAhead ? {} : { sparse_ahead: extras.sparse_ahead }),
    ...(f.wakeSlack === was.wakeSlack ? {} : { wake_slack: extras.wake_slack }),
    ...(f.ifbDirect === was.ifbDirect ? {} : { ifb_direct: extras.ifb_direct }),
  };
  if (Object.keys(cake).length > 0) changes.push(...sectionChanges('milkflint', data.milkflint, 'cake', cake));
  return changes;
}

/** the tins a script gives a direction when its opts don't choose */
export function scriptTins(script: string, dir: Direction, squashIngress: boolean): string {
  if (script === 'layer_cake.qos') return dir === 'down' && squashIngress ? 'besteffort' : 'diffserv3';
  return 'besteffort';
}

/**
 * What sqm-scripts gives tc for a direction's CAKE with these settings, as
 * its piece_of_cake.qos and layer_cake.qos build it: the qdisc and its
 * arguments, without the device.
 */
export function cakeArgs(f: AdvancedForm, data: AdvancedData, dir: Direction): string[] {
  const c = cakeCommand(f, data, dir);
  return [...c.sqm, ...c.opts];
}

/** value, or sqm-scripts' default when it's unset */
const or = (value: string, fallback: string): string => (value === '' ? fallback : value);

/** cakeArgs in two parts: what sqm-scripts puts first, then the direction's opts */
export function cakeCommand(f: AdvancedForm, data: AdvancedData, dir: Direction): { sqm: string[]; opts: string[] } {
  const down = dir === 'down';
  const mq = down || f.mqEgress === '' ? downloadMq(f, data) : f.mqEgress === '1';
  const kbit = down ? data.downloadKbit : data.uploadKbit;
  const llam = f.llam === '' || f.llam === 'default' ? 'cake' : f.llam;
  const stab =
    llam === 'tc_stab' && f.linklayer !== 'none'
      ? [
          'stab',
          'mtu',
          or(f.mtu, '2047'),
          'tsize',
          or(f.tsize, '512'),
          'mpu',
          or(f.mpu, '0'),
          'overhead',
          f.overhead,
          'linklayer',
          f.linklayer,
        ]
      : [];
  const lla =
    llam === 'cake' && f.linklayer !== 'none'
      ? [...(f.linklayer === 'atm' ? ['atm'] : []), 'overhead', f.overhead, 'mpu', or(f.mpu, '0')]
      : [];
  const script = ['diffserv3', 'nat'];
  if (f.script !== 'layer_cake.qos') script.push('besteffort');
  else if (down && f.squashIngress) script.push('besteffort');
  if (down && f.squashDscp) script.push('wash');
  const current = str(data.queue, down ? 'iqdisc_opts' : 'eqdisc_opts');
  const opts = words(optsWith(current, data.form[dir], directionWith(f, data, dir)) ?? current);
  return { sqm: [...stab, mq ? 'cake_mq' : 'cake', 'bandwidth', `${String(kbit)}kbit`, ...lla, ...script], opts };
}

/** What CAKE does with these arguments: the last of each group, or CAKE's default */
export function cakeEffect(args: readonly string[]): Record<Exclude<Group, 'memlimit' | 'fwmark' | 'ptm' | 'autorate'>, string> {
  const last = (g: Group, fallback: string): string =>
    args.findLast((w) => (GROUPS[g] as readonly string[]).includes(w)) ?? fallback;
  const rttAt = args.findLastIndex((w) => (GROUPS.rtt as readonly string[]).includes(w));
  const rttWord = args[rttAt];
  return {
    diffserv: last('diffserv', 'diffserv3'),
    isolation: last('isolation', 'triple-isolate'),
    nat: last('nat', 'nonat'),
    wash: last('wash', 'nowash'),
    ingress: last('ingress', 'egress'),
    ackFilter: last('ackFilter', 'no-ack-filter'),
    gso: last('gso', 'split-gso'),
    rtt: rttWord === undefined ? '100ms' : rttWord === 'rtt' ? (args[rttAt + 1] ?? '100ms') : rttWord,
  };
}
