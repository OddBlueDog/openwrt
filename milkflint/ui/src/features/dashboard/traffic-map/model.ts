import { tx } from '@/i18n/core';
// The traffic map's model: the ways out of the router (each Wi-Fi band, the
// cables), the devices on each, which of them show and which wait behind
// "N more", how full the line is, how wide a rate's stream is, and whose the
// drops are. Plain data and pure functions, so the tests run them.
import { inSubnet } from '@/lib/api/network';
import type { BusyDevice } from '../model';
import { displayBand, shapingShare } from '../model';
import type { Dashboard } from '../use-dashboard';
import type { Sender } from './flow';
import { LANES_EACH } from './front';

/** Below this a device, or a link, is idle (bit/s, one way). */
export const IDLE_BPS = 8000;

/** The line counts as nearly full from here (Smart Queue's own mark, model.ts's SHAPING_BUSY). */
export const LINE_BUSY = 0.8;

/** The branch every wired device is on. */
export const CABLE = 'cable';
/** Wi-Fi devices whose band the router didn't say. */
const ANY_WIFI = 'wifi';

export interface MapDevice {
  key: string;
  /** Its MAC, when known: its page on All devices. */
  mac: string | undefined;
  name: string | undefined;
  /** The branch it's on: a band ("5 GHz") or CABLE. */
  branch: string;
  /** bit/s; undefined until it's been measured */
  down: number | undefined;
  up: number | undefined;
}

export interface Branch {
  key: string;
  label: string;
  wifi: boolean;
  /** The radio is down (not switched off: that one isn't listed). */
  broken: boolean;
  /** Devices on it now. */
  count: number;
  /** All its devices together, bit/s; undefined when none has been measured. */
  down: number | undefined;
  up: number | undefined;
}

const MAC = /^[0-9a-f]{2}(?::[0-9a-f]{2}){5}$/i;

/**
 * The devices on the map. Not every address with connections through the
 * router is a device on a cable: one that's connected in from outside (a
 * VPN's) has neither a MAC nor a LAN address, and one that left keeps its
 * connections in the router's table for a while, but it doesn't answer and
 * moves nothing.
 */
export function mapDevices(
  rows: readonly BusyDevice[],
  { answering, lan }: Partial<Pick<Dashboard, 'answering' | 'lan'>>,
): MapDevice[] {
  const own = lan?.['ipv4-address']?.[0];
  const there = ({ key, ip, wifi, down, up }: BusyDevice): boolean =>
    wifi !== undefined ||
    ((MAC.test(key) || (ip !== undefined && own !== undefined && inSubnet(ip, own.address, own.mask))) &&
      (answering === undefined || answering.has(key.toLowerCase()) || Math.max(down ?? 0, up ?? 0) >= IDLE_BPS));
  return rows.filter(there).map((r) => ({
    key: r.key,
    mac: MAC.test(r.key) ? r.key : undefined,
    name: r.name,
    branch: r.wifi === undefined ? CABLE : (r.wifi.band ?? ANY_WIFI),
    down: r.down,
    up: r.up,
  }));
}

/** Known rates added up; undefined when none is known. */
function total(rates: readonly (number | undefined)[]): number | undefined {
  const known = rates.filter((r) => r !== undefined);
  return known.length === 0 ? undefined : known.reduce((a, b) => a + b, 0);
}

