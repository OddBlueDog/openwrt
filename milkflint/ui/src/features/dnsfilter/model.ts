import { formatLocale } from '@/i18n/intl';
import { tx } from '@/i18n/core';
// The DNS filter page's settings (milkflint.dnsfilter and a dnsfilter_list
// section a list), what it says about the filter's state and memory, and the
// changes a save writes. The router side reads the same options
// (rust/crates/milkflint-security/src/dnsfilter/model.rs) and checks them
// again.
import { z } from 'zod';
import { clockText } from '@/components/charts/time-axis';
import { bool, type Change, list, type Section, sectionChanges, str } from '@/lib/api/uci';
import { formatNumber } from '@/lib/format';

export const SCHEDULES = ['1h', '2h', '3h', '6h', '12h', 'daily', 'weekly', 'never'] as const;
export type Schedule = (typeof SCHEDULES)[number];

export const SCHEDULE_LABELS: Record<Schedule, string> = {
  get '1h'(): string {
    return tx('dnsfilter', 'model.everyHour');
  },
  get '2h'(): string {
    return tx('dnsfilter', 'model.every2Hours');
  },
  get '3h'(): string {
    return tx('dnsfilter', 'model.every3Hours');
  },
  get '6h'(): string {
    return tx('dnsfilter', 'model.every6Hours');
  },
  get '12h'(): string {
    return tx('dnsfilter', 'model.every12Hours');
  },
  get daily(): string {
    return tx('dnsfilter', 'model.daily');
  },
  get weekly(): string {
    return tx('dnsfilter', 'model.weekly');
  },
  get never(): string {
    return tx('dnsfilter', 'model.neverOnlyWhenYouAsk');
  },
};

/** A list as the catalog has it, with what its last update made of it. */
export interface CatalogList {
  id: string;
  name: string;
  description: string;
  home: string;
  group: string;
  role: string;
  rules: number | null;
  index_bytes: number | null;
  on: boolean;
  last: ListResult | null;
  left_out_since: number | null;
}

/** A list's last update: good, suspect or failed, why, its rules and lines not understood. */
export interface ListResult {
  name: string;
  verdict: 'good' | 'suspect' | 'failed';
  reason: string | null;
  rules: number | null;
  /** none from a router before it said */
  not_understood?: number | null;
}

export interface Catalog {
  lists: CatalogList[];
  own: OwnList[];
}

export interface OwnList {
  id: string;
  urls: string[];
  pasted: boolean;
  role: string;
  plain: string;
  tlds: boolean;
  on: boolean;
  last: ListResult | null;
  left_out_since: number | null;
}

export interface DnsFilterForm {
  /** the catalog's lists turned on */
  lists: string[];
  /** your own lists turned on */
  own: string[];
  mode: 'block' | 'observe';
  fallback: 'open' | 'block';
  answer: 'null' | 'nxdomain';
  ttl: string;
  stats: boolean;
  statsNames: boolean;
  recent: boolean;
  schedule: Schedule;
  time: string;
  day: string;
  canaryFirefox: boolean;
  canaryRelay: boolean;
}

const TIME = /^([01]\d|2[0-3]):[0-5]\d$/;

/** The most lists the router uses, your own included: it leaves out any after these. */
export const LISTS_MOST = 32;

/** Your own lists among `own` (the ones switched on): one removed since isn't counted. */
const ownOn = (own: readonly string[], catalog: Catalog): OwnList[] => catalog.own.filter((l) => own.includes(l.id));

/** Why these catalog lists can't all be on, your own lists of `own` on beside them: too many; undefined when they can. */
export function listsError(ids: readonly string[], own: readonly string[], catalog: Catalog): string | undefined {
  const mine = ownOn(own, catalog).length;
  if (ids.length + mine <= LISTS_MOST) return undefined;
  return mine === 0
    ? tx('dnsfilter', 'model.atMostListsCanBeOnTurn', { LISTS_MOST: String(LISTS_MOST) })
    : tx('dnsfilter', 'model.atMostListsCanBeOnYour', { LISTS_MOST: String(LISTS_MOST), mine: String(mine) });
}

/** The lists some have on top of everyone's, and who has each. */
export type Theirs = ReadonlyMap<string, readonly string[]>;

/** Every catalog list the router fetches and holds in memory: everyone's, and those only some have. */
export const heldLists = (lists: readonly string[], theirs: Theirs): string[] => [...new Set([...lists, ...theirs.keys()])];

