import { tx } from '@/i18n/core';
// The report's verdicts: each check grades one thing a run measured against
// its thresholds (pass, warn, fail), notes something that isn't a fault
// (info), or says why it couldn't be measured (skip). The thresholds are
// this browser's (the report's Thresholds panel) and go into an export
// with the checks they gave.
import { formatNumber } from '@/lib/format';
import { LOAD_KINDS, type PhaseWindow, percentile, routerRtts, rttStats, runWindows, WAN_KINDS } from './analysis';
import type { RunSettings } from './api';
import { routerSites, siteMedian, viaNames } from './dns-pages';
import { type LatencyRow, latencyRows, type LatencyTarget } from './latency';
import { pairResults } from './pairs';
import { phaseName } from './phase-names';
import { reportRun, type RunData } from './run-data';
import { cakeSeconds, loads, stationSamples } from './timelines';
import { memberTiming, phasesReached } from './timing';

// ---- Thresholds ----

export interface ThresholdDef {
  label: string;
  unit: string;
  /** which way is better */
  better: 'lower' | 'higher';
  pass: number;
  /** none: short of `pass` is only noted (info), not a warning */
  warn?: number;
  step: number;
}

export const THRESHOLDS = {
  wanAdded: {
    get label(): string {
      return tx('test-bench', 'threshold.wanAdded.label');
    },
    unit: 'ms',
    better: 'lower',
    pass: 15,
    warn: 30,
    step: 1,
  },
  lanAdded: {
    get label(): string {
      return tx('test-bench', 'threshold.lanAdded.label');
    },
    unit: 'ms',
    better: 'lower',
    pass: 20,
    warn: 50,
    step: 1,
  },
  spikes: {
    get label(): string {
      return tx('test-bench', 'threshold.spikes.label');
    },
    unit: 'ms',
    better: 'lower',
    pass: 100,
    warn: 250,
    step: 5,
  },
  lanLoss: {
    get label(): string {
      return tx('test-bench', 'threshold.lanLoss.label');
    },
    unit: '%',
    better: 'lower',
    pass: 0.1,
    warn: 1,
    step: 0.1,
  },
  sqmDelay: {
    get label(): string {
      return tx('test-bench', 'threshold.sqmDelay.label');
    },
    unit: 'ms',
    better: 'lower',
    pass: 10,
    warn: 20,
    step: 1,
  },
  shaperReach: {
    get label(): string {
      return tx('test-bench', 'threshold.shaperReach.label');
    },
    unit: '%',
    better: 'higher',
    pass: 85,
    step: 1,
  },
  cpu: {
    get label(): string {
      return tx('test-bench', 'threshold.cpu.label');
    },
    unit: '%',
    better: 'lower',
    pass: 80,
    warn: 95,
    step: 1,
  },
  squeeze: {
    get label(): string {
      return tx('test-bench', 'threshold.squeeze.label');
    },
    get unit(): string {
      return tx('test-bench', 'threshold.unit.perSecond');
    },
    better: 'lower',
    pass: 10,
    warn: 100,
    step: 1,
  },
  ifDrops: {
    get label(): string {
      return tx('test-bench', 'threshold.ifDrops.label');
    },
    get unit(): string {
      return tx('test-bench', 'threshold.unit.ofPackets');
    },
    better: 'lower',
    pass: 0,
    warn: 0.1,
    step: 0.01,
  },
  offload: {
    get label(): string {
      return tx('test-bench', 'threshold.offload.label');
    },
    unit: '%',
    better: 'higher',
    pass: 90,
    warn: 50,
    step: 1,
  },
  wifiRetries: {
    get label(): string {
      return tx('test-bench', 'threshold.wifiRetries.label');
    },
    get unit(): string {
      return tx('test-bench', 'threshold.unit.ofFrames');
    },
    better: 'lower',
    pass: 10,
    warn: 25,
    step: 1,
  },
  wifiFailed: {
    get label(): string {
      return tx('test-bench', 'threshold.wifiFailed.label');
    },
    unit: '%',
    better: 'lower',
    pass: 0.1,
    warn: 1,
    step: 0.1,
  },
  wifiSignal: {
    get label(): string {
      return tx('test-bench', 'threshold.wifiSignal.label');
    },
    unit: 'dBm',
    better: 'higher',
    pass: -67,
    warn: -75,
    step: 1,
  },
  dnsCached: {
    get label(): string {
      return tx('test-bench', 'threshold.dnsCached.label');
    },
    unit: 'ms',
    better: 'lower',
    pass: 2,
    warn: 10,
    step: 0.5,
  },
  dnsUpstream: {
    get label(): string {
      return tx('test-bench', 'threshold.dnsUpstream.label');
    },
    unit: 'ms',
    better: 'lower',
    pass: 150,
    warn: 400,
    step: 10,
  },
  overhead: {
    get label(): string {
      return tx('test-bench', 'threshold.overhead.label');
    },
    get unit(): string {
      return tx('test-bench', 'threshold.unit.ofACore');
    },
    better: 'lower',
    pass: 2,
    warn: 5,
    step: 0.5,
  },
  clock: {
    get label(): string {
      return tx('test-bench', 'threshold.clock.label');
    },
    unit: 'ms',
    better: 'lower',
    pass: 10,
    warn: 25,
    step: 1,
  },
} as const satisfies Record<string, ThresholdDef>;