/** The ways out of the router, fastest band first and the cables last: every band that's on, with devices or not. */
export function branchesOf(d: Pick<Dashboard, 'radios' | 'wired'>, devices: readonly MapDevice[]): Branch[] {
  const bands = new Map<string, boolean>();
  for (const r of d.radios) if (!r.off && r.band !== undefined) bands.set(r.band, !r.up && bands.get(r.band) !== false);
  for (const x of devices) if (x.branch !== CABLE && !bands.has(x.branch)) bands.set(x.branch, false);
  const ghz = (band: string): number => {
    const n = Number.parseFloat(band);
    return Number.isNaN(n) ? 0 : n;
  };
  const branch = (key: string, over: Pick<Branch, 'label' | 'wifi' | 'broken'>, least = 0): Branch => {
    const on = devices.filter((x) => x.branch === key);
    return {
      key,
      ...over,
      count: Math.max(on.length, least),
      down: total(on.map((x) => x.down)),
      up: total(on.map((x) => x.up)),
    };
  };
  const out = [...bands]
    .sort(([a], [b]) => ghz(b) - ghz(a))
    .map(([key, broken]) => branch(key, { label: key === ANY_WIFI ? 'Wi-Fi' : displayBand(key), wifi: true, broken }));
  // a wired device that's only on the network, with nothing through the router, is counted but has no row
  const cable = branch(CABLE, { label: tx('dashboard', 'clientsCard.ethernet'), wifi: false, broken: false }, d.wired ?? 0);
  return cable.count > 0 ? [...out, cable] : out;
}

// ---- which devices show ----

/** The devices, busiest first, kept from reading to reading so the order holds still. */
export interface Order {
  readonly keys: readonly string[];
  /** Each one's traffic, both ways, evened out over a few readings. */
  readonly rates: ReadonlyMap<string, number>;
}
export const NO_ORDER: Order = { keys: [], rates: new Map() };

/** A device passes the one above it only when it's clearly busier. */
const clearlyBusier = (a: number, b: number): boolean => a > 1.5 * b + 200_000;

/**
 * The order after a new reading. Rates jump every two seconds; the list
 * mustn't: each is evened out, and a device moves up only once it's clearly
 * busier than the one above. A new one goes in by its rate. `held` (someone's
 * pointing at the list) moves nothing.
 */
export function settle(prev: Order, devices: readonly MapDevice[], held = false): Order {
  const rates = new Map<string, number>();
  for (const d of devices) {
    const before = prev.rates.get(d.key);
    // not measured this time: as it was
    const now = d.down === undefined && d.up === undefined ? (before ?? 0) : (d.down ?? 0) + (d.up ?? 0);
    rates.set(d.key, before === undefined ? now : before + (now - before) / 2);
  }
  const rate = (key: string | undefined): number => (key === undefined ? 0 : (rates.get(key) ?? 0));
  const keys = prev.keys.filter((k) => rates.has(k));
  const known = new Set(keys);
  for (const d of devices) {
    if (known.has(d.key)) continue;
    known.add(d.key);
    const at = keys.findIndex((k) => rate(k) < rate(d.key));
    keys.splice(at === -1 ? keys.length : at, 0, d.key);
  }
  for (let moved = !held; moved;) {
    moved = false;
    for (let i = 0; i + 1 < keys.length; i++) {
      const [a, b] = [keys[i], keys[i + 1]];
      if (a === undefined || b === undefined || !clearlyBusier(rate(b), rate(a))) continue;
      keys[i] = b;
      keys[i + 1] = a;
      moved = true;
    }
  }
  return { keys, rates };
}

export interface Shown {
  /** The devices with a row of their own, branch by branch (so no two streams cross), busiest first in each. */
  rows: MapDevice[];
  /** The quieter ones, behind "N more". */
  folded: MapDevice[];
  /** How many there would be to show (one branch's, while it's picked). */
  pool: number;
}

export function show(
  order: Order,
  devices: readonly MapDevice[],
  branches: readonly Branch[],
  {
    only,
    all,
    slots,
    keep,
  }: {
    only: string | undefined;
    all: boolean;
    slots: number;
    /** The device someone's on: busier ones that join don't push it behind "N more". */
    keep?: string | undefined;
  },
): Shown {
  const byKey = new Map(devices.map((d) => [d.key, d]));
  const pool = order.keys.flatMap((k) => {
    const d = byKey.get(k);
    return d === undefined || (only !== undefined && d.branch !== only) ? [] : [d];
  });
  // the last slot is "N more"'s, when there have to be some
  const room = all || pool.length <= slots ? pool.length : Math.max(1, slots - 1);
  const kept = pool.findIndex((d) => d.key === keep);
  if (kept >= room) pool.splice(room - 1, 0, ...pool.splice(kept, 1));
  const place = new Map(branches.map((b, i) => [b.key, i]));
  const at = (d: MapDevice): number => place.get(d.branch) ?? branches.length;
  return {
    rows: pool.slice(0, room).sort((a, b) => at(a) - at(b)),
    folded: pool.slice(room),
    pool: pool.length,
  };
}

