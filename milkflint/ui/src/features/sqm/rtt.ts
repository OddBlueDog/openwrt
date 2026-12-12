// Smart Queue's round-trip settings (More settings): sch_cake module
// parameters that features/tuning/bin/cake-shaper writes from milkflint.cake
// (at boot, when they change, and after sqm sets up a queue). Unset is off:
// - cake.rtt_track "1": CAKE measures each TCP connection's round trips
//   where it crosses the internet connection (rtt_track), at the devices
//   cake-shaper names in rtt_wan;
// - cake.rwnd_clamp: needs rtt_track; downloads are held to their share,
//   each keeping about this much queue: "auto", which follows the download's
//   latency target (rwndAutoMs, as cake-shaper works it out), or 1 to 4 ms,
//   all sch_cake takes (rwnd_clamp). A number works only below the latency
//   target.
// cake-shaper writes the allowance 0 while rtt_track is off, whatever it
// says, and the page turns it off with it, so a save never leaves it set
// under a measurement that's off. Turning the measurement on in the form puts
// the allowance, if it's off, at Automatic; nothing else ever picks one. A
// new install has both on (files/uci-defaults.sh).
// No imports from the app, so the tests (ui/tests) load it as it is.

/** The allowance that follows the latency target, as milkflint.cake.rwnd_clamp holds it */
export const RWND_AUTO = 'auto';

/** The allowances the page offers beside Automatic, ms: every one sch_cake takes ('' is off) */
export const rwndChoices = ['1', '2', '3', '4'] as const;

/** The largest sch_cake takes, ms (its CAKE_RWND_MAX_MS), as cake-shaper has it */
export const RWND_MAX = 4;

export interface RttForm {
  rttTrack: boolean;
  /** 'auto', or ms as text; '' off */
  rwndClamp: string;
}

/** A whole number from 1 to max as cake-shaper reads it (four digits at most, leading zeros dropped), as text; '' for anything else, off */
function wholeOf(value: string | undefined, max: number): string {
  if (value === undefined || !/^\d{1,4}$/.test(value)) return '';
  const n = Number(value);
  return n >= 1 && n <= max ? String(n) : '';
}

/** The settings as cake-shaper reads them: whatever it would ignore is off. A value set by hand that it takes is kept as it is. */
export function rttOf(track: string | undefined, rwnd: string | undefined): RttForm {
  return {
    rttTrack: track === '1',
    rwndClamp: rwnd === RWND_AUTO ? RWND_AUTO : wholeOf(rwnd, RWND_MAX),
  };
}

/**
 * Automatic's allowance at a latency target (ms), in ms: two fifths of the
 * target in whole ms, 1 to RWND_MAX (1 ms at Low's 2.5 ms, 2 ms at
 * Standard's 5 ms), as cake-shaper works it out from the queue's rtt (a
 * fiftieth of it); null where the target can't be told
 */
export function rwndAutoMs(targetMs: number | null): number | null {
  if (targetMs === null) return null;
  return Math.min(RWND_MAX, Math.max(1, Math.floor(targetMs * 0.4 + 1e-9)));
}

/** Whether an allowance works with the download's latency target (ms, null if it can't be told): Automatic always, a number only below it */
export function rwndWorks(value: string, targetMs: number | null): boolean {
  return value === '' || value === RWND_AUTO || targetMs === null || Number(value) < targetMs;
}

/**
 * The two after the measurement's switch moves in the form: off turns the
 * allowance off as well; on puts an allowance that's off at that moment at
 * Automatic, and leaves one that isn't as it is.
 */
export function rttSwitched(f: RttForm, on: boolean): RttForm {
  if (!on) return { rttTrack: false, rwndClamp: '' };
  return { rttTrack: true, rwndClamp: f.rwndClamp === '' ? RWND_AUTO : f.rwndClamp };
}

/**
 * milkflint.cake's options a save writes, by what changed from `was`; an
 * option left out is left alone, undefined is unset. Turning the
 * measurement off unsets the allowance, a value cake-shaper ignores too.
 */
export function rttOptions(f: RttForm, was: RttForm, isNew: boolean): Record<string, string | undefined> {
  const out: Record<string, string | undefined> = {};
  const changed = (key: keyof RttForm): boolean => isNew || f[key] !== was[key];
  const turnedOff = !f.rttTrack && changed('rttTrack');
  if (changed('rttTrack')) out['rtt_track'] = f.rttTrack ? '1' : undefined;
  if (changed('rwndClamp') || turnedOff) out['rwnd_clamp'] = f.rttTrack && f.rwndClamp !== '' ? f.rwndClamp : undefined;
  return out;
}

/** "2.5", with no more decimals than it needs */
export function msText(ms: number): string {
  return String(Math.round(ms * 100) / 100);
}