export type ThresholdKey = keyof typeof THRESHOLDS;
export const thresholdKeys = Object.keys(THRESHOLDS) as ThresholdKey[];

/** A threshold as set: `warn` null where it has no warning level. */
export interface Level {
  pass: number;
  warn: number | null;
}
export type Thresholds = Record<ThresholdKey, Level>;

const def = (k: ThresholdKey): ThresholdDef => THRESHOLDS[k];

export function defaultThresholds(): Thresholds {
  return Object.fromEntries(thresholdKeys.map((k) => [k, { pass: def(k).pass, warn: def(k).warn ?? null }])) as Thresholds;
}

/** Thresholds as stored or exported: each number that's there and finite, the default for the rest. */
export function parseThresholds(v: unknown): Thresholds {
  const o = typeof v === 'object' && v !== null ? (v as Record<string, unknown>) : {};
  const num = (x: unknown, d: number): number => (typeof x === 'number' && Number.isFinite(x) ? x : d);
  const out = defaultThresholds();
  for (const k of thresholdKeys) {
    const l = typeof o[k] === 'object' && o[k] !== null ? (o[k] as Record<string, unknown>) : {};
    const d = def(k);
    out[k] = { pass: num(l['pass'], d.pass), warn: d.warn === undefined ? null : num(l['warn'], d.warn) };
  }
  return out;
}

export type Status = 'pass' | 'warn' | 'fail' | 'info' | 'skip';

/** A figure against a threshold. A warning level on the wrong side of `pass` counts as `pass`. */
export function grade(k: ThresholdKey, value: number, t: Thresholds): Exclude<Status, 'skip'> {
  const d = def(k);
  const l = t[k];
  // figures computed in floating point: 0.1 % may come out as 0.1000000001
  const v = Math.round(value * 1e6) / 1e6;
  const ok = (x: number, limit: number): boolean => (d.better === 'lower' ? x <= limit : x >= limit);
  if (ok(v, l.pass)) return 'pass';
  if (l.warn === null) return 'info';
  const warn = d.better === 'lower' ? Math.max(l.warn, l.pass) : Math.min(l.warn, l.pass);
  return ok(v, warn) ? 'warn' : 'fail';
}

const rank: Record<Status, number> = { skip: 0, pass: 1, info: 2, warn: 3, fail: 4 };
export const worst = (xs: readonly Status[]): Status => xs.reduce<Status>((a, b) => (rank[b] > rank[a] ? b : a), 'skip');

// ---- Checks ----

export type CheckId =
  | 'internet-latency'
  | 'router-latency'
  | 'spikes'
  | 'lan-loss'
  | 'sqm'
  | 'shaper'
  | 'cpu'
  | 'softnet'
  | 'drops'
  | 'offload'
  | 'wifi'
  | 'dns'
  | 'overhead'
  | 'quality';

export interface Check {
  id: CheckId;
  title: string;
  status: Status;
  /** the figure graded, short: "+12 ms" */
  value: string | undefined;
  /** what it's from, or why it couldn't be measured */
  detail: string;
  /** more: per device, per direction */
  notes: string[];
  /** the thresholds it grades against */
  uses: ThresholdKey[];
  /** why it matters */
  why: string;
}

const ms = (v: number): string => `${formatNumber(v, Math.abs(v) < 10 ? 1 : 0)} ms`;
const signed = (v: number): string => `${v >= 0 ? '+' : '−'}${ms(Math.abs(v))}`;
/** a share as a percentage, with the decimals small ones need */
const pct = (share: number): string =>
  `${formatNumber(share * 100, share === 0 ? 0 : share < 0.001 ? 3 : share < 0.01 ? 2 : share < 0.1 ? 1 : 0)}%`;
const count = (n: number): string => formatNumber(n);

/** A latency row in words: "Mac, to the internet", "The router’s pings to Mac". */
function source(r: Pick<LatencyRow, 'member' | 'target'>, name: (id: string | null) => string): string {
  switch (r.target) {
    case 'router':
      return tx('test-bench', 'checks.toTheRouter', { value: name(r.member) });
    case 'internet':
      return tx('test-bench', 'checks.toTheInternet', { value: name(r.member) });
    case 'peers':
      return tx('test-bench', 'checks.toItsPeers', { value: name(r.member) });
    case 'ping':
      return tx('test-bench', 'checks.theRoutersPingsTo', { value: name(r.member) });
    case 'wan':
      return tx('test-bench', 'check.source.wan');
    case 'far':
      return tx('test-bench', 'check.source.far');
  }
}

interface Context {
  data: RunData;
  t: Thresholds;
  t0: number;
  end: number;
  windows: PhaseWindow[];
  rows: LatencyRow[];
  name: (id: string | null) => string;
}

const inAny = (t: number, ws: readonly PhaseWindow[]): boolean => ws.some((w) => t >= w.from && t < w.to);