/** The form's schema: what the router would refuse, every list it would hold counted, your own that are on too. */
export function formSchema(catalog: Catalog, theirs: Theirs = new Map()): z.ZodType<DnsFilterForm, DnsFilterForm> {
  return z
    .object({
      lists: z.array(z.string()),
      own: z.array(z.string()),
      mode: z.enum(['block', 'observe']),
      fallback: z.enum(['open', 'block']),
      answer: z.enum(['null', 'nxdomain']),
      ttl: z.string().regex(/^\d{1,4}$/, tx('dnsfilter', 'model.aNumberOfSeconds0To3600')),
      stats: z.boolean(),
      statsNames: z.boolean(),
      recent: z.boolean(),
      schedule: z.enum(SCHEDULES),
      time: z.string().regex(TIME, tx('dnsfilter', 'model.aTimeOfDayAs0330')),
      day: z.string().regex(/^[0-6]$/),
      canaryFirefox: z.boolean(),
      canaryRelay: z.boolean(),
    })
    .superRefine((f, ctx) => {
      if (Number(f.ttl) > 3600)
        ctx.addIssue({ code: 'custom', path: ['ttl'], message: tx('dnsfilter', 'model.atMost3600Seconds') });
      const tooMany = listsError(heldLists(f.lists, theirs), f.own, catalog);
      if (tooMany !== undefined) ctx.addIssue({ code: 'custom', path: ['lists'], message: tooMany });
    });
}

/** The section of `milkflint` named `dnsfilter`. */
const main = (sections: Section[]): Section | undefined => sections.find((s) => s['.name'] === 'dnsfilter');

/** A list section's id (its `id`, else its name). */
export const listId = (s: Section): string => str(s, 'id') ?? s['.name'];

/** The lists of `ids` (the catalog's, or your own) turned on, by their sections. */
export function listsOn(sections: Section[], ids: readonly string[]): string[] {
  return sections.filter((s) => s['.type'] === 'dnsfilter_list' && bool(s, 'enabled') && ids.includes(listId(s))).map(listId);
}

export function toForm(sections: Section[], catalog: Catalog): DnsFilterForm {
  const s = main(sections);
  const lists = listsOn(
    sections,
    catalog.lists.map((l) => l.id),
  );
  const schedule = str(s, 'schedule');
  return {
    lists,
    own: listsOn(
      sections,
      catalog.own.map((l) => l.id),
    ),
    mode: str(s, 'mode') === 'observe' ? 'observe' : 'block',
    fallback: str(s, 'fallback') === 'block' ? 'block' : 'open',
    answer: str(s, 'answer') === 'nxdomain' ? 'nxdomain' : 'null',
    ttl: str(s, 'ttl') ?? '10',
    stats: bool(s, 'stats', true),
    statsNames: bool(s, 'stats_names', true),
    recent: bool(s, 'recent', false),
    schedule: SCHEDULES.includes(schedule as Schedule) ? (schedule as Schedule) : 'daily',
    time: TIME.test(str(s, 'time') ?? '') ? (str(s, 'time') ?? '04:00') : '04:00',
    day: /^[0-6]$/.test(str(s, 'day') ?? '') ? (str(s, 'day') ?? '0') : '0',
    canaryFirefox: bool(s, 'canary_firefox', true),
    canaryRelay: bool(s, 'canary_relay', true),
  };
}

/** A catalog list's section's name: its id as UCI allows names. */
export const sectionName = (id: string): string => `list_${id.replace(/[^a-z0-9_]/g, '_')}`;

const onOff = (b: boolean, dflt: boolean): string | undefined => (b === dflt ? undefined : b ? '1' : '0');

/** What a save writes: the filter's options, and each list on or off, the catalog's and your own. */
export function toChanges(f: DnsFilterForm, sections: Section[], catalog: Catalog): Change[] {
  const changes = sectionChanges('milkflint', sections, 'dnsfilter', {
    mode: f.mode === 'observe' ? 'observe' : undefined,
    fallback: f.fallback === 'block' ? 'block' : undefined,
    answer: f.answer === 'nxdomain' ? 'nxdomain' : undefined,
    ttl: f.ttl === '10' ? undefined : String(Number(f.ttl)),
    stats: onOff(f.stats, true),
    stats_names: onOff(f.statsNames, true),
    recent: onOff(f.recent, false),
    schedule: f.schedule,
    time: f.time,
    day: f.schedule === 'weekly' ? f.day : undefined,
    canary_firefox: onOff(f.canaryFirefox, true),
    canary_relay: onOff(f.canaryRelay, true),
    // an option earlier pages wrote, which nothing reads
    preset: undefined,
  });
  const wanted = new Set(f.lists);
  for (const l of catalog.lists) {
    const s = sections.find((x) => x['.type'] === 'dnsfilter_list' && listId(x) === l.id);
    const on = wanted.has(l.id);
    if (s === undefined) {
      if (on)
        changes.push({
          op: 'add',
          config: 'milkflint',
          type: 'dnsfilter_list',
          name: sectionName(l.id),
          values: { id: l.id, enabled: '1' },
        });
    } else if (bool(s, 'enabled') !== on) {
      changes.push({ op: 'set', config: 'milkflint', section: s['.name'], values: { enabled: on ? '1' : '0' } });
    }
  }
  // your own lists have a section each since they were kept: only its switch is written
  for (const l of catalog.own) {
    const s = sections.find((x) => x['.type'] === 'dnsfilter_list' && listId(x) === l.id);
    const on = f.own.includes(l.id);
    if (s !== undefined && bool(s, 'enabled') !== on)
      changes.push({ op: 'set', config: 'milkflint', section: s['.name'], values: { enabled: on ? '1' : '0' } });
  }
  return changes;
}

