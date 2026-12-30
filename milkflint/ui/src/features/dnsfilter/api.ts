import { tx } from '@/i18n/core';
// The DNS filter's router side: milkflint.dnsfilter (what it is doing, its
// lists, your own rules, its figures, its actions) and the settings it
// reads (milkflint.dnsfilter and the list sections).
import { z } from 'zod';
import { getConfig, type Section } from '@/lib/api/uci';
import { call, UbusError, UbusStatus } from '@/lib/ubus';
import { loadFirewall } from '../firewall/api';
import { isInternetZone } from '../firewall/model';
import { type Catalog, frontTime, tooLongText } from './model';
import type { Household } from './who';

const errorWords: Record<string, string> = {
  get not_installed(): string {
    return tx('dnsfilter', 'api.filteredMilkIsntInThisFirmware');
  },
  get adguardhome_on(): string {
    return tx('dnsfilter', 'api.adGuardHomeIsOnOnlyOneOf');
  },
  get access_point(): string {
    return tx('dnsfilter', 'api.inAccessPointModeTheMainRouter');
  },
  get off(): string {
    return tx('dnsfilter', 'api.turnTheFilterOnFirst');
  },
  get not_running(): string {
    return tx('dnsfilter', 'api.theFilterIsntRunningRightNow');
  },
  get not_started(): string {
    return tx('dnsfilter', 'api.theRouterCouldntStartTheUpdate');
  },
  get not_saved(): string {
    return tx('dnsfilter', 'api.theRouterCouldntSaveIt');
  },
  get busy(): string {
    return tx('dnsfilter', 'api.anUpdateIsRunningTryAgainIn');
  },
  get memory(): string {
    return tx('dnsfilter', 'api.notEnoughMemoryFreeOnTheRouter');
  },
  get failed(): string {
    return tx('dnsfilter', 'api.theListCouldntBeRead');
  },
  get name(): string {
    return tx('dnsfilter', 'api.notANameLettersDigitsDotsAnd');
  },
  get type() {
    return tx('dnsfilter', 'api.invalid.type');
  },
  get rule_limit(): string {
    return tx('dnsfilter', 'api.yourRulesHaventChangedKeepUpTo');
  },
  get allow_conflict(): string {
    return tx('dnsfilter', 'api.aBadfilterRuleDisablesThisExceptionCheck');
  },
  get seconds(): string {
    return tx('dnsfilter', 'api.aPauseOfADayAtMost');
  },
  get text(): string {
    return tx('dnsfilter', 'api.tooLongOrNotText');
  },
  get id() {
    return tx('dnsfilter', 'api.invalid.id');
  },
  get url() {
    return tx('dnsfilter', 'api.invalid.url');
  },
  get source(): string {
    return tx('dnsfilter', 'api.giveAnAddressOrTheListsText');
  },
  get role(): string {
    return tx('dnsfilter', 'api.aBlocklistOrAnAllowlist');
  },
  get plain(): string {
    return tx('dnsfilter', 'api.howPlainNamesAreReadThatName');
  },
};

const answerSchema = z.object({ ok: z.boolean().optional(), error: z.string().optional() }).loose();

/** A method's answer, or its refusal in words. */
async function act<T extends z.ZodType>(method: string, params: Record<string, unknown>, schema: T): Promise<z.output<T>> {
  const raw = await call('milkflint.dnsfilter', method, params, answerSchema);
  if (raw.error !== undefined)
    throw new Error(errorWords[raw.error] ?? tx('dnsfilter', 'api.theRouterCouldnt', { error: raw.error }));
  return schema.parse(raw);
}

const resultSchema = z.object({
  name: z.string(),
  verdict: z.enum(['good', 'suspect', 'failed']),
  reason: z.string().nullable(),
  rules: z.number().nullable(),
  not_understood: z.number().nullable().catch(null),
});