function skip(c: Omit<Check, 'status' | 'value' | 'notes'>): Check {
  return { ...c, status: 'skip', value: undefined, notes: [] };
}

/** The worst a phase's p95 rose over the idle median, of the rows and phases picked. */
function addedCheck(
  x: Context,
  id: CheckId,
  title: string,
  key: 'wanAdded' | 'lanAdded',
  targets: readonly LatencyTarget[],
  kinds: ReadonlySet<string>,
  why: string,
): Check {
  const base = { id, title, uses: [key], why };
  if (!x.windows.some((w) => kinds.has(w.phase.kind))) return skip({ ...base, detail: tx('test-bench', 'check.added.noLoad') });
  if (!x.windows.some((w) => w.phase.kind === 'idle')) return skip({ ...base, detail: tx('test-bench', 'check.added.noIdle') });
  const found = x.rows
    .filter((r) => targets.includes(r.target) && !r.silent)
    .flatMap((r) =>
      r.phases.filter((p) => kinds.has(p.window.phase.kind) && p.added !== undefined).map((p) => ({ r, p, added: p.added ?? 0 })),
    );
  if (found.length === 0) return skip({ ...base, detail: tx('test-bench', 'check.added.nothing') });
  const top = found.reduce((a, b) => (b.added > a.added ? b : a));
  // each device's (and the router's) worst
  const perWho = new Map<string, (typeof found)[number]>();
  for (const f of found) {
    const k = `${f.r.member ?? ''} ${f.r.target}`;
    const was = perWho.get(k);
    if (was === undefined || f.added > was.added) perWho.set(k, f);
  }
  return {
    ...base,
    status: grade(key, top.added, x.t),
    value: signed(top.added),
    detail: tx('test-bench', 'checks.inIdleAtThe95thPercentile', {
      value: source(top.r, x.name),
      value2: phaseName(top.p.window.phase),
      value3: ms(top.r.idle.median ?? 0),
      value4: ms(top.p.stats.p95 ?? 0),
    }),
    notes: [...perWho.values()].map((f) => `${source(f.r, x.name)}: ${signed(f.added)} (${phaseName(f.p.window.phase)})`),
  };
}

function spikes(x: Context): Check {
  const base = {
    id: 'spikes' as const,
    title: tx('test-bench', 'check.spikes.title'),
    uses: ['spikes' as const],
    why: tx('test-bench', 'check.spikes.why'),
  };
  const found = x.rows
    .filter((r) => !r.silent)
    .flatMap((r) => r.phases.filter((p) => p.stats.p99 !== undefined).map((p) => ({ r, p, p99: p.stats.p99 ?? 0 })));
  if (found.length === 0) return skip({ ...base, detail: tx('test-bench', 'check.spikes.nothing') });
  const top = found.reduce((a, b) => (b.p99 > a.p99 ? b : a));
  return {
    ...base,
    status: grade('spikes', top.p99, x.t),
    value: ms(top.p99),
    detail: tx('test-bench', 'checks.the99thPercentileInAtMost', {
      value: source(top.r, x.name),
      value2: phaseName(top.p.window.phase),
      value3: ms(top.p.stats.max ?? top.p99),
    }),
    notes: [],
  };
}

function lanLoss(x: Context): Check {
  const base = {
    id: 'lan-loss' as const,
    title: tx('test-bench', 'threshold.lanLoss.label'),
    uses: ['lanLoss' as const],
    why: tx('test-bench', 'check.lanLoss.why'),
  };
  const run = { from: x.t0, to: x.end };
  const sources: { who: string; lost: number; sent: number }[] = [];
  const notes: string[] = [];
  for (const m of x.data.meta.members) {
    const s = rttStats(routerRtts(x.data.probes, m.id, run));
    if (s.sent === 0) continue;
    if (s.lost === s.sent) notes.push(tx('test-bench', 'check.lanLoss.noPings', { name: m.name }));
    else sources.push({ who: tx('test-bench', 'check.lanLoss.who.ping', { name: m.name }), lost: s.lost, sent: s.sent });
  }
  for (const p of pairResults(x.t0, x.end, x.data.meta.schedule.phases, x.data.records)) {
    for (const [from, to, l] of [
      [p.a, p.b, p.loss.ab],
      [p.b, p.a, p.loss.ba],
    ] as const) {
      if (l !== undefined && l.sent > 0)
        sources.push({
          who: tx('test-bench', 'checks.toDirect', { value: x.name(from), value2: x.name(to) }),
          lost: l.lost,
          sent: l.sent,
        });
    }
  }
  if (sources.length === 0) return { ...skip({ ...base, detail: tx('test-bench', 'check.lanLoss.nothing') }), notes };
  const top = sources.reduce((a, b) => (b.lost / b.sent > a.lost / a.sent ? b : a));
  const share = top.lost / top.sent;
  return {
    ...base,
    status: grade('lanLoss', share * 100, x.t),
    value: pct(share),
    detail:
      top.lost === 0
        ? tx('test-bench', 'checks.nothingLostOfProbesAndPings', { value: count(sources.reduce((a, s) => a + s.sent, 0)) })
        : tx('test-bench', 'checks.theMostOfLost', { who: top.who, value: count(top.lost), value2: count(top.sent) }),
    notes: [
      ...sources.map((s) => tx('test-bench', 'checks.ofLost', { who: s.who, value: count(s.lost), value2: count(s.sent) })),
      ...notes,
    ],
  };
}

