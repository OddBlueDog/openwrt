import { tx } from '@/i18n/core';
// The figures under the traffic map's picture, worked out from what Home
// reads: how far away the internet is (Network Quality's pings), how long
// Smart Queue holds traffic and how much it slowed, and the words for how
// full the line is. Pure, so the tests run it.
import type { Live } from '../../network-quality/live';
import { summarize } from '../../network-quality/score';
import { responsiveness } from '../model';
import type { Dashboard } from '../use-dashboard';
import { LINE_BUSY, type Uses } from './model';

// ---- the internet's distance ----

/** Pings older than this say nothing about now, s; or than three of them take, when they're sent less often. */
const STALE_S = 30;
/** Over its usual time by this much the internet is on its way to late, and by this much it's as late as it's drawn, ms. */
const LATE_FROM = 20;
const LATE_ALL = 160;

export interface Away {
  /** The server that's pinged, as Network Quality names it. */
  target: string | undefined;
  /** ms now: the middle one of the last three pings, so one slow ping isn't news. Undefined when none was answered lately. */
  now: number | undefined;
  /** None was sent lately: it was only just turned on, or the probe has stopped. */
  waiting: boolean;
  /** 0 to 1: how much later than usual it answers. */
  late: number;
  /** Over the last hour, ms. */
  typical: number | undefined;
  slowest: number | undefined;
  peak: number | undefined;
  jitter: number | undefined;
  dns: number | undefined;
  /** 0 to 1; undefined before the first ping. */
  lost: number | undefined;
}

/** Undefined while Network Quality is off, or hasn't answered. */
export function awayFrom(live: Live | undefined): Away | undefined {
  if (live?.status.enabled !== true) return undefined;
  const { status, samples } = live;
  const { hour } = responsiveness(samples, status.now);
  const hourly = summarize(
    samples.filter((s) => s.t > status.now - 3600),
    status.gateway_answers,
  );
  const lately = samples.filter((s) => s.t > status.now - Math.max(STALE_S, 3 * (status.interval ?? 0) + 5)).slice(-3);
  const latest = lately.flatMap((s) => (s.internet === null ? [] : [s.internet])).sort((a, b) => a - b);
  const now = latest[Math.floor((latest.length - 1) / 2)];
  const over = now === undefined || hour.typical === undefined ? 0 : now - hour.typical;
  return {
    target: status.targets?.internet,
    now,
    waiting: lately.length === 0,
    late: Math.max(0, Math.min(1, (over - LATE_FROM) / (LATE_ALL - LATE_FROM))),
    typical: hour.typical,
    slowest: hour.worst,
    peak: hour.peak,
    jitter: hourly.jitter,
    dns: hourly.probes.dns.typical,
    lost: hour.asked === 0 ? undefined : hour.loss,
  };
}

const KNOWN: Readonly<Record<string, string>> = {
  get '1.1.1.1'(): string {
    return tx('dashboard', 'figures.cloudflare');
  },
  get '1.0.0.1'(): string {
    return tx('dashboard', 'figures.cloudflare');
  },
  get 'one.one.one.one'(): string {
    return tx('dashboard', 'figures.cloudflare');
  },
  get '8.8.8.8'(): string {
    return tx('dashboard', 'figures.google');
  },
  get '8.8.4.4'(): string {
    return tx('dashboard', 'figures.google');
  },
  get 'dns.google'(): string {
    return tx('dashboard', 'figures.google');
  },
  '9.9.9.9': 'Quad9',
  'dns.quad9.net': 'Quad9',
};
/** Whose server that is, when it's one everybody knows: "Cloudflare (1.1.1.1)". */
export function serverName(target: string): string {
  const whose = KNOWN[target.toLowerCase()];
  return whose === undefined ? target : `${whose} (${target})`;
}

// ---- Smart Queue ----

export interface QueueNow {
  /** It shapes the line; undefined when the router can't say (an access point, a read that failed). */
  on: boolean | undefined;
  /** How long it holds a packet now, ms, the slower way; undefined while it isn't on, or a way that moves hasn't been measured. */
  waitMs: number | undefined;
}
/** A direction that moves less than this keeps the last delay it measured: it says nothing of now, bit/s. */
const MEASURES_FROM = 200_000;
/** Whether that way moves enough for its delays to be now's; undefined before its first rate. */
export const measures = (c: Dashboard['cake'][number]): boolean | undefined =>
  c.rate === undefined ? undefined : c.rate >= MEASURES_FROM;