/** An allowance's choice: "Off", "Automatic (1 ms)" (what it comes to at this target, when that can be told), "3 ms" */
export function rwndLabel(value: string, targetMs: number | null): string {
  if (value === '') return 'Off';
  if (value !== RWND_AUTO) return `${value} ms`;
  const ms = rwndAutoMs(targetMs);
  return ms === null ? 'Automatic' : `Automatic (${String(ms)} ms)`;
}

/** A choice as the page offers it, and why it can't be picked when it can't */
export interface RttChoice {
  value: string;
  label: string;
  disabled: boolean;
}

/** The allowances to offer: off, Automatic and each sch_cake takes; one that doesn't work at this target can't be picked */
export function rwndOptions(current: string, targetMs: number | null): RttChoice[] {
  const values: string[] = ['', RWND_AUTO, ...rwndChoices];
  if (!values.includes(current)) values.push(current);
  return values.map((v) => ({ value: v, label: rwndLabel(v, targetMs), disabled: v !== current && !rwndWorks(v, targetMs) }));
}

/** "4 ms", "2 ms and 4 ms" */
function msList(values: readonly string[]): string {
  const ms = values.map((v) => `${v} ms`);
  return ms.length <= 1 ? (ms[0] ?? '') : `${ms.slice(0, -1).join(', ')} and ${ms.at(-1) ?? ''}`;
}

/** Why some of the page's allowances can't be picked at this target (ms); undefined when they all can */
export function rwndLeftOut(targetMs: number | null): string | undefined {
  const out = rwndChoices.filter((v) => !rwndWorks(v, targetMs));
  if (targetMs === null || out.length === 0) return undefined;
  const target = `the latency target, ${msText(targetMs)} ms here`;
  return out.length === rwndChoices.length
    ? `A set time works only below ${target}, so only Automatic can be picked.`
    : `${msList(out)} can’t be picked: a set time works only below ${target}.`;
}

/** Why the allowance set doesn't work at this target; undefined when it does */
export function rwndTooHigh(value: string, targetMs: number | null): string | undefined {
  if (rwndWorks(value, targetMs) || targetMs === null) return undefined;
  const fits = rwndChoices.filter((v) => rwndWorks(v, targetMs));
  return `${value} ms doesn’t work with a ${msText(targetMs)} ms latency target: only below it. Choose Automatic${
    fits.length === 0 ? '' : `, ${msList(fits).replace(' and ', ' or ')}`
  } or Off.`;
}

/** What sch_cake has now, from milkflint.cake_rtt: null where the module (or the router) doesn't say */
export interface RttLive {
  track: boolean | null;
  /** the devices it measures at (rtt_wan) */
  wan: string[] | null;
  rwndClamp: number | null;
  /** connections being measured now (rtt_stats' conns), while it's on */
  conns: number | null;
  /** downloads held in the last second (rwnd_stats' conns), while that's on */
  held: number | null;
}

const count = (n: number, one: string, many: string): string => `${n.toLocaleString('en')} ${n === 1 ? one : many}`;

/**
 * The measurement's live line: what it's doing while it's on, as sch_cake
 * has it, or what it has now when that isn't what's saved; undefined when
 * there's nothing to say (both off, or the module doesn't say)
 */
export function rttTrackNow(saved: boolean, live: RttLive | undefined): string | undefined {
  if (live === undefined || live.track === null) return undefined;
  if (live.track !== saved) return `In use now: ${live.track ? 'on' : 'off'}.`;
  if (!live.track) return undefined;
  if (live.wan !== null && live.wan.length === 0) return 'On, but no internet device is named yet, so nothing is measured.';
  const where = live.wan === null ? '' : `, at ${live.wan.join(', ')}`;
  return live.conns === null ? `On${where}.` : `Measuring ${count(live.conns, 'connection', 'connections')} now${where}.`;
}

/**
 * The allowance's live line: how many downloads it holds while it's on, or
 * what sch_cake has when that isn't what's saved (Automatic's as it comes to
 * at the saved latency target, targetMs; where that can't be told, whatever
 * is in use counts as it)
 */
export function rwndNow(saved: RttForm, live: RttLive | undefined, targetMs: number | null): string | undefined {
  const now = live?.rwndClamp;
  if (now === null || now === undefined) return undefined;
  // while the measurement is off, cake-shaper writes 0 whatever is saved
  const on = saved.rttTrack && saved.rwndClamp !== '';
  const want = !on
    ? 0
    : saved.rwndClamp === RWND_AUTO
      ? (rwndAutoMs(targetMs) ?? (now === 0 ? 1 : now))
      : Number(saved.rwndClamp);
  if (now !== want) return `In use now: ${now === 0 ? 'off' : `${String(now)} ms`}.`;
  if (now === 0 || live?.held === null || live?.held === undefined) return undefined;
  return `Holding ${count(live.held, 'download', 'downloads')} now.`;
}