/** Smart Queue's shaped rates, kbit/s (none: it's off). */
function shaper(s: RunSettings): { down: number; up: number } | undefined {
  const q = s.sqm.find((x) => x.enabled === '1' && ((x.download ?? 0) > 0 || (x.upload ?? 0) > 0));
  return q === undefined ? undefined : { down: q.download ?? 0, up: q.upload ?? 0 };
}

/** The directions a plan loads the internet line, and their phases. */
function wanDirections(x: Context): { dir: 'down' | 'up'; ws: PhaseWindow[] }[] {
  const ws = x.windows.filter((w) => WAN_KINDS.has(w.phase.kind));
  return (['down', 'up'] as const)
    .map((dir) => ({ dir, ws: ws.filter((w) => Object.values(w.phase.roles).some((r) => loads(r, dir === 'down' ? 'd' : 'u'))) }))
    .filter((d) => d.ws.length > 0);
}

const arrow = { down: '↓', up: '↑' } as const;

function sqm(x: Context): Check {
  const base = {
    id: 'sqm' as const,
    title: tx('test-bench', 'check.sqm.title'),
    uses: ['sqmDelay' as const],
    why: tx('test-bench', 'check.sqm.why'),
  };
  const rates = shaper(x.data.meta.settings);
  if (rates === undefined) return skip({ ...base, detail: tx('test-bench', 'check.sqm.off') });
  const dirs = wanDirections(x);
  if (dirs.length === 0) return skip({ ...base, detail: tx('test-bench', 'check.noInternetLoad') });
  const statuses: Status[] = [];
  const values: string[] = [];
  const notes: string[] = [];
  for (const { dir, ws } of dirs) {
    const kbit = dir === 'down' ? rates.down : rates.up;
    if (kbit <= 0) continue;
    const secs = cakeSeconds(x.data.router, x.t0, dir).filter((s) => inAny(s.t + x.t0, ws));
    if (secs.length === 0) {
      notes.push(tx('test-bench', 'checks.cAKEWasntSeenOnThisWay', { value: arrow[dir] }));
      continue;
    }
    const full = secs.filter((s) => s.mbit * 1000 >= 0.9 * kbit);
    if (full.length >= 5) {
      const delays = full.flatMap((s) => (s.avgMs === undefined ? [] : [s.avgMs])).sort((a, b) => a - b);
      const delay = percentile(delays, 0.5) ?? 0;
      const signals = full.reduce((a, s) => a + s.drops + s.marks, 0);
      const st = grade('sqmDelay', delay, x.t);
      statuses.push(signals === 0 && st === 'pass' ? 'warn' : st);
      values.push(`${arrow[dir]} ${ms(delay)}`);
      notes.push(
        tx('test-bench', 'checks.fullForSCAKEsDelayTypicalAt', {
          value: arrow[dir],
          value2: count(full.length),
          value3: ms(delay),
          value4: ms(delays[delays.length - 1] ?? 0),
          value5: count(full.reduce((a, s) => a + s.drops, 0)),
          value6: count(full.reduce((a, s) => a + s.marks, 0)),
        }) + (signals === 0 ? tx('test-bench', 'checks.itNeitherDroppedNorMarkedAnythingSo') : ''),
      );
    } else {
      const peak = Math.max(...secs.map((s) => s.mbit));
      const share = (peak * 1000) / kbit;
      if (share < 0.7) {
        statuses.push('info');
        notes.push(tx('test-bench', 'checks.theLineNeverCameNearTheShaped', { value: arrow[dir], value2: pct(share) }));
      } else {
        notes.push(tx('test-bench', 'checks.atTheShapedRateForOnlyS', { value: arrow[dir], value2: count(full.length) }));
      }
    }
  }
  const status = worst(statuses);
  return {
    ...base,
    status,
    value: values.length === 0 ? undefined : values.join(' · '),
    detail:
      values.length > 0
        ? tx('test-bench', 'checks.cAKEsAverageDelayWeightedByWhatEach')
        : status === 'info'
          ? tx('test-bench', 'check.sqm.detail.low')
          : tx('test-bench', 'check.sqm.detail.short'),
    notes,
  };
}