/** Rules assumed for a list whose size isn't known yet (the router's count, until its first update). */
export const UNKNOWN_RULES = 100_000;

/**
 * A list's rules as far as they are known: its last good update's count,
 * else the catalog's; null before either. The router counts a list the same
 * way for the memory an update needs.
 */
export function knownRules(catalogRules: number | null, last: ListResult | null): number | null {
  return last?.verdict === 'good' && last.rules !== null ? last.rules : catalogRules;
}

/**
 * What an update would need, in kB, as the router counts it (17 bytes a
 * rule and 4 MB): the catalog's lists of `ids`, and your own lists of
 * `own`, each by its last good update's count, else as 100,000 rules.
 */
export function neededKb(ids: readonly string[], own: readonly string[], catalog: Catalog): { kb: number; unknown: number } {
  let rules = 0;
  let unknown = 0;
  const add = (known: number | null): void => {
    if (known === null) unknown++;
    rules += known ?? UNKNOWN_RULES;
  };
  for (const id of ids) {
    const l = catalog.lists.find((x) => x.id === id);
    add(l === undefined ? null : knownRules(l.rules, l.last));
  }
  for (const o of ownOn(own, catalog)) add(knownRules(null, o.last));
  return { kb: Math.ceil((rules * 17 + 4 * 1024 * 1024) / 1024), unknown };
}

/** kB as the page shows memory: 8.6 MB, 16 MB. */
export const MB = (kb: number): string => `${(kb / 1024).toFixed(kb < 10 * 1024 ? 1 : 0)} MB`;

/** The memory the filter uses now, in kB, as its status gives it. */
export interface Using {
  index_kb: number;
  kept_kb: number;
  programs_kb: number;
}

/** The memory it uses now, in a sentence; a part that is zero left out, nothing when it isn't known. */
export function usingText(using: Using | null | undefined): string | undefined {
  if (using === null || using === undefined) return undefined;
  const parts = [
    { kb: using.index_kb, what: tx('dnsfilter', 'model.forTheListsInUse') },
    { kb: using.kept_kb, what: tx('dnsfilter', 'model.forTheOnesBeforeThemKeptIn') },
    { kb: using.programs_kb, what: tx('dnsfilter', 'model.forTheFiltersPrograms') },
  ].filter((p) => p.kb > 0);
  const total = parts.reduce((a, p) => a + p.kb, 0);
  const [only] = parts;
  if (only === undefined) return undefined;
  if (parts.length === 1) return tx('dnsfilter', 'model.usingAboutOfMemory', { value: MB(total), what: only.what });
  const named = parts.map((p) => `${MB(p.kb)} ${p.what}`);
  const head = named.slice(0, -1);
  // a comma before "and" when a part before it holds one of its own
  const comma = head.some((n) => n.includes(',')) ? ',' : '';
  return tx('dnsfilter', 'model.usingAboutOfMemoryAnd', {
    value: MB(total),
    value2: head.join(', '),
    comma,
    value3: named.at(-1) ?? '',
  });
}

/** The catalog's lists, those of `ids` first, each part in the catalog's order. */
export function onFirst(lists: readonly CatalogList[], ids: readonly string[]): CatalogList[] {
  const on = new Set(ids);
  return [...lists.filter((l) => on.has(l.id)), ...lists.filter((l) => !on.has(l.id))];
}

/** A piece of the sentence naming the lists that are on: words, or a list's name (a link to its home page when it has one). */
export type ListsPart = string | { id: string; name: string; home: string };

/** The most lists the sentence names; with more on, it names one fewer and how many more. */
const NAMED = 6;

/**
 * The sentence under the card's heading: the lists that are on, in the
 * catalog's order, each with its rules when the catalog knows them, then
 * your own lists of `own` by their names.
 */
export function listsSentence(ids: readonly string[], own: readonly string[], catalog: Catalog): ListsPart[] {
  const on = new Set(ids);
  const used: Pick<CatalogList, 'id' | 'name' | 'home' | 'rules'>[] = [
    ...catalog.lists.filter((l) => on.has(l.id)),
    ...ownOn(own, catalog).map((l) => ({ id: l.id, name: l.id, home: '', rules: null })),
  ];
  if (used.length === 0) return [tx('dnsfilter', 'model.noListsAreOnYetTurnThem')];
  const named = used.length > NAMED ? used.slice(0, NAMED - 1) : used;
  const more = used.length - named.length;
  const parts: ListsPart[] = [
    used.length === 1 ? tx('dnsfilter', 'model.1ListIsOn') : tx('dnsfilter', 'model.listsAreOn', { length: String(used.length) }),
  ];
  named.forEach((l, i) => {
    if (i > 0) parts.push(i === named.length - 1 && more === 0 ? tx('dnsfilter', 'model.and') : ', ');
    parts.push({ id: l.id, name: l.name, home: l.home });
    if (l.rules !== null) parts.push(tx('dnsfilter', 'model.rules', { value: l.rules.toLocaleString(formatLocale()) }));
  });
  parts.push(more > 0 ? tx('dnsfilter', 'model.andMore', { more: String(more) }) : '.');
  return parts;
}