export function queueNow({ cake, queuesOk }: Pick<Dashboard, 'cake' | 'queuesOk'>, ap: boolean): QueueNow {
  if (ap || !queuesOk) return { on: undefined, waitMs: undefined };
  if (cake.length === 0) return { on: false, waitMs: undefined };
  let slower = 0;
  for (const c of cake) {
    // (nothing waits on a way where nothing moves)
    if (measures(c) === false) continue;
    if (measures(c) === undefined || c.avgDelayUs === undefined) return { on: true, waitMs: undefined };
    slower = Math.max(slower, c.avgDelayUs / 1000);
  }
  return { on: true, waitMs: slower };
}

/** What Smart Queue has slowed so far: every reading of the last ten seconds, oldest first. */
export type Slowed = readonly { t: number; total: number }[];
export const SLOWED_S = 10;

/** With a new reading. A counter that went back (the queue was set up again) starts over, and so does one not read for that long. */
export function addSlowed(before: Slowed, t: number, cake: Dashboard['cake']): Slowed {
  if (cake.length === 0) return before.length === 0 ? before : [];
  const total = cake.reduce((n, c) => n + c.drops + c.ecnMarks, 0);
  const last = before[before.length - 1];
  if (last !== undefined && t <= last.t) return before;
  if (last !== undefined && (total < last.total || t - last.t > SLOWED_S)) return [{ t, total }];
  // one from before the ten seconds stays, to count from
  const kept = before.filter((s, i) => s.t >= t - SLOWED_S || (before[i + 1]?.t ?? t) > t - SLOWED_S);
  return [...kept, { t, total }];
}
/** How many packets it dropped or marked in that time; undefined until there are two readings. */
export function slowedCount(s: Slowed): number | undefined {
  const [first, last] = [s[0], s[s.length - 1]];
  return first === undefined || last === undefined || first === last ? undefined : last.total - first.total;
}

// ---- the words ----

/** From here a way is full: what's left is the rate moving about under its limit. */
export const LINE_FULL = 0.95;

export interface LineWords {
  title: string;
  detail: string | undefined;
  /** Nearly full, or full. */
  busy: boolean;
}

export function lineWords({ down, up }: Uses, queue: QueueNow, mostly: string | undefined): LineWords {
  const shares = [down?.share ?? 0, up?.share ?? 0] as const;
  const [full, nearly] = [LINE_FULL, LINE_BUSY].map((from) => shares.map((s) => s >= from));
  const say = (which: readonly boolean[] | undefined, what: string): string | undefined =>
    which?.[0] === true && which[1] === true
      ? tx('dashboard', 'figures.bothWaysAre', { what })
      : which?.[0] === true
        ? tx('dashboard', 'figures.downloadIs', { what })
        : which?.[1] === true
          ? tx('dashboard', 'figures.uploadIs', { what })
          : undefined;
  const title = say(full, tx('dashboard', 'figures.full')) ?? say(nearly, tx('dashboard', 'figures.nearlyFull'));
  const how =
    queue.on === true
      ? tx('dashboard', 'figures.devicesTakeTurnsLightTrafficFirst')
      : queue.on === false
        ? tx('dashboard', 'figures.smartQueueIsOffOneQueueFor')
        : undefined;
  if (title !== undefined) {
    const parts = [mostly === undefined ? undefined : tx('dashboard', 'figures.mostly', { mostly }), how].filter(
      (p) => p !== undefined,
    );
    return { title, detail: parts.length === 0 ? undefined : parts.join(' '), busy: true };
  }
  if (down === undefined && up === undefined)
    return { title: tx('dashboard', 'details.yourRouter'), detail: undefined, busy: false };
  // one way's speed isn't known: nothing can be said of that one
  if (down === undefined || up === undefined)
    return {
      title: down === undefined ? tx('dashboard', 'figures.uploadHasRoom') : tx('dashboard', 'figures.downloadHasRoom'),
      detail: tx('dashboard', 'figures.theSpeedIsntSetSoHowFull', { direction: down === undefined ? 'download' : 'upload' }),
      busy: false,
    };
  return {
    title: tx('dashboard', 'figures.roomToSpare'),
    detail:
      queue.on === true ? tx('dashboard', 'figures.smartQueueIsReadyForWhenThe') : tx('dashboard', 'figures.nothingHasToWait'),
    busy: false,
  };
}

/** The processor cores' average, of those that were read. */
export function coresAverage(cores: readonly (number | null)[], cpu: number | undefined): number | undefined {
  if (cpu !== undefined) return cpu;
  const read = cores.filter((c) => c !== null);
  return read.length === 0 ? undefined : read.reduce((a, b) => a + b, 0) / read.length;
}