const statusSchema = z.object({
  installed: z.boolean(),
  enabled: z.boolean(),
  mode: z.string(),
  /** the people and networks whose own settings there was no room for */
  unapplied: z.array(z.string()).optional(),
  fallback: z.string(),
  state: z
    .object({
      state: z.string(),
      redirect: z.boolean(),
      index: z.string().nullable(),
      ends: z.number(),
    })
    .loose()
    .nullable(),
  front: z
    .object({
      uptime: z.number(),
      index: z.string().nullable(),
      entries: z.number(),
      lists: z.number(),
      asked: z.number(),
      blocked: z.number(),
      paused: z.number(),
      quarantined: z.string().nullable(),
    })
    .nullable(),
  update: z
    .object({
      at: z.number(),
      why: z.string(),
      result: z.string(),
      reason: z.string().nullable().optional(),
      next_retry: z.number().nullable().optional(),
      memory: z
        .object({ needed_kb: z.number(), available_kb: z.number(), reserve_kb: z.number(), ok: z.boolean() })
        .loose()
        .nullable()
        .optional(),
      round: z
        .object({
          /** when that round ran: absent from an older router, which keeps no round past a failed one */
          at: z.number().optional(),
          lists: z.array(resultSchema),
          left_out: z.array(z.string()),
          accepted: z.array(z.string()),
        })
        .nullable()
        .optional(),
    })
    .loose()
    .nullable(),
  adguardhome: z.boolean(),
  access_point: z.boolean(),
  memory: z.object({
    lists: z.number(),
    unknown: z.number(),
    needed_kb: z.number(),
    available_kb: z.number(),
    reserve_kb: z.number(),
    ok: z.boolean(),
  }),
  /** The memory it uses now, in kB: null while the front isn't running, absent from an older router. */
  using: z.object({ index_kb: z.number(), kept_kb: z.number(), programs_kb: z.number() }).nullable().optional(),
  /** The round of updates under way: null when none is, absent from an older router. */
  updating: z
    .object({ since: z.number(), why: z.string(), stage: z.string(), fetched: z.number(), lists: z.number() })
    .nullable()
    .optional(),
});
export type DnsFilterStatus = z.output<typeof statusSchema>;

export function getStatus(): Promise<DnsFilterStatus> {
  return call('milkflint.dnsfilter', 'status', {}, statusSchema);
}

const listSchema = z.object({
  id: z.string(),
  name: z.string(),
  description: z.string().catch(''),
  home: z.string().catch(''),
  group: z.string().catch(''),
  role: z.string().catch('block'),
  rules: z.number().nullable().catch(null),
  index_bytes: z.number().nullable().catch(null),
  on: z.boolean(),
  last: resultSchema.nullable().catch(null),
  left_out_since: z.number().nullable().catch(null),
});

const ownSchema = z.object({
  id: z.string(),
  urls: z.array(z.string()),
  pasted: z.boolean(),
  role: z.string(),
  plain: z.string(),
  tlds: z.boolean(),
  on: z.boolean(),
  last: resultSchema.nullable().catch(null),
  left_out_since: z.number().nullable().catch(null),
});

// an older router also sends the catalog's presets: left out, as the page has none
const catalogSchema = z.object({
  lists: z.array(listSchema),
  own: z.array(ownSchema),
});

export function getCatalog(): Promise<Catalog> {
  return call('milkflint.dnsfilter', 'catalog', {}, catalogSchema);
}

export interface DnsFilterData {
  sections: Section[];
  catalog: Catalog;
}

/** The settings, and the catalog they choose from. */
export async function loadSettings(): Promise<DnsFilterData> {
  const [sections, catalog] = await Promise.all([getConfig('milkflint'), getCatalog()]);
  return { sections, catalog };
}

const ok = z.object({ ok: z.boolean() }).loose();