function shaperReach(x: Context): Check {
  const base = {
    id: 'shaper' as const,
    title: tx('test-bench', 'threshold.shaperReach.label'),
    uses: ['shaperReach' as const],
    why: tx('test-bench', 'check.shaper.why'),
  };
  const rates = shaper(x.data.meta.settings);
  if (rates === undefined) return skip({ ...base, detail: tx('test-bench', 'check.shaper.off') });
  const dirs = wanDirections(x);
  if (dirs.length === 0) return skip({ ...base, detail: tx('test-bench', 'check.noInternetLoad') });
  const statuses: Status[] = [];
  const values: string[] = [];
  const notes: string[] = [];
  for (const { dir, ws } of dirs) {
    const kbit = dir === 'down' ? rates.down : rates.up;
    const secs = cakeSeconds(x.data.router, x.t0, dir).filter((s) => inAny(s.t + x.t0, ws));
    if (kbit <= 0 || secs.length === 0) continue;
    // the most it kept up for 5 s
    let best = 0;
    for (let i = 0; i < secs.length; i++) {
      const run = secs.slice(i, i + 5);
      if (run.length === 5 || secs.length < 5) best = Math.max(best, run.reduce((a, s) => a + s.mbit, 0) / run.length);
    }
    const share = (best * 1000) / kbit;
    statuses.push(grade('shaperReach', share * 100, x.t));
    values.push(`${arrow[dir]} ${pct(share)}`);
    notes.push(
      tx('test-bench', 'checks.ofMbitSOverItsBest5', {
        value: arrow[dir],
        value2: formatNumber(best, best < 10 ? 1 : 0),
        value3: formatNumber(kbit / 1000, 0),
      }),
    );
  }
  const status = worst(statuses);
  if (status === 'skip') return skip({ ...base, detail: tx('test-bench', 'check.shaper.unseen') });
  return {
    ...base,
    status,
    value: values.join(' · '),
    detail: status === 'info' ? tx('test-bench', 'check.shaper.detail.short') : tx('test-bench', 'check.shaper.detail.reached'),
    notes,
  };
}

function cpu(x: Context): Check {
  const base = {
    id: 'cpu' as const,
    title: tx('test-bench', 'check.cpu.title'),
    uses: ['cpu' as const],
    why: tx('test-bench', 'check.cpu.why'),
  };
  const ws = x.windows.filter((w) => LOAD_KINDS.has(w.phase.kind));
  const busiest = x.data.router.flatMap((l) => {
    if (!inAny(l.t, ws)) return [];
    const c = (l.cpu ?? []).flatMap((v) => (v === null ? [] : [v[0]]));
    return c.length === 0 ? [] : [Math.max(...c)];
  });
  if (busiest.length === 0)
    return skip({
      ...base,
      detail: ws.length === 0 ? tx('test-bench', 'check.noNetworkLoad') : tx('test-bench', 'check.cpu.nothing'),
    });
  const warnAt = (x.t.cpu.warn ?? 95) / 100;
  let run = 0;
  let longest = 0;
  for (const b of busiest) {
    run = b >= warnAt ? run + 1 : 0;
    longest = Math.max(longest, run);
  }
  const p95 =
    percentile(
      [...busiest].sort((a, b) => a - b),
      0.95,
    ) ?? 0;
  const pegged = longest >= 3;
  return {
    ...base,
    status: pegged ? 'fail' : grade('cpu', p95 * 100, x.t),
    value: `${pct(p95)} (p95)`,
    detail: tx('test-bench', 'checks.theBusiestCoreEachSecondUnderLoad', { value: pct(p95), value2: pct(Math.max(...busiest)) }),
    notes: pegged ? [tx('test-bench', 'checks.aCoreStayedAtOrMoreFor', { value: pct(warnAt), value2: count(longest) })] : [],
  };
}

function softnet(x: Context): Check {
  const base = {
    id: 'softnet' as const,
    title: tx('test-bench', 'check.softnet.title'),
    uses: ['squeeze' as const],
    why: tx('test-bench', 'check.softnet.why'),
  };
  let drops = 0;
  let squeezed = 0;
  let secs = 0;
  for (const l of x.data.router) {
    if (l.t < x.t0 || l.t >= x.end || l.sn === undefined || l.dt === undefined) continue;
    secs += l.dt;
    for (const c of l.sn) {
      drops += c[1] ?? 0;
      squeezed += c[2] ?? 0;
    }
  }
  if (secs === 0) return skip({ ...base, detail: tx('test-bench', 'check.recordedNothing') });
  const rate = squeezed / secs;
  return {
    ...base,
    status: drops > 0 ? 'fail' : grade('squeeze', rate, x.t),
    value: tx('test-bench', 'checks.droppedSqueezesS', { value: count(drops), value2: formatNumber(rate, rate < 10 ? 1 : 0) }),
    detail: tx('test-bench', 'checks.overTheRunPacketsDroppedFromA', { value: count(drops), value2: count(squeezed) }),
    notes: [],
  };
}

