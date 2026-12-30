// App blocks and time limits as UCI has them, in milkflint: a `devctl_apps`
// section for each set of apps blocked always or at set times
// (<target>_a<n>), and a `devctl_budget` section for a time limit
// (<target>_budget). A target is a person (devctl_xxxx) or, for app blocks
// alone, a network (net_<network>). The router reads the same options, and a
// section the sheet can't show (written by hand) is left as it is.
import { tx } from '@/i18n/core';
import { formatDurationShort } from '@/lib/format';
import type { Owned, Values, Wanted } from '@/lib/api/owned';
import { list, type Section, str } from '@/lib/api/uci';
import { chosen, parseChoice } from '../dnsfilter/choice';
import { WEEKDAYS } from '../firewall/model';
import type { DcStatus } from './api';
import {
  atText,
  type Clock,
  DAYS,
  type Day,
  type DeviceRule,
  type DeviceState,
  deviceState,
  hhmm,
  ordered,
  type Overrides,
  parseTime,
  windowError,
} from './model';

/** The times of a day something applies, on the days it starts. */
export interface Times {
  start: string;
  stop: string;
  days: Day[];
}

/** Apps blocked, always (no times) or at set times. */
export interface AppBlock {
  apps: string[];
  times: Times | undefined;
}

export const BEDTIME: Readonly<Times> = { start: '21:00', stop: '07:00', days: [...WEEKDAYS] };

/** A time limit as the sheet holds it; `on` false is none. */
export interface LimitForm {
  on: boolean;
  /** minutes, Monday to Friday; '' is no limit */
  weekday: string;
  weekend: string;
  /** counted and limited only inside `times` */
  windowed: boolean;
  times: Times;
  /** what goes when the time is spent */
  then: 'internet' | 'apps';
  apps: string[];
  count: 'active' | 'session';
}

export const NO_LIMIT: Readonly<LimitForm> = {
  on: false,
  weekday: '60',
  weekend: '120',
  windowed: false,
  times: { start: '16:00', stop: '20:00', days: [...WEEKDAYS] },
  then: 'internet',
  apps: [],
  count: 'active',
};

const APPS = 'devctl_apps';
const BUDGET = 'devctl_budget';

/** A section's times, as the router reads them; `null` without any, undefined for ones the sheet can't show. */
function readTimes(s: Section): Times | null | undefined {
  const [start, stop] = [str(s, 'start_time'), str(s, 'stop_time')];
  if (start === undefined && stop === undefined) return null;
  const [from, to] = [parseTime(start), parseTime(stop)];
  if (from === undefined || to === undefined || from === to || from % 60 !== 0 || to % 60 !== 0) return undefined;
  const named = list(s, 'weekdays').filter((name) => name !== '');
  const days = ordered(named.flatMap((name) => DAYS.find((d) => d.toLowerCase() === name.toLowerCase()) ?? []));
  // each a day's three letters: the router also takes "!" and longer names, which the sheet can't show
  if (new Set(named.map((name) => name.toLowerCase())).size !== days.length) return undefined;
  return { start: hhmm(from), stop: hhmm(to), days: named.length === 0 ? [...DAYS] : days };
}

function timesValues(t: Times | undefined): Values {
  return {
    start_time: t?.start,
    stop_time: t?.stop,
    weekdays: t === undefined || t.days.length === DAYS.length ? undefined : t.days.join(' '),
  };
}

const sectionsOf = (milkflint: readonly Section[], type: string, target: string): Section[] =>
  milkflint.filter((s) => s['.type'] === type && str(s, 'target') === target);

/** `target`'s app blocks that the sheet can show, each with its section's name. */
function readBlocks(milkflint: readonly Section[], target: string): { name: string; block: AppBlock }[] {
  return sectionsOf(milkflint, APPS, target).flatMap((s) => {
    const times = readTimes(s);
    const block = { apps: list(s, 'app'), times: times ?? undefined };
    return times === undefined || blockError(block) !== undefined ? [] : [{ name: s['.name'], block }];
  });
}

export function parseBlocks(milkflint: readonly Section[], target: string): AppBlock[] {
  return readBlocks(milkflint, target).map((b) => b.block);
}

/** `target`'s time limit, with its section's name: the first the sheet can show. */
function readLimit(milkflint: readonly Section[], target: string): { name: string; limit: LimitForm } | undefined {
  for (const s of sectionsOf(milkflint, BUDGET, target)) {
    const times = readTimes(s);
    const limit: LimitForm = {
      on: true,
      weekday: str(s, 'weekday_mins') ?? '',
      weekend: str(s, 'weekend_mins') ?? '',
      windowed: times !== null,
      times: times ?? { ...NO_LIMIT.times },
      then: str(s, 'then') === 'apps' ? 'apps' : 'internet',
      apps: list(s, 'app'),
      count: str(s, 'count') === 'session' ? 'session' : 'active',
    };
    if (times !== undefined && limitError(limit) === undefined) return { name: s['.name'], limit };
  }
  return undefined;
}