/** What devices do together, by branch: "N more"'s streams. */
export function byBranch(devices: readonly MapDevice[]): Map<string, { down: number; up: number }> {
  const sums = new Map<string, { down: number; up: number }>();
  for (const d of devices) {
    const s = sums.get(d.branch) ?? { down: 0, up: 0 };
    s.down += d.down ?? 0;
    s.up += d.up ?? 0;
    sums.set(d.branch, s);
  }
  return sums;
}

// ---- how full the line is ----

/** The line's speed as typed on Home, kbit/s each way (milkflint.line); a way left out follows Smart Queue. */
export interface LineSpeed {
  down?: number | undefined;
  up?: number | undefined;
}

export interface LineUse {
  /** The fuller way. */
  way: 'down' | 'up';
  /** 0 to 1. */
  share: number;
  /** bit/s */
  rate: number;
  limit: number;
}

/** What each way is measured against, bit/s: the speed typed, else the limit Smart Queue runs at. */
export function lineLimits(
  typed: LineSpeed | undefined,
  cake: readonly { download: boolean; bandwidth: number | undefined }[],
): { down: number | undefined; up: number | undefined } {
  const way = (kbit: number | undefined, download: boolean): number | undefined => {
    const limit = kbit !== undefined ? kbit * 1000 : cake.find((c) => c.download === download)?.bandwidth;
    return limit === undefined || limit <= 0 ? undefined : limit;
  };
  return { down: way(typed?.down, true), up: way(typed?.up, false) };
}

/** How full the line is each way; undefined without a limit to measure against. */
export interface Uses {
  down: LineUse | undefined;
  up: LineUse | undefined;
}
export function lineUses(
  now: { down: number | undefined; up: number | undefined },
  limits: { down: number | undefined; up: number | undefined },
): Uses {
  const of = (way: 'down' | 'up'): LineUse | undefined => {
    const [limit, rate] = [limits[way], now[way]];
    if (limit === undefined || rate === undefined) return undefined;
    return { way, limit, rate, share: Math.min(1, shapingShare({ rate, bandwidth: limit })) };
  };
  return { down: of('down'), up: of('up') };
}
export function fullerWay({ down, up }: Uses): LineUse | undefined {
  return up !== undefined && (down === undefined || up.share > down.share) ? up : down;
}

/**
 * The device behind at least half of what fills the line, if it's clear which.
 * A Wi-Fi device's rate counts what it moves within the house too: one that
 * moves more than the line does, or two that could each be it, name nobody.
 */
export function mostlyBy(use: LineUse | undefined, devices: readonly MapDevice[]): MapDevice | undefined {
  if (use === undefined || use.share < LINE_BUSY) return undefined;
  const [first, ...others] = devices.filter((d) => (d[use.way] ?? 0) >= use.rate / 2);
  return first === undefined || others.length > 0 || (first[use.way] ?? 0) > 1.25 * use.rate ? undefined : first;
}

// ---- how a rate is drawn ----

/** How far round a device's ring its part of the line goes, in hundredths: a little when it's hardly any, and never half. */
export const ringPart = (share: number): number => (share < 0.0005 ? 0 : Math.min(46, Math.round(3 + 43 * Math.sqrt(share))));

/**
 * A stream's width one way, px: it grows with the rate's square root, so a
 * phone's trickle still shows beside a big download. `slim` where they all
 * share a narrow stem.
 */