function drops(x: Context): Check {
  const base = {
    id: 'drops' as const,
    title: tx('test-bench', 'threshold.ifDrops.label'),
    uses: ['ifDrops' as const],
    why: tx('test-bench', 'check.drops.why'),
  };
  const loaded = x.windows.filter((w) => LOAD_KINDS.has(w.phase.kind));
  const idle = x.windows.filter((w) => w.phase.kind === 'idle');
  if (loaded.length === 0) return skip({ ...base, detail: tx('test-bench', 'check.noNetworkLoad') });
  const sum = (ws: readonly PhaseWindow[]): { counts: Map<string, number[]>; secs: number } => {
    const counts = new Map<string, number[]>();
    let secs = 0;
    for (const l of x.data.router) {
      if (!inAny(l.t, ws) || l.dt === undefined) continue;
      secs += l.dt;
      for (const [dev, c] of Object.entries(l.if ?? {})) {
        const a = counts.get(dev) ?? [0, 0, 0, 0, 0, 0, 0, 0];
        c.forEach((v, i) => (a[i] = (a[i] ?? 0) + (v ?? 0)));
        counts.set(dev, a);
      }
    }
    return { counts, secs };
  };
  const load = sum(loaded);
  const rest = sum(idle);
  // the bridge drops frames it has no use for (other protocols) all the time: only what it drops beyond its idle rate counts
  const brIdle = rest.secs > 0 ? (rest.counts.get('br-lan')?.[4] ?? 0) / rest.secs : 0;
  // the driver's counters that rose over the run
  const eth = x.data.router.filter((l) => l.eth !== undefined && l.t >= x.t0 && l.t < x.end);
  const first = eth[0]?.eth ?? {};
  const last = eth[eth.length - 1]?.eth ?? {};
  const driver = new Map<string, number>();
  const notes: string[] = [];
  for (const [dev, c] of Object.entries(last)) {
    for (const [name, v] of Object.entries(c)) {
      const rise = v - (first[dev]?.[name] ?? v);
      if (rise <= 0) continue;
      driver.set(dev, (driver.get(dev) ?? 0) + rise);
      notes.push(tx('test-bench', 'checks.sDriver', { dev, name, value: count(rise) }));
    }
  }
  let top: { dev: string; bad: number; packets: number } | undefined;
  let packets = 0;
  for (const [dev, c] of load.counts) {
    const p = (c[2] ?? 0) + (c[3] ?? 0);
    packets += p;
    const rx = dev === 'br-lan' ? Math.max(0, (c[4] ?? 0) - brIdle * load.secs) : (c[4] ?? 0);
    const bad = Math.round(rx + (c[5] ?? 0) + (c[6] ?? 0) + (c[7] ?? 0) + (driver.get(dev) ?? 0));
    if (bad > 0)
      notes.unshift(tx('test-bench', 'checks.droppedOrBadOfPacketsUnderLoad', { dev, value: count(bad), value2: count(p) }));
    if (p > 0 && (top === undefined || bad / p > top.bad / top.packets)) top = { dev, bad, packets: p };
  }
  if (top === undefined || packets === 0) return skip({ ...base, detail: tx('test-bench', 'check.drops.nothing') });
  const share = top.bad / top.packets;
  return {
    ...base,
    status: grade('ifDrops', share * 100, x.t),
    value:
      top.bad === 0
        ? tx('test-bench', 'check.drops.value.none')
        : tx('test-bench', 'checks.shareDevice', { share: pct(share), device: top.dev }),
    detail:
      top.bad === 0
        ? tx('test-bench', 'check.drops.detail.none')
        : tx('test-bench', 'checks.theMostOfPacketsUnderLoad', {
            dev: top.dev,
            value: count(top.bad),
            value2: count(top.packets),
          }),
    notes,
  };
}

function offload(x: Context): Check {
  const base = {
    id: 'offload' as const,
    title: tx('test-bench', 'check.offload.title'),
    uses: ['offload' as const],
    why: tx('test-bench', 'check.offload.why'),
  };
  if (x.data.meta.settings.firewall.flow_offloading !== '1')
    return skip({ ...base, detail: tx('test-bench', 'check.offload.off') });
  const ws = x.windows.filter((w) => WAN_KINDS.has(w.phase.kind));
  if (ws.length === 0) return skip({ ...base, detail: tx('test-bench', 'check.noInternetLoad') });
  const per = new Map<string, [number, number]>();
  for (const l of x.data.router) {
    if (!inAny(l.t, ws) || l.ct_scan === null || l.ct_scan === undefined) continue;
    for (const [id, m] of Object.entries(l.ct_scan.m)) {
      const a = per.get(id) ?? [0, 0];
      a[0] += m[1] ?? 0;
      // established ones (older runs: every one)
      a[1] += m[4] ?? m[0] ?? 0;
      per.set(id, a);
    }
  }
  const off = [...per.values()].reduce((a, v) => a + v[0], 0);
  const est = [...per.values()].reduce((a, v) => a + v[1], 0);
  if (est === 0) return skip({ ...base, detail: tx('test-bench', 'check.offload.nothing') });
  const share = Math.min(1, off / est);
  return {
    ...base,
    status: grade('offload', share * 100, x.t),
    value: pct(share),
    detail: tx('test-bench', 'check.offload.detail'),
    notes: [...per].map(([id, [o, e]]) =>
      tx('test-bench', 'checks.of', { value: x.name(id), value2: count(o), value3: count(e) }),
    ),
  };
}