export function parseLimit(milkflint: readonly Section[], target: string): LimitForm {
  return readLimit(milkflint, target)?.limit ?? { ...NO_LIMIT };
}

const MINUTES = /^\d{1,4}$/;

/** Why a limit's minutes can't be used; '' is no limit. */
export function minutesError(m: string): string | undefined {
  return m === '' || (MINUTES.test(m) && Number(m) <= 24 * 60) ? undefined : tx('device-control', 'limit.error.minutes');
}

export function blockError(b: AppBlock): string | undefined {
  if (b.apps.length === 0) return tx('device-control', 'apps.error.none');
  return b.times === undefined ? undefined : windowError(b.times);
}

export function limitError(l: LimitForm): string | undefined {
  if (!l.on) return undefined;
  const minutes = minutesError(l.weekday) ?? minutesError(l.weekend);
  if (minutes !== undefined) return minutes;
  if (l.weekday === '' && l.weekend === '') return tx('device-control', 'limit.error.neither');
  if (l.then === 'apps' && l.apps.length === 0) return tx('device-control', 'apps.error.none');
  return l.windowed ? windowError(l.times) : undefined;
}

/** The sections of these app blocks: those there keep their names, and a new one takes none that's in use. */
export function blockSections(milkflint: readonly Section[], target: string, blocks: readonly AppBlock[]): Wanted[] {
  const names = readBlocks(milkflint, target).map((b) => b.name);
  const taken = new Set(milkflint.map((s) => s['.name']));
  for (let n = 1; names.length < blocks.length; n++) {
    const name = `${target}_a${String(n)}`;
    if (!taken.has(name)) names.push(name);
  }
  return blocks.map((b, i) => ({
    config: 'milkflint',
    type: APPS,
    name: names[i] ?? '',
    values: { target, app: [...b.apps], ...timesValues(b.times) },
  }));
}

export function limitSections(milkflint: readonly Section[], target: string, l: LimitForm): Wanted[] {
  if (!l.on) return [];
  return [
    {
      config: 'milkflint',
      type: BUDGET,
      name: readLimit(milkflint, target)?.name ?? `${target}_budget`,
      values: {
        target,
        weekday_mins: l.weekday === '' ? undefined : String(Number(l.weekday)),
        weekend_mins: l.weekend === '' ? undefined : String(Number(l.weekend)),
        ...timesValues(l.windowed ? l.times : undefined),
        then: l.then,
        app: l.then === 'apps' ? [...l.apps] : undefined,
        count: l.count === 'session' ? 'session' : undefined,
      },
    },
  ];
}

const owned = (names: readonly string[]): Owned[] => names.map((name) => ({ config: 'milkflint', name }));

/** What a save of `target`'s app blocks may rewrite or delete. */
export const ownedBlocks = (milkflint: readonly Section[], target: string): Owned[] =>
  owned(readBlocks(milkflint, target).map((b) => b.name));

/** What a save of `target`'s limit may rewrite or delete. */
export function ownedLimit(milkflint: readonly Section[], target: string): Owned[] {
  const saved = readLimit(milkflint, target);
  return saved === undefined ? [] : owned([saved.name]);
}

/** Every app block and limit of `target`, written by hand or not: they go with it. */
export const controlsOf = (milkflint: readonly Section[], target: string): Owned[] =>
  owned([APPS, BUDGET].flatMap((type) => sectionsOf(milkflint, type, target).map((s) => s['.name'])));

/** Whether anyone has a time limit that takes the internet. */
export function takesInternet(milkflint: readonly Section[]): boolean {
  return milkflint.some((s) => s['.type'] === BUDGET && str(s, 'then') !== 'apps');
}

// ---- Room for choices ----

/** The router gives this many people and networks filtering, or apps, of their own. */
export const CHOICES_MAX = 31;

/** Who has apps blocked, always, at times or once a limit is spent: people and networks, by their targets. */
export function appTargets(milkflint: readonly Section[]): Set<string> {
  return new Set(
    milkflint.flatMap((s) =>
      s['.type'] === APPS || (s['.type'] === BUDGET && str(s, 'then') === 'apps') ? (str(s, 'target') ?? []) : [],
    ),
  );
}

/**
 * The people (with a device) and networks that need filtering or apps of
 * their own: a choice on the Filtered Milk page's terms, or apps blocked,
 * always, at times or once a limit is spent.
 */