/** The home networks (those that don't lead to the internet) and the devices known on them. */
export async function loadHousehold(): Promise<Household> {
  const { cfg, sections, devices } = await loadFirewall();
  return {
    firewall: { cfg, sections },
    networks: [
      ...new Set(cfg.zones.filter((z) => z.enabled && !z.masq && !z.masq6 && !isInternetZone(z)).flatMap((z) => z.networks)),
    ],
    devices: devices.map((d) => ({ mac: d.mac, name: d.name })),
  };
}

export async function enableFilter(on: boolean): Promise<void> {
  await act('enable', { on }, ok);
}

/**
 * On, for app blocks and SafeSearch: the block lists a new router comes with
 * are left off, unless the lists that are on were chosen.
 */
export async function enableForRules(): Promise<void> {
  await act('enable', { on: true, rules_only: true }, ok);
}

export async function updateNow(): Promise<void> {
  await act('update', {}, ok);
}

/** Everything let through for this long (0 ends a pause). */
export async function pause(seconds: number): Promise<void> {
  await act('pause', { seconds }, ok);
}

const checkSchema = z.object({
  name: z.string(),
  verdict: z.string(),
  cause: z.string(),
  lists: z.array(z.string()),
  labels: z.number(),
  action: z.string(),
  /** what a rewritten lookup is answered with; absent from an older router */
  instead: z.string().optional(),
  /** the blocked apps the name belongs to */
  apps: z.array(z.string()).optional(),
});
export type Checked = z.output<typeof checkSchema>;

/** As `who` (a group's or network's section, or a device's MAC) when given. */
export function checkName(name: string, type = 'a', who?: string): Promise<Checked> {
  return act('check', { name, type, ...(who === undefined ? {} : { who }) }, checkSchema);
}

const hoursSchema = z.object({
  now: z.number(),
  hours: z.array(
    z.object({
      number: z.number(),
      asked: z.number(),
      blocked: z.number(),
      forwarded: z.number(),
      failed: z.number(),
      took: z.array(z.number()),
      by_list: z.array(z.object({ list: z.string().nullable(), count: z.number() })),
    }),
  ),
  bounds_us: z.array(z.number()),
  /** Each five minutes of the last day since the front started: absent from an older router. */
  five_minutes: z
    .object({
      now: z.number(),
      secs: z.number(),
      slots: z.array(z.object({ number: z.number(), asked: z.number(), blocked: z.number() })),
    })
    .optional(),
});
export type Hours = z.output<typeof hoursSchema>;

export function getHours(): Promise<Hours> {
  return act('hours', {}, hoursSchema);
}

const topSchema = z.object({
  rows: z.array(
    z.object({ key: z.string(), name: z.string().nullable(), count: z.number(), over: z.number(), blocked: z.number() }),
  ),
});
export type TopRow = z.output<typeof topSchema>['rows'][number];
export type TopList = 'blocked' | 'allowed' | 'devices';

export async function getTop(list: TopList): Promise<TopRow[]> {
  return (await act('top', { list }, topSchema)).rows;
}

const recentSchema = z.object({
  rows: z.array(
    z.object({
      at: z.number(),
      device: z.string(),
      name: z.string(),
      type: z.number(),
      outcome: z.string(),
      lists: z.array(z.string()),
      apps: z.array(z.string()).optional(),
      took_us: z.number(),
      /** the section whose own choice decided it */
      group: z.string().optional(),
    }),
  ),
  more: z.boolean(),
});
export type Recent = z.output<typeof recentSchema>;

/** A page of the last lookups, oldest first, from a router before `newest` (it takes `skip`). */
export function getRecent(skip = 0): Promise<Recent> {
  return act('recent', { skip }, recentSchema);
}

/** A lookup kept, with when it was (epoch seconds, this browser's clock) and a key of its own. */
export type LastLookup = Recent['rows'][number] & { when: number; key: string };

/** The newest lookups asked for, newest first; how many the front keeps, and whether there are more. */
export interface LastLookups {
  rows: LastLookup[];
  kept: number;
  more: boolean;
}