function wifi(x: Context): Check {
  const base = {
    id: 'wifi' as const,
    title: tx('test-bench', 'check.wifi.title'),
    uses: ['wifiRetries' as const, 'wifiFailed' as const, 'wifiSignal' as const],
    why: tx('test-bench', 'check.wifi.why'),
  };
  const loaded = x.windows.filter((w) => LOAD_KINDS.has(w.phase.kind));
  const statuses: Status[] = [];
  const notes: string[] = [];
  let top: { status: Status; text: string } | undefined;
  for (const m of x.data.meta.members) {
    const all = stationSamples(x.data.router, x.t0, m.id).filter((s) => s.t + x.t0 < x.end);
    if (all.length === 0) continue;
    const busy = all.filter((s) => inAny(s.t + x.t0, loaded));
    const use = busy.some((s) => s.frames > 0) ? busy : all;
    const frames = use.reduce((a, s) => a + s.frames, 0);
    const retries = frames === 0 ? undefined : use.reduce((a, s) => a + (s.retries ?? 0) * s.frames, 0) / frames;
    const failed = frames === 0 ? undefined : use.reduce((a, s) => a + (s.failed ?? 0) * s.frames, 0) / frames;
    const signals = all.flatMap((s) => (s.signal === null ? [] : [s.signal])).sort((a, b) => a - b);
    const signal = percentile(signals, 0.5);
    const mine = [
      retries === undefined ? 'skip' : grade('wifiRetries', retries * 100, x.t),
      failed === undefined ? 'skip' : grade('wifiFailed', failed * 100, x.t),
      signal === undefined ? 'skip' : grade('wifiSignal', signal, x.t),
    ] as Status[];
    const st = worst(mine);
    const text = [
      retries === undefined ? undefined : tx('test-bench', 'checks.retriesRate', { rate: pct(retries) }),
      failed === undefined ? undefined : tx('test-bench', 'checks.failedRate', { rate: pct(failed) }),
      signal === undefined ? undefined : `${formatNumber(Math.round(signal))} dBm`,
    ]
      .filter((s) => s !== undefined)
      .join(', ');
    statuses.push(st);
    notes.push(`${m.name}: ${text === '' ? tx('test-bench', 'checks.noFigures') : text}`);
    if (top === undefined || rank[st] > rank[top.status]) top = { status: st, text: `${m.name}: ${text}` };
  }
  if (top === undefined) return skip({ ...base, detail: tx('test-bench', 'check.wifi.nothing') });
  return {
    ...base,
    status: worst(statuses),
    value: top.text,
    detail: tx('test-bench', 'check.wifi.detail'),
    notes,
  };
}

function dns(x: Context): Check {
  const base = {
    id: 'dns' as const,
    title: 'DNS',
    uses: ['dnsCached' as const, 'dnsUpstream' as const],
    why: tx('test-bench', 'check.dns.why'),
  };
  if (!x.windows.some((w) => w.phase.kind === 'dns' || w.phase.kind === 'household'))
    return skip({ ...base, detail: tx('test-bench', 'check.dns.noPhase') });
  const sites = routerSites(x.data.dns.lookups.filter((l) => l.t >= x.t0 && l.t < x.end));
  if (sites.length === 0) return skip({ ...base, detail: tx('test-bench', 'check.dns.noLookups') });
  const cached = siteMedian(sites.flatMap((s) => (s.fromCache.median === undefined ? [] : [s.fromCache.median])));
  const passed = siteMedian(sites.flatMap((s) => (s.cold.median === undefined ? [] : [s.cold.median])));
  const statuses: Status[] = [];
  const notes: string[] = [];
  if (cached !== undefined) statuses.push(grade('dnsCached', cached, x.t));
  if (passed !== undefined) statuses.push(grade('dnsUpstream', passed, x.t));
  const errors = sites.reduce((a, s) => a + s.errors, 0);
  const unanswered = sites.reduce((a, s) => a + s.cold.failed + s.up.failed + s.passedOn.failed + s.fromCache.failed, 0);
  if (errors > 0) {
    statuses.push('fail');
    notes.push(tx('test-bench', 'checks.lookupsCameBackWithAnErrorNot', { value: count(errors) }));
  }
  if (unanswered > 0) {
    statuses.push('warn');
    notes.push(tx('test-bench', 'checks.lookupsGotNoAnswerInTime', { value: count(unanswered) }));
  }
  // the second lookup of a site, at once after the first: dnsmasq's cache should have it
  const again = x.data.dns.lookups.filter((l) => l.k === 'again' && l.fw !== null && l.t >= x.t0 && l.t < x.end);
  const hits = again.filter((l) => l.fw === 0).length;
  if (again.length > 0 && hits / again.length < 0.5) {
    statuses.push('warn');
    notes.push(
      tx('test-bench', 'checks.dnsmasqAnsweredOnlyOfRepeatedLookupsFrom', { value: count(hits), value2: count(again.length) }),
    );
  }
  return {
    ...base,
    status: worst(statuses),
    value: [
      cached === undefined ? undefined : tx('test-bench', 'checks.cachedTime', { time: ms(cached) }),
      passed === undefined ? undefined : tx('test-bench', 'checks.passedOn', { value: ms(passed) }),
    ]
      .filter((s) => s !== undefined)
      .join(' · '),
    detail:
      x.data.dns.via === 'dnsmasq'
        ? tx('test-bench', 'check.dns.detail.dnsmasq')
        : tx('test-bench', 'check.dns.detail.filter', { filter: viaNames[x.data.dns.via] }),
    notes,
  };
}

