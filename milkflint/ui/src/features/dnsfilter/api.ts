// The DNS filter's router side: milkflint.dnsfilter (what it is doing, its
// lists, your own rules, its figures, its actions) and the settings it
// reads (milkflint.dnsfilter and the list sections).
import { z } from 'zod';
import { getConfig, type Section } from '@/lib/api/uci';
import { call, UbusError, UbusStatus } from '@/lib/ubus';
import { type Catalog, frontTime, tooLongText } from './model';

const errorWords: Record<string, string> = {
  not_installed: 'Filtered Milk isn’t in this firmware.',
  adguardhome_on:
    'AdGuard Home is on. Only one of them can filter your devices’ lookups: turn AdGuard Home off on its page first.',
  access_point: 'In access point mode the main router answers DNS.',
  off: 'Turn the filter on first.',
  not_running: 'The filter isn’t running right now.',
  not_started: 'The router couldn’t start the update.',
  not_saved: 'The router couldn’t save it.',
  busy: 'An update is running. Try again in a minute.',
  memory: 'Not enough memory free on the router to try this list now.',
  failed: 'The list couldn’t be read.',
  name: 'Not a name: letters, digits, dots and hyphens, as example.com.',
  type: 'Choose a DNS record type.',
  rule_limit: 'Your rules haven’t changed. Keep up to 10,000 rules here and import larger sets under Lists.',
  allow_conflict: 'A $badfilter rule disables this exception. Check your own rules before trying again.',
  seconds: 'A pause of a day at most.',
  text: 'Too long, or not text.',
  id: 'A short name of your own: lower-case letters, digits and _, not one of the catalog’s.',
  url: 'An https:// address.',
  source: 'Give an address or the list’s text, one of them.',
  role: 'A blocklist or an allowlist.',
  plain: 'How plain names are read: that name only, or everything under it.',
};

const answerSchema = z.object({ ok: z.boolean().optional(), error: z.string().optional() }).loose();

/** A method's answer, or its refusal in words. */
async function act<T extends z.ZodType>(method: string, params: Record<string, unknown>, schema: T): Promise<z.output<T>> {
  const raw = await call('milkflint.dnsfilter', method, params, answerSchema);
  if (raw.error !== undefined) throw new Error(errorWords[raw.error] ?? `The router couldn’t: ${raw.error}.`);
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

export async function enableFilter(on: boolean): Promise<void> {
  await act('enable', { on }, ok);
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
});
export type Checked = z.output<typeof checkSchema>;

export function checkName(name: string, type = 'a'): Promise<Checked> {
  return act('check', { name, type }, checkSchema);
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
      took_us: z.number(),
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