/** The status's state word. */
export type StateWord = 'off' | 'starting' | 'filtering' | 'down' | 'crash-loop' | 'yielded';

export interface Described {
  title: string;
  sentence: string;
  tone: 'good' | 'busy' | 'warn' | 'bad' | 'off';
}

/** What the filter is doing, in a sentence. */
export function describe(s: {
  enabled: boolean;
  installed: boolean;
  mode: string;
  fallback: string;
  state: { state: string } | null;
  front: { paused: number } | null;
  update: { result?: string; why?: string } | null;
  adguardhome: boolean;
  /** none from callers that don't say */
  access_point?: boolean;
}): Described {
  if (!s.installed)
    return {
      title: tx('dnsfilter', 'model.notInThisFirmware'),
      sentence: tx('dnsfilter', 'model.filteredMilksProgramIsntInstalled'),
      tone: 'off',
    };
  if (!s.enabled)
    return {
      title: tx('dnsfilter', 'model.off'),
      sentence: tx('dnsfilter', 'model.yourDevicesLookupsGoStraightToThe'),
      tone: 'off',
    };
  // stopped on purpose there (no state to read): not a filter that went down
  if (s.access_point === true)
    return {
      title: tx('dnsfilter', 'model.notUsedInAccessPointMode'),
      sentence: tx('dnsfilter', 'model.inAccessPointModeTheMainRouter'),
      tone: 'off',
    };
  const state = s.state?.state ?? 'down';
  if (state === 'yielded')
    return {
      title: tx('dnsfilter', 'model.waitingForAdGuardHomeToBeOff'),
      sentence: tx('dnsfilter', 'model.adGuardHomeIsFilteringYourDevicesLookups'),
      tone: 'warn',
    };
  if (state === 'crash-loop')
    return {
      title: tx('dnsfilter', 'model.stoppedAfterItFailedThreeTimes'),
      sentence: tx('dnsfilter', 'model.theFilterStoppedThreeTimesInA'),
      tone: 'bad',
    };
  if (state === 'down')
    return s.fallback === 'block'
      ? {
          title: tx('dnsfilter', 'model.notAnsweringLookupsFail'),
          sentence: tx('dnsfilter', 'model.theFilterIsntAnsweringAsYouChose'),
          tone: 'bad',
        }
      : {
          title: tx('dnsfilter', 'model.notAnswering'),
          sentence: tx('dnsfilter', 'model.theFilterIsntAnsweringSoYourDevices'),
          tone: 'warn',
        };
  if (state === 'starting') {
    const refused = s.update?.result === 'refused';
    return {
      title: tx('dnsfilter', 'model.startingNotFilteringYet'),
      sentence: refused
        ? tx('dnsfilter', 'model.notEnoughMemoryForTheListsYou')
        : tx('dnsfilter', 'model.dNSWorksUnfilteredWhileTheListsAre'),
      tone: refused ? 'warn' : 'busy',
    };
  }
  if ((s.front?.paused ?? 0) > 0)
    return {
      title: tx('dnsfilter', 'model.paused'),
      sentence: tx('dnsfilter', 'model.everythingIsLetThroughUntilThePause'),
      tone: 'warn',
    };
  if (s.mode === 'observe')
    return {
      title: tx('dnsfilter', 'model.watchingOnly'),
      sentence: tx('dnsfilter', 'model.itCountsWhatItWouldBlockBut'),
      tone: 'good',
    };
  return {
    title: tx('dnsfilter', 'model.filtering'),
    sentence: tx('dnsfilter', 'model.yourDevicesLookupsGoThroughTheFilter'),
    tone: 'good',
  };
}

/** A round of updates under way, as the router's status has it: when it began, why, its stage, and its lists done of all. */
export interface Updating {
  since: number;
  why: string;
  stage: string;
  fetched: number;
  lists: number;
}

/** What the round of updates under way is doing, in words: the top of the status card while it runs. */
export function updatingText(u: Updating): string {
  if (u.stage === 'fetching')
    return tx('dnsfilter', 'model.updatingTheListsFetchingThemOf', { fetched: String(u.fetched), lists: String(u.lists) });
  if (u.stage === 'building') return tx('dnsfilter', 'model.updatingTheListsBuildingTheNewIndex');
  if (u.stage === 'loading') return tx('dnsfilter', 'model.updatingTheListsPuttingItInUse');
  return tx('dnsfilter', 'model.updatingTheLists');
}