function overhead(x: Context): Check {
  const base = {
    id: 'overhead' as const,
    title: tx('test-bench', 'check.overhead.title'),
    uses: ['overhead' as const],
    why: tx('test-bench', 'check.overhead.why'),
  };
  const shares = x.data.router.flatMap((l) =>
    l.self === undefined || l.t < x.t0 || l.t >= x.end ? [] : [l.self.reduce((a, b) => a + b, 0)],
  );
  if (shares.length === 0) return skip({ ...base, detail: tx('test-bench', 'check.recordedNothing') });
  const mean = shares.reduce((a, b) => a + b, 0) / shares.length;
  const peak = Math.max(...shares);
  // what the members' polls cost the router's web side
  const web = x.data.router.flatMap((l) =>
    l.th === undefined || l.t < x.t0 || l.t >= x.end ? [] : [(l.th['rpcd'] ?? 0) + (l.th['uhttpd'] ?? 0)],
  );
  const webMean = web.length === 0 ? undefined : web.reduce((a, b) => a + b, 0) / web.length;
  return {
    ...base,
    status: grade('overhead', mean * 100, x.t),
    value: tx('test-bench', 'checks.ofACore', { value: pct(mean) }),
    detail: tx('test-bench', 'checks.theRecorderItsPingsAndItsDNS', { value: pct(mean), value2: pct(peak) }),
    notes: webMean === undefined ? [] : [tx('test-bench', 'checks.theRoutersWebSideRpcdUhttpdWhich', { value: pct(webMean) })],
  };
}

function quality(x: Context): Check {
  const base = {
    id: 'quality' as const,
    title: tx('test-bench', 'check.quality.title'),
    uses: ['clock' as const],
    why: tx('test-bench', 'check.quality.why'),
  };
  const reached = phasesReached(reportRun(x.data), x.data.meta.schedule.phases);
  const statuses: Status[] = [];
  const notes: string[] = [];
  let clock = 0;
  for (const m of x.data.meta.members) {
    const recs = x.data.records.get(m.id) ?? [];
    if (recs.length === 0) {
      statuses.push('fail');
      notes.push(tx('test-bench', 'check.quality.sentNothing', { name: m.name }));
      continue;
    }
    const t = memberTiming(recs, reached);
    clock = Math.max(clock, t.uncertainty ?? 0);
    if (t.marked < t.phases)
      notes.push(
        tx('test-bench', 'checks.startedOfItsPhases', { name: m.name, value: count(t.marked), value2: count(t.phases) }),
      );
    if (t.hidden) notes.push(tx('test-bench', 'check.quality.hidden', { name: m.name }));
    if (t.lost) notes.push(tx('test-bench', 'check.quality.lost', { name: m.name }));
    if (t.marked < t.phases || t.hidden || t.lost) statuses.push('warn');
  }
  statuses.push(grade('clock', clock, x.t));
  const ended = x.data.end?.reason;
  if (ended !== undefined && ended !== 'completed') {
    statuses.push('warn');
    notes.unshift(tx('test-bench', 'checks.theRunEndedEarly', { ended }));
  }
  return {
    ...base,
    status: worst(statuses),
    value: tx('test-bench', 'checks.clock', { value: ms(clock) }),
    detail: tx('test-bench', 'check.quality.detail'),
    notes,
  };
}

/** Every check of a finished run, in the report's order. A rehearsal (no traffic) has only data quality. */
export function runChecks(data: RunData, t: Thresholds): Check[] {
  const run = reportRun(data);
  const names = new Map(data.meta.members.map((m) => [m.id, m.name]));
  const x: Context = {
    data,
    t,
    t0: data.meta.t0,
    end: run.ended?.at ?? run.end,
    windows: runWindows(run, data.meta.schedule.phases),
    rows: latencyRows(data),
    name: (id) => (id === null ? tx('test-bench', 'check.theRouter') : (names.get(id) ?? id)),
  };
  if (data.meta.schedule.dry) return [quality(x)];
  return [
    addedCheck(
      x,
      'internet-latency',
      tx('test-bench', 'check.internetLatency.title'),
      'wanAdded',
      ['internet', 'wan', 'far'],
      WAN_KINDS,
      tx('test-bench', 'check.internetLatency.why'),
    ),
    addedCheck(
      x,
      'router-latency',
      tx('test-bench', 'check.routerLatency.title'),
      'lanAdded',
      ['router', 'ping'],
      LOAD_KINDS,
      tx('test-bench', 'check.routerLatency.why'),
    ),
    spikes(x),
    lanLoss(x),
    sqm(x),
    shaperReach(x),
    cpu(x),
    softnet(x),
    drops(x),
    offload(x),
    wifi(x),
    dns(x),
    overhead(x),
    quality(x),
  ];
}