export function streamWidth(bps: number | undefined, slim = false): number {
  if (bps === undefined || bps < IDLE_BPS) return 0;
  return slim ? Math.min(7, 1.25 + 4 * Math.sqrt(bps / 500e6)) : Math.min(15, 1.25 + 9.5 * Math.sqrt(bps / 500e6));
}

/** What a line of no known speed is taken to carry at least, for how many drops a rate is, bit/s. */
const CARRIES_AT_LEAST = 100e6;

/** What each way can carry: its limit, or without one the most it has carried in the last hour. */
export function lineCarries(
  limits: { down: number | undefined; up: number | undefined },
  busiest: { down: number; up: number },
): { down: number; up: number } {
  return {
    down: limits.down ?? Math.max(CARRIES_AT_LEAST, busiest.down),
    up: limits.up ?? Math.max(CARRIES_AT_LEAST, busiest.up),
  };
}

/** Up to here, both ways, what a device moves counts as small: a call, a game, a sensor (bit/s, and as a part of the line). */
const SMALL_BPS = 2e6;
const SMALL_SHARE = 0.08;
/** Traffic no row accounts for is drawn from this much, bit/s, and this part of the line's. */
const REST_BPS = 200_000;
const REST_SHARE = 0.08;
/** What the devices move and the line doesn't is taken to stay in the house from this much, bit/s, and this part of theirs. */
const HOME_BPS = 1e6;
const HOME_SHARE = 0.25;
/** The key of what no row accounts for. */
export const REST = 'rest';

/**
 * Who sends the map's drops: its rows' devices and "N more", and whatever
 * crosses the line that none of them accounts for (a device nobody measures,
 * the router itself). The busiest have a lane each in the stone, the others
 * share the last one. A device's rate counts what it moves within the house
 * too; how much of it crosses the line is known only for all of them
 * together, so each is taken to send the same part of its traffic out.
 */
export function sendersOf(
  moving: readonly { key: string; down: number | undefined; up: number | undefined }[],
  line: { down: number | undefined; up: number | undefined },
  carries: { down: number; up: number },
): Sender[] {
  const ways = ['down', 'up'] as const;
  const sums = ways.map((w) => moving.reduce((n, m) => n + (m[w] ?? 0), 0));
  const outside = ways.map((w, i) => {
    const sum = sums[i] ?? 0;
    const over = line[w];
    // with no internet, nothing goes there
    if (over === undefined) return 0;
    // the two are counted at different places and moments, and pages like this one come from the router itself
    return sum - over <= Math.max(HOME_BPS, HOME_SHARE * sum) ? 1 : over / sum;
  });
  const share = (bps: number | undefined, w: 'down' | 'up'): number =>
    bps === undefined || bps < IDLE_BPS ? 0 : bps / carries[w];
  const senders = moving
    .map((m): Sender => {
      const shares = [share(m.down, 'down'), share(m.up, 'up')] as const;
      return {
        key: m.key,
        lane: 0,
        share: shares,
        outside: [outside[0] ?? 0, outside[1] ?? 0],
        small: Math.max(m.down ?? 0, m.up ?? 0) <= SMALL_BPS && Math.max(...shares) <= SMALL_SHARE,
      };
    })
    .filter((s) => s.share[0] + s.share[1] > 0);
  const [down = 0, up = 0] = ways.map((w, i) => {
    const over = (line[w] ?? 0) - (sums[i] ?? 0);
    return over >= REST_BPS && over >= REST_SHARE * (line[w] ?? 0) ? over / carries[w] : 0;
  });
  if (down + up > 0) senders.push({ key: REST, lane: 0, share: [down, up], outside: [1, 1], small: false });
  const busiest = [...senders].sort((a, b) => Math.max(...b.share) - Math.max(...a.share));
  const own = senders.length <= LANES_EACH ? LANES_EACH : LANES_EACH - 1;
  const lanes = new Map(senders.filter((s) => busiest.indexOf(s) < own).map((s, i) => [s.key, i]));
  return senders.map((s) => ({ ...s, lane: lanes.get(s.key) ?? LANES_EACH - 1 }));
}