const newestSchema = recentSchema.extend({
  kept: z.number(),
  /** The front's clock as it answered (seconds since it started, as its hours' `now`): absent from an older router. */
  now: z.number().optional(),
});

/** Pages of 500 asked at most from a router before `newest`: the front keeps 2,000 lookups. */
const RECENT_PAGES = 8;

/** Every lookup kept, newest first, from a router before `newest`: its pages come oldest first. */
async function everyLookup(): Promise<Recent['rows']> {
  const rows: Recent['rows'] = [];
  for (let page = 0; page < RECENT_PAGES; page++) {
    const got = await getRecent(rows.length);
    rows.push(...got.rows);
    if (!got.more || got.rows.length === 0) break;
  }
  return rows.reverse();
}

/**
 * The newest `count` lookups the front keeps, newest first. Their times
 * count from the front's start: the answer's `now` ties them to this
 * browser's clock, or, from a router that doesn't send it, its hours'
 * `now`, asked right after (a heavier call: a day of counters). A router
 * from before `newest` refuses it: then every page is read, as the page
 * did before, and the newest kept.
 */
export async function getLastLookups(count: number): Promise<LastLookups> {
  let got: Recent['rows'];
  let kept: number;
  let now: number | undefined;
  try {
    const answer = await act('recent', { newest: count }, newestSchema);
    got = answer.rows;
    kept = answer.kept;
    now = answer.now;
  } catch (err) {
    if (!(err instanceof UbusError && err.code === UbusStatus.invalidArgument)) throw err;
    const all = await everyLookup();
    got = all.slice(0, count);
    kept = all.length;
  }
  now ??= (await getHours()).now;
  const readAt = Date.now() / 1000;
  return {
    rows: got.map((r, i) => ({ ...r, when: frontTime(r.at, now, readAt), key: String(i) })),
    kept,
    more: kept > got.length,
  };
}

export async function clearFigures(): Promise<void> {
  await act('clear', {}, ok);
}

const rulesCheckSchema = z.object({
  rules: z.number(),
  lines: z.number(),
  problems: z.array(z.tuple([z.number(), z.string()])),
});
export type RulesCheck = z.output<typeof rulesCheckSchema>;

export function getRules(): Promise<{ text: string; check: RulesCheck }> {
  return act('rules', {}, z.object({ text: z.string(), check: rulesCheckSchema }));
}

/** Refused here, before it is sent: a text the router's web server would refuse with an unknown error. */
function sendable(text: string | undefined, what: 'rules' | 'list'): void {
  const why = text === undefined ? undefined : tooLongText(text, what);
  if (why !== undefined) throw new Error(why);
}

export async function setRules(text: string): Promise<RulesCheck> {
  sendable(text, 'rules');
  return (await act('rules_set', { text }, z.object({ check: rulesCheckSchema }))).check;
}

/** A name, and everything under it, let through. */
export async function allowName(name: string): Promise<void> {
  await act('allow', { name }, ok);
}

export interface ImportChoice {
  id: string;
  url?: string;
  text?: string;
  role: 'block' | 'allow';
  plain: 'host' | 'subtree';
  tlds: boolean;
}

const trialSchema = z.object({
  result: z.object({ lines: z.number(), rules: z.number(), not_understood: z.number() }).nullable(),
  failed: z.string().nullable(),
  skipped: z.array(z.object({ reason: z.string(), count: z.number() })),
  memory_kb: z.number(),
});
export type Trial = z.output<typeof trialSchema>;

/** A list tried alone: what it holds, and what wouldn't be taken. */
export async function tryList(choice: ImportChoice): Promise<Trial> {
  sendable(choice.text, 'list');
  return act('import', { ...choice, save: false }, trialSchema);
}

/** A list of your own kept and turned on. */
export async function keepList(choice: ImportChoice): Promise<void> {
  sendable(choice.text, 'list');
  await act('import', { ...choice, save: true }, ok);
}

export async function removeList(id: string): Promise<void> {
  await act('remove', { id }, ok);
}