/** ", 12 lines not understood", when the router said how many. */
const notUnderstood = (r: ListResult, before: string, after: string): string => {
  const n = r.not_understood ?? 0;
  return n === 0
    ? ''
    : tx('dnsfilter', 'model.linesNotUnderstood', {
        before,
        count: n,
        after,
      });
};

/** Distinguish a rejected list, or a pasted one that's gone, from a failed download. */
const failedText = (r: ListResult): string => {
  if (r.reason === 'rule-limit' || r.reason === 'unreadable') return reasonText(r.reason);
  if (r.reason === 'no-rules') return tx('dnsfilter', 'model.nothingInItCouldBeUsed', { value: notUnderstood(r, ' (', ')') });
  return tx('dnsfilter', 'model.couldntFetchIt', { value: r.reason === null ? '' : ` (${reasonText(r.reason)})` });
};

/** A list's last result, in words. */
export function resultText(r: ListResult | null, leftOutSince: number | null): string {
  if (leftOutSince !== null)
    return tx('dnsfilter', 'model.notInUse', {
      value: r?.verdict === 'failed' ? failedText(r) : tx('dnsfilter', 'model.itDidntWorkAtAnEarlierUpdate'),
    });
  if (r === null) return tx('dnsfilter', 'model.notFetchedYet');
  if (r.verdict === 'good')
    return r.rules === null ? tx('dnsfilter', 'model.fine') : tx('dnsfilter', 'model.ruleCount', { count: r.rules });
  // mostly not understood rather than shrunk: what came, as it is
  if (r.verdict === 'suspect' && r.reason === 'garbled')
    return r.rules === null
      ? tx('dnsfilter', 'model.mostlyNotUnderstood')
      : tx('dnsfilter', 'model.ruleCount', { count: r.rules }) + notUnderstood(r, ', ', '');
  if (r.verdict === 'suspect') return tx('dnsfilter', 'model.muchSmallerThanBeforeKeptTheLast');
  const text = failedText(r);
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/** The last round of updates as the status gives it: when, and each list's result. */
export interface LastRound {
  at: number;
  round?: { at?: number | undefined; lists: readonly ListResult[] } | null | undefined;
}

/**
 * A list's last update, and when: from the status's last round (read every
 * few seconds) once there is a status, else as the catalog had it, without a
 * time. The router sends no time of a list's own: its round's is the one,
 * the round's own time where it says it (a round that was refused or
 * failed keeps the account of the one before, which ran earlier).
 */
export function listUpdate(
  l: Pick<CatalogList, 'id' | 'last'>,
  update: LastRound | null | undefined,
): { result: ListResult | null; at: number | undefined } {
  if (update === undefined) return { result: l.last, at: undefined };
  const result = update?.round?.lists.find((r) => r.name === l.id) ?? null;
  return { result, at: result === null ? undefined : (update?.round?.at ?? update?.at) };
}

/** A moment in words: 9 Dec at 04:17 (epoch seconds, this browser's clock). */
export const whenText = (at: number): string =>
  tx('dnsfilter', 'model.when', {
    date: new Date(at * 1000).toLocaleDateString(formatLocale(), { day: 'numeric', month: 'short' }),
    time: clockText(at, false),
  });

/** A list's last update, in words: what happened, and when. */
export function lastUpdateText(r: ListResult | null, leftOutSince: number | null, at: number | undefined): string {
  const what = resultText(r, leftOutSince);
  if (leftOutSince !== null) return tx('dnsfilter', 'model.since', { what, value: whenText(leftOutSince) });
  if (r === null || at === undefined) return what;
  if (r.verdict === 'good')
    return tx('dnsfilter', 'model.fetchedOn', { value: whenText(at), value2: r.rules === null ? '' : `: ${what}` });
  return tx('dnsfilter', 'model.on', { what, value: whenText(at) });
}

/** Why a list didn't come (its fetch's word), or came with nothing usable. */
const REASONS: Record<string, string> = {
  get start(): string {
    return tx('dnsfilter', 'model.theRoutersFetchingProgramDidntRun');
  },
  get network(): string {
    return tx('dnsfilter', 'model.noAnswerFromItsAddress');
  },
  get html(): string {
    return tx('dnsfilter', 'model.aWebPageNotAList');
  },
  get 'no-rules'(): string {
    return tx('dnsfilter', 'model.noRulesInIt');
  },
  get 'rule-limit'(): string {
    return tx('dnsfilter', 'model.tooManyRulesToLoadTheWhole');
  },
  get 'too-large'(): string {
    return tx('dnsfilter', 'model.tooLarge');
  },
  get 'too-slow'(): string {
    return tx('dnsfilter', 'model.tooSlow');
  },
  get ratio(): string {
    return tx('dnsfilter', 'model.notAPlainList');
  },
  get gzip() {
    return tx('dnsfilter', 'model.damaged');
  },
  get unreadable(): string {
    return tx('dnsfilter', 'model.itCouldntBeRead');
  },
};

export const reasonText = (reason: string): string => REASONS[reason] ?? reason;

/** A list of your own tried alone, as the router answers: what came of it, or why nothing did. */
export interface TrialOutcome {
  result: { rules: number } | null;
  failed: string | null;
}

/**
 * Why a list tried alone can't be kept, in a sentence; undefined when it
 * can. Its fetch failed (why, in its word), or it came with no rule the
 * filter can use: kept, it would fail at every update.
 */
export function unkeepable(t: TrialOutcome): string | undefined {
  if (t.result === null) {
    const why = t.failed === null ? tx('dnsfilter', 'model.itCouldntBeRead') : reasonText(t.failed);
    return `${why.charAt(0).toUpperCase()}${why.slice(1)}.`;
  }
  if (t.result.rules === 0) return tx('dnsfilter', 'model.theresNoRuleInItTheFilter');
  return undefined;
}

/** What a line of your own rules wasn't taken for, in words. */
const SKIPS: Record<string, string> = {
  get 'rule-limit'(): string {
    return tx('dnsfilter', 'model.the10000RuleLimitWasReached');
  },
  get 'top-level'(): string {
    return tx('dnsfilter', 'model.aWholeTopLevelNameComNet');
  },
  get regex(): string {
    return tx('dnsfilter', 'model.patternsArentSupported');
  },
  get cosmetic(): string {
    return tx('dnsfilter', 'model.pageElementRulesAreForBrowsersNot');
  },
  get path() {
    return tx('dnsfilter', 'model.pathRule');
  },
  get address(): string {
    return tx('dnsfilter', 'model.anAddressNotAName');
  },
  get 'inner-wildcard'(): string {
    return tx('dnsfilter', 'model.onlyAtTheStartOfAName');
  },
  get 'invalid-name'(): string {
    return tx('dnsfilter', 'model.notAName');
  },
  get option(): string {
    return tx('dnsfilter', 'model.anOptionDNSCantFollow');
  },
  get syntax(): string {
    return tx('dnsfilter', 'model.notUnderstood2');
  },
  get 'too-long'(): string {
    return tx('dnsfilter', 'model.tooLong');
  },
  get 'non-ascii'(): string {
    return tx('dnsfilter', 'model.writeTheNameInPlainLettersXn');
  },
  get rewrite(): string {
    return tx('dnsfilter', 'model.rewritesArentSupported');
  },
  get protected(): string {
    return tx('dnsfilter', 'model.thisNameCantBeBlocked');
  },
};

export const skipText = (reason: string): string => SKIPS[reason] ?? reason;

/**
 * The most text the page sends the router at once, in bytes as it goes
 * (written as JSON, in UTF-8): the router's web server refuses a request
 * over 64 KB with nothing but an unknown error, and the rest of the request
 * needs room. The router itself would take more.
 */
export const SEND_MOST = 60_000;

/** A text's size as it is sent: its bytes once written as JSON. */
export const sentBytes = (text: string): number => new TextEncoder().encode(JSON.stringify(text)).length;

/** Why a text can't be sent, your own rules or a list's: too long; undefined when it can. */
export function tooLongText(text: string, what: 'rules' | 'list'): string | undefined {
  if (sentBytes(text) <= SEND_MOST) return undefined;
  return what === 'list' ? tx('dnsfilter', 'model.tooLongToSendToTheRouter') : tx('dnsfilter', 'model.tooLongToSendToTheRouter2');
}

/**
 * The box of your own rules once the router's text changed from `before`
 * to `now` (a name let through from Check a name, a save from another tab):
 * the router's text when the box was as `before`; else the edits kept, with
 * each line the router gained added at the end unless the box has it, so
 * saving them doesn't take that line away again.
 */
export function followRules(box: string, before: string, now: string): string {
  if (box === before) return now;
  const lines = (text: string): Set<string> => new Set(text.split('\n').map((l) => l.trim()));
  const had = lines(before);
  const inBox = lines(box);
  const gained = now.split('\n').filter((l) => l.trim() !== '' && !had.has(l.trim()) && !inBox.has(l.trim()));
  if (gained.length === 0) return box;
  return `${box}${box === '' || box.endsWith('\n') ? '' : '\n'}${gained.join('\n')}\n`;
}

/** A time in hours and minutes from seconds. */
export function sinceText(secs: number): string {
  if (secs < 90) return `${String(Math.round(secs))} s`;
  if (secs < 5400) return `${String(Math.round(secs / 60))} min`;
  return `${String(Math.round(secs / 3600))} h`;
}

/** Asked and blocked over the hours counted, and the share blocked. */
export function dayTotals(hours: readonly { asked: number; blocked: number }[]): {
  asked: number;
  blocked: number;
  share: string;
} {
  const asked = hours.reduce((a, h) => a + h.asked, 0);
  const blocked = hours.reduce((a, h) => a + h.blocked, 0);
  return { asked, blocked, share: asked === 0 ? '—' : `${((100 * blocked) / asked).toFixed(1)} %` };
}

// ---- what it is doing: the hours, the last lookups ----------------------------------

/**
 * When something the front counted happened, in epoch seconds by this
 * browser's clock. The front counts time (a lookup's `at`, its hours' `now`)
 * in seconds since it started; `readAt` is when `now` was read.
 */
export const frontTime = (secs: number, now: number, readAt: number): number => readAt - (now - secs);

/** The last day's hours as the chart draws them. */
export interface HourSeries {
  from: number;
  to: number;
  asked: [number, number][];
  blocked: [number, number][];
}

/**
 * The last day's hours, oldest first, each at the end of its hour (the one
 * going on now at `readAt`), an hour with nothing counted at 0. The front
 * numbers hours from its start, so they end where its clock says, not on the
 * hour; none before it started.
 */
export function hourSeries(
  hours: { now: number; hours: readonly { number: number; asked: number; blocked: number }[] },
  readAt: number,
): HourSeries {
  const newest = Math.floor(hours.now / 3600);
  const byNumber = new Map(hours.hours.map((h) => [h.number, h]));
  const asked: [number, number][] = [];
  const blocked: [number, number][] = [];
  for (let n = Math.max(0, newest - 23); n <= newest; n++) {
    const end = n === newest ? readAt : frontTime((n + 1) * 3600, hours.now, readAt);
    const h = byNumber.get(n);
    asked.push([end, h?.asked ?? 0]);
    blocked.push([end, h?.blocked ?? 0]);
  }
  return { from: readAt - 86_400, to: readAt, asked, blocked };
}

/** A day, in seconds: the most the chart shows. */
const DAY = 86_400;

/** Points below which a series is marked with dots, so a short one shows: an hour of five minutes, or six hours. */
const FEW_FIVES = 12;
const FEW_HOURS = 6;

/** The chart of lookups: its points, its span, and how that is said. */
export interface LookupsSeries extends HourSeries {
  /** Seconds between points. */
  step: number;
  /** The span as the axis says it: "1 hour", "6 hours", "24 hours". */
  span: string;
  /** Few points: each marked with a dot. */
  dots: boolean;
}

/**
 * The chart of the last lookups. From the five minutes when the router gives
 * them, a point each (at its end, the one going on at `readAt`), over the
 * whole hours that cover what was counted: from the later of a day ago and
 * the filter's start, an hour at least, so the axis says how far back it
 * goes. Without them (an older router), the hours, over the whole day.
 */
export function lookupsSeries(
  hours: {
    now: number;
    hours: readonly { number: number; asked: number; blocked: number }[];
    five_minutes?:
      { now: number; secs: number; slots: readonly { number: number; asked: number; blocked: number }[] } | undefined;
  },
  readAt: number,
): LookupsSeries {
  const five = hours.five_minutes;
  if (five === undefined) {
    const series = hourSeries(hours, readAt);
    return { ...series, step: 3600, span: tx('dnsfilter', 'model.24Hours'), dots: series.asked.length < FEW_HOURS };
  }
  const spanHours = Math.min(24, Math.max(1, Math.ceil(five.now / 3600)));
  const newest = Math.floor(five.now / five.secs);
  const asked: [number, number][] = [];
  const blocked: [number, number][] = [];
  for (const slot of five.slots) {
    const end = slot.number === newest ? readAt : frontTime((slot.number + 1) * five.secs, five.now, readAt);
    asked.push([end, slot.asked]);
    blocked.push([end, slot.blocked]);
  }
  return {
    from: readAt - spanHours * 3600,
    to: readAt,
    asked,
    blocked,
    step: five.secs,
    span: tx('dnsfilter', 'model.hours', { count: spanHours }),
    dots: asked.length < FEW_FIVES,
  };
}

/** The chart's span after "the last": "hour", "6 hours", "day". */
export const lastText = (span: string): string => (span === '1 hour' ? 'hour' : span === '24 hours' ? 'day' : span);

/** The chart of lookups as the page and Home's widget draw it. */
export interface LookupsView {
  series: LookupsSeries;
  /** the day's, whatever the chart's span */
  totals: { asked: number; blocked: number; share: string };
  /** the key's blocked figure: the day's, with its share once anything was asked */
  blockedFigure: string;
  /** the span after "the last" */
  last: string;
  /** what the chart shows, for screen readers */
  label: string;
  /** since when it counts, under a day */
  since: string | undefined;
}

/** The chart of lookups from the hours read at `readAt` (epoch seconds): its points and span, the day's totals, since when. */
export function lookupsView(hours: Parameters<typeof lookupsSeries>[0], readAt: number): LookupsView {
  const series = lookupsSeries(hours, readAt);
  const totals = dayTotals(hours.hours);
  const last = lastText(series.span);
  return {
    series,
    totals,
    blockedFigure: totals.asked === 0 ? formatNumber(totals.blocked) : `${formatNumber(totals.blocked)} · ${totals.share}`,
    last,
    label: tx('dnsfilter', 'model.lookupsAndBlockedLookupsOverTheLast', {
      value: series.step >= 3600 ? tx('dnsfilter', 'model.perHour') : tx('dnsfilter', 'model.everyFiveMinutes'),
      last,
    }),
    since: countingSince(hours.now, readAt, series.step),
  };
}

/**
 * What Home's Filtered Milk lookups widget shows at a size: the chart and
 * its key always; two rows tall, the busiest names and devices under a
 * chart of a set height (and only then are they read); one row tall, the
 * chart alone, taking the widget's height with its key beside it.
 */
export function insightsParts(size: { w: number; h: number }): { lists: boolean; chartAlone: boolean } {
  return { lists: size.h >= 2, chartAlone: size.h < 2 };
}

/** How often the chart gains a point, in words: `step` seconds apart. */
const everyText = (step: number): string =>
  step >= 3600
    ? tx('dnsfilter', 'model.eachHour')
    : step === 300
      ? tx('dnsfilter', 'model.everyFiveMinutes')
      : tx('dnsfilter', 'model.everyMinutes', { value: String(step / 60) });

/**
 * Under the chart while the front has counted for less than a day (`now`,
 * seconds since it started): since when, and why the chart is short. Its
 * counts are in its memory, from its start; the chart gains a point every
 * `step` seconds.
 */
export function countingSince(now: number, readAt: number, step: number): string | undefined {
  if (now >= DAY) return undefined;
  const start = frontTime(0, now, readAt);
  const today = new Date(start * 1000).toDateString() === new Date(readAt * 1000).toDateString();
  return tx('dnsfilter', 'model.countingSinceWhenTheFilterLastStarted', {
    value: clockText(start, false),
    value2: today ? tx('dnsfilter', 'model.today') : tx('dnsfilter', 'model.yesterday'),
    value3: everyText(step),
  });
}

/** Named selectors in mfdns-types, with the common lookups first in Check a name. */
export const CHECK_TYPES = [
  [1, 'A'],
  [28, 'AAAA'],
  [65, 'HTTPS'],
  [64, 'SVCB'],
  [5, 'CNAME'],
  [15, 'MX'],
  [16, 'TXT'],
  [12, 'PTR'],
  [2, 'NS'],
  [6, 'SOA'],
  [33, 'SRV'],
  [255, 'ANY'],
  [257, 'CAA'],
  [60, 'CDNSKEY'],
  [59, 'CDS'],
  [37, 'CERT'],
  [39, 'DNAME'],
  [48, 'DNSKEY'],
  [43, 'DS'],
  [13, 'HINFO'],
  [29, 'LOC'],
  [35, 'NAPTR'],
  [47, 'NSEC'],
  [50, 'NSEC3'],
  [51, 'NSEC3PARAM'],
  [17, 'RP'],
  [46, 'RRSIG'],
  [99, 'SPF'],
  [44, 'SSHFP'],
  [52, 'TLSA'],
  [256, 'URI'],
] as const;

const TYPES = new Map<number, string>(CHECK_TYPES);

/** A record type by its usual name (A, AAAA, HTTPS…); its number when it has none. */
export const typeName = (type: number): string => TYPES.get(type) ?? String(type);

const OUTCOMES: Record<string, string> = {
  get blocked(): string {
    return tx('dnsfilter', 'insights.blocked');
  },
  get observed(): string {
    return tx('dnsfilter', 'model.wouldBeBlocked');
  },
  get allowed(): string {
    return tx('dnsfilter', 'model.letThrough');
  },
  get forwarded(): string {
    return tx('dnsfilter', 'model.lookedUp');
  },
  get paused(): string {
    return tx('dnsfilter', 'model.letThroughPaused');
  },
  get special(): string {
    return tx('dnsfilter', 'model.answeredByTheRouter');
  },
  get rewritten(): string {
    return tx('dnsfilter', 'model.safeResults');
  },
  get failed(): string {
    return tx('dnsfilter', 'model.couldntBeLookedUp');
  },
};

/** What became of a lookup, in words, with the lists that blocked it (or let it through), or the apps. */
export function outcomeText(outcome: string, lists: readonly string[], apps: readonly string[] = []): string {
  if (outcome === 'app') return tx('dnsfilter', 'model.appBlocked', { apps: apps.join(', ') });
  const what = OUTCOMES[outcome] ?? outcome;
  return lists.length > 0 ? tx('dnsfilter', 'model.byLists', { what, lists: lists.join(', ') }) : what;
}

/** How long an answer took: 0.4 ms, 12 ms, 1.2 s. */
export function tookText(us: number): string {
  if (us >= 1_000_000) return `${(us / 1_000_000).toFixed(1)} s`;
  const ms = us / 1000;
  return `${ms < 10 ? ms.toFixed(1) : ms.toFixed(0)} ms`;
}

export { list };
