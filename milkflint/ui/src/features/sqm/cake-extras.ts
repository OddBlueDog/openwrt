import { tx } from '@/i18n/core';
// Smart Queue's settings on the Advanced sheet that are sch_cake module
// parameters: MilkFlint's features/tuning/bin/cake-shaper writes them from
// milkflint options (when they change, and after sqm sets up a queue), and
// sch_cake takes them as it runs. Unset is 0, as upstream; so is anything
// but 1 to 1000 µs:
// - cake.sparse_ahead: how far ahead of the shaper a new flow's packet may
//   go on a download (sparse_ahead_us); experimental, on the Download tab;
// - cake.wake_slack: how late the shaper's timer may go off, so that packets
//   leave together, both ways (wake_slack_us); on the Queue tab.
// And one of ifb's, which ifb-direct there writes the same way:
// - cake.ifb_direct "0": the download's ifb hands what CAKE lets through back
//   to the router from a tasklet, as upstream, not straight from CAKE's
//   dequeue (direct_xmit off). Unset is on; on the Queue tab too.
// No imports from the app, so the tests (ui/tests) load it as it is.

export interface CakeExtras {
  /** µs as text; '' off */
  sparseAhead: string;
  /** µs as text; '' 0 */
  wakeSlack: string;
  /** ifb hands a shaped download back straight from CAKE's dequeue */
  ifbDirect: boolean;
}

export const cakeExtrasDefaults: CakeExtras = { sparseAhead: '', wakeSlack: '', ifbDirect: true };

/** The most cake-shaper takes for either, µs */
export const CAKE_EXTRA_MAX = 1000;

/** How far ahead the sheet offers: '' is off, the default */
export const sparseAheadChoices = ['', '100', '250', '500'];

/** The delays the sheet offers: '' is 0, the default */
export const wakeSlackChoices = ['', '300'];

function micros(value: string | undefined): string {
  if (value === undefined || !/^\d{1,4}$/.test(value)) return '';
  const n = Number(value);
  return n > 0 && n <= CAKE_EXTRA_MAX ? String(n) : '';
}

/** The settings as cake-shaper and ifb-direct read them: whatever they would ignore is the default. */
export function cakeExtrasOf(sparseAhead: string | undefined, wakeSlack?: string, ifbDirect?: string): CakeExtras {
  return { sparseAhead: micros(sparseAhead), wakeSlack: micros(wakeSlack), ifbDirect: ifbDirect !== '0' };
}

/** A figure as typed that cake-shaper takes, or none; written as it is, so no leading 0 */
export function isCakeExtra(value: string): boolean {
  return value === '' || micros(value) === value;
}

/** milkflint.cake's options for the settings; undefined is unset, the default */
export function cakeExtrasOptions(e: CakeExtras): Record<'sparse_ahead' | 'wake_slack' | 'ifb_direct', string | undefined> {
  return {
    sparse_ahead: e.sparseAhead === '' ? undefined : e.sparseAhead,
    wake_slack: e.wakeSlack === '' ? undefined : e.wakeSlack,
    ifb_direct: e.ifbDirect ? undefined : '0',
  };
}

/** "Off (default)", "Up to 250 µs ahead" */
export function sparseAheadLabel(value: string | number): string {
  const us = value === '' ? 0 : Number(value);
  return us === 0 ? tx('sqm', 'cakeExtras.offDefault') : tx('sqm', 'cakeExtras.upToSAhead', { us: String(us) });
}

/** "0 µs (default)", "300 µs" */
export function wakeSlackLabel(value: string): string {
  return value === '' ? tx('sqm', 'cakeExtras.wakeSlack.default') : tx('sqm', 'cakeExtras.wakeSlack.us', { us: value });
}

/** What sch_cake has now for the sheet: its parameters (null without one), and whether it's loaded at all */
export interface CakeExtrasLive {
  sparseAhead: number | null;
  wakeSlack: number | null;
  /** ifb's direct_xmit; null without it, or with ifb not loaded */
  ifbDirect: boolean | null;
  /** sch_cake is loaded */
  loaded: boolean;
}

/** A parameter sch_cake is loaded without: this image doesn't have it */
export function cakeParamMissing(value: unknown, live: CakeExtrasLive | undefined): boolean {
  return live !== undefined && live.loaded && value === null;
}

/**
 * When sch_cake has something other than what's saved, what it has:
 * undefined while they agree, or when it isn't known
 */
function inUseNow(saved: string, now: number | null | undefined, text: (us: number) => string): string | undefined {
  if (now === undefined || now === null || now === Number(saved)) return undefined;
  return tx('sqm', 'cakeExtras.inUseNow', { value: text(now) });
}

export function sparseAheadNow(saved: string, live: CakeExtrasLive | undefined): string | undefined {
  return inUseNow(saved, live?.sparseAhead, (us) =>
    us === 0 ? tx('common', 'off') : tx('sqm', 'cakeExtras.upToSAhead2', { sparseAhead: String(us) }),
  );
}

export function wakeSlackNow(saved: string, live: CakeExtrasLive | undefined): string | undefined {
  return inUseNow(saved, live?.wakeSlack, (us) => tx('sqm', 'cakeExtras.wakeSlack.us', { us: String(us) }));
}

export function ifbDirectNow(saved: boolean, live: CakeExtrasLive | undefined): string | undefined {
  const now = live?.ifbDirect;
  if (now === undefined || now === null || now === saved) return undefined;
  return tx('sqm', 'cakeExtras.inUseNow', { value: now ? tx('common', 'on') : tx('common', 'off') });
}