export function ownChoices(milkflint: readonly Section[]): Set<string> {
  const apps = appTargets(milkflint);
  const people = milkflint.filter(
    (s) => s['.type'] === 'person' && list(s, 'device').length > 0 && (chosen(parseChoice(s)) || apps.has(s['.name'])),
  );
  const networks = new Set([
    ...milkflint.flatMap((s) => (s['.type'] === 'dnsfilter_network' && chosen(parseChoice(s)) ? [s['.name']] : [])),
    ...[...apps].filter((t) => t.startsWith('net_')),
  ]);
  return new Set([...people.map((s) => s['.name']), ...networks]);
}

/** Why `target` can't be given a choice of its own: the others have taken every place. */
export function roomError(milkflint: readonly Section[], target: string, wants: boolean): string | undefined {
  const others = ownChoices(milkflint);
  if (!wants || others.has(target) || others.size < CHOICES_MAX) return undefined;
  return tx('device-control', 'room.full', { n: CHOICES_MAX });
}

/**
 * Whether anything saved needs Filtered Milk already. The first choice that
 * does is offered it turned on; later ones are only offered.
 */
export function asksForFilter(milkflint: readonly Section[]): boolean {
  return milkflint.some(
    (s) =>
      s['.type'] === APPS ||
      (s['.type'] === BUDGET && str(s, 'then') === 'apps') ||
      ((s['.type'] === 'person' || s['.type'] === 'dnsfilter_network') && parseChoice(s).safeSearch),
  );
}

/** Whether Filtered Milk has to be on for any of this. */
export function needsFilter(blocks: readonly AppBlock[], limit: LimitForm, safeSearch: boolean): boolean {
  return blocks.length > 0 || safeSearch || (limit.on && limit.then === 'apps');
}

// ---- What app blocks and limits can't do ----

/** Apps whose addresses are also other things'. */
const SHARED = ['facebook', 'instagram', 'messenger', 'youtube', 'xbox'] as const;

export function cautions(apps: readonly string[]): string[] {
  return SHARED.filter((id) => apps.includes(id)).map((id) => tx('device-control', `apps.caution.${id}`));
}

export interface NoticeFacts {
  /** apps are blocked, always, at times or once a limit is spent */
  apps: boolean;
  safeSearch: boolean;
  /** a time limit counted while the devices are in use */
  counted: boolean;
  /** a time limit of any kind */
  limited: boolean;
  /** DNS intercept on the home network */
  intercept: boolean;
  /** outside encrypted DNS (port 853) is refused */
  blockDot: boolean;
  /** hardware offloading with WED is on */
  wed: boolean;
}

export type Notice = 'mobile' | 'vpn' | 'intercept' | 'blockDot' | 'wed';

export function notices(f: NoticeFacts): Notice[] {
  const names = f.apps || f.safeSearch;
  const all: [Notice, boolean][] = [
    ['mobile', f.apps || f.limited],
    ['vpn', f.apps],
    ['intercept', names && !f.intercept],
    ['blockDot', names && !f.blockDot],
    ['wed', f.counted && f.wed],
  ];
  return all.filter(([, applies]) => applies).map(([notice]) => notice);
}

// ---- A limit as it stands ----

export type LimitStatus = DcStatus['limits'][string];

export function limitText(l: LimitStatus, clock: Clock): string {
  const left = formatDurationShort(l.left);
  if (l.left === 0) return tx('device-control', 'limit.status.out', { limit: formatDurationShort(l.limit) });
  if (l.session !== 0) return tx('device-control', 'limit.status.session', { at: atText(l.session, clock), left });
  if (l.sessions) return tx('device-control', 'limit.status.idle', { left });
  return tx('device-control', 'limit.status.used', { used: formatDurationShort(l.used), left });
}

/** How much of the time there is, any added to it counted, is used: 0 to 100. */
export function limitPercent(l: LimitStatus): number {
  const all = l.used + l.left;
  return all === 0 ? 100 : (100 * l.used) / all;
}

/**
 * A device's state now, its group's time limit counted: one that's out takes
 * the internet though no rule says so, except while it has extra time.
 */
export function stateNow(
  mac: string,
  rules: readonly DeviceRule[],
  o: Overrides,
  clock: Clock,
  limit: LimitStatus | undefined,
): DeviceState {
  const s = deviceState(mac, rules, o, clock);
  if (limit?.out !== true || !limit.internet || s.reason !== 'free') return s;
  const extra = o.extra.get(mac);
  if (extra !== undefined && extra > clock.now) return { blocked: false, reason: 'extra', until: extra };
  return { blocked: true, reason: limit.left > 0 ? 'session' : 'limit', until: undefined };
}
