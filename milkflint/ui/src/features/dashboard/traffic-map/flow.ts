// The traffic map's drops: how many each device sends, how Smart Queue lets
// them through in turns (or how they stand in one line without it), and
// where each one is. A picture of the readings, not packets: a device's
// drops go by its rate, and a lane only overflows while Smart Queue really
// slows somebody down. Where things are is the caller's (stage.ts), so this
// is plain arithmetic and the tests run it.
import { LANE_FITS, LANE_HOLDS, LANES_EACH, type Point, type Way, WAYS } from './front';

/** Who sends: a device, "N more" on one branch, or what no device on the map accounts for. */
export interface Sender {
  key: string;
  /** Its lane in the stone. */
  lane: number;
  /** Each way as a part of what the line can carry, 0 to 1 (more when it moves things within the house). */
  share: readonly [number, number];
  /** The part of it that goes over the line; the rest stays in the house. */
  outside: readonly [number, number];
  /** Small, steady traffic, which Smart Queue lets go first. */
  small: boolean;
}

/** A line to follow, by px along it. */
export interface Track {
  long: number;
  /** How much of it is over the ball. */
  far: number;
  at: (s: number) => Point;
}

export interface Places {
  /** From a place on the ball to the stone (down), or from the stone to one (up). */
  outside: (way: Way, city: number) => Track;
  /** Between the stone and a device, the way its traffic goes; undefined when there's nothing to follow. */
  house: (way: Way, key: string) => Track | undefined;
  waiting: (way: Way, lane: number, k: number) => Point;
  single: (way: Way, k: number) => Point;
  singleHolds: (way: Way) => number;
  /** How far before the end of its way in one going down stands, as the `k`th in the one line, px. */
  singleTail: (k: number) => number;
  /** A place on the ball that can be seen now. */
  city: () => number;
}

export interface Drop {
  way: Way;
  key: string;
  lane: number;
  small: boolean;
  city: number;
  /** On its way to the router; in a queue there; on its way from it; or done there: it stays in the house, and nobody shows who it's for. */
  state: 'in' | 'wait' | 'out' | 'home';
  /** Never leaves the house. */
  inside: boolean;
  /** px along what it follows now */
  s: number;
  off: number;
  x: number;
  y: number;
  vx: number;
  vy: number;
  light: number;
  /** Let go of (the queue changed): it fades where it is. */
  gone: boolean;
}

export interface Burst {
  x: number;
  y: number;
  way: Way;
  key: string;
  t: number;
}

export interface Now {
  /** Smart Queue shapes the line; undefined: not known, and drawn as neither. */
  queue: boolean | undefined;
  /** Each way at its limit. */
  full: readonly [boolean, boolean];
  /** Smart Queue has slowed something in the last seconds. */
  slowing: boolean;
  senders: readonly Sender[];
}

/** Drops a second through a way that's full. */
const PACE = [18, 14] as const;
/** At most this many a second each way, however many devices are at it. */
const MOST = 30;
/** Speeds, px a second. */
const HOUSE = 260;
const LINE = 270;
/** Through the stone: along a lane, or straight across; small ones hurry. */
const ACROSS = 300;
const HURRY = 1.6;
/** As fast as it likes (a number, not Infinity: a new reading is a step of no seconds). */
const ANY = 1e6;
/** As near as this it's in its place, px. */
const THERE = 9;
const BURST_S = 0.45;
/** How far a sender slows down when one of its is turned back: from one queue only just, so it stays full. */
const LANE_SLOWS = 0.45;
const ONE_QUEUE_SLOWS = 0.6;

export interface Flow {
  readonly drops: readonly Drop[];
  readonly bursts: readonly Burst[];
  /** How lit each lane is, 0 to 1: it's let one go. */
  readonly turns: readonly (readonly number[])[];
  step: (seconds: number, now: Now, places: Places) => void;
  /** Called when one reaches the ball, or leaves it. */
  onBall: ((way: Way, city: number) => void) | undefined;
  clear: () => void;
}

interface Line {
  lanes: Drop[][];
  one: Drop[];
  credit: number;
  turn: number;
  due: Map<string, number>;
  /** How far a sender has slowed down after one of its was refused, 1 not at all. */
  slow: Map<string, number>;
}

const near = (v: number, to: number, rate: number, seconds: number): number => to + (v - to) * Math.exp(-rate * seconds);
const inPlace = (d: Point, at: Point): boolean => Math.hypot(d.x - at.x, d.y - at.y) < THERE;

export function trafficFlow(random: () => number = Math.random): Flow {
  let drops: Drop[] = [];
  let bursts: Burst[] = [];
  const line = (): Line => ({
    lanes: Array.from({ length: LANES_EACH }, () => []),
    one: [],
    credit: 0,
    turn: 0,
    due: new Map(),
    slow: new Map(),
  });
  let lines: readonly [Line, Line] = [line(), line()];
  const dark = (): number[] => Array.from({ length: LANES_EACH }, () => 0);
  const turns: [number[], number[]] = [dark(), dark()];
  let queued: boolean | undefined;
  /** What came from a device and went on to another since: that many needn't set out from the router by themselves. */
  let handed = 0;

  /** How many a second each sender sends. */
  function rates(way: Way, { senders, full, queue, slowing }: Now): number[] {
    const each = senders.map((s) => {
      const share = s.share[way];
      if (share <= 0) return 0;
      return s.small ? 1.1 : 0.35 + PACE[way] * Math.pow(Math.min(1.5, share), 0.75) * 0.8;
    });
    if (full[way]) {
      // the big ones share what the small ones leave, and push a little past it while the queue is slowing them
      const big = senders.map((s) => !s.small && s.share[way] * s.outside[way] > 0.2);
      const bigs = senders.reduce((n, s, i) => n + (big[i] === true ? s.share[way] : 0), 0);
      const others = each.reduce((n, r, i) => n + (big[i] === true ? 0 : r * (senders[i]?.small === true ? 0.25 : 1)), 0);
      const push = queue === true ? (slowing ? 1.5 : 0.98) : 1.6;
      for (const [i, s] of senders.entries())
        if (big[i] === true) each[i] = (Math.max(4, PACE[way] - others) * push * s.share[way]) / bigs;
    }
    const all = each.reduce((a, b) => a + b, 0);
    return all > MOST ? each.map((r) => (r * MOST) / all) : each;
  }

  function send(way: Way, s: Sender, l: Line, now: Now, places: Places): void {
    const inside = random() >= s.outside[way];
    const house = places.house(way, s.key);
    // what stays in the house and has nowhere to be drawn
    if (inside && house === undefined) return;
    if (inside && way === 0 && handed >= 1) {
      handed--;
      return;
    }
    const city = inside ? 0 : places.city();
    const from =
      way === 0
        ? inside
          ? places.waiting(0, s.lane, 0)
          : places.outside(0, city).at(0)
        : (house?.at(0) ?? places.waiting(1, s.lane, LANE_HOLDS));
    const drop: Drop = {
      way,
      key: s.key,
      lane: s.lane,
      small: s.small,
      city,
      state: 'in',
      inside,
      s: 0,
      off: (random() - 0.5) * (s.small ? 6 : 14),
      ...from,
      vx: 0,
      vy: 0,
      light: 0,
      gone: false,
    };
    if (way === 0) {
      if (inside) drop.state = 'out';
      else flow.onBall?.(0, city);
    } else if (house === undefined) arrive(drop, l, now, places);
    drops.push(drop);
  }

  /** At the queue: into its lane, or the one line, or refused. */
  function arrive(d: Drop, l: Line, { queue, full, slowing }: Now, places: Places): void {
    d.s = 0;
    if (queue === true) {
      const lane = l.lanes[d.lane] ?? [];
      const standing = lane.filter((x, k) => inPlace(x, places.waiting(d.way, d.lane, k))).length;
      if (standing >= LANE_HOLDS || lane.length >= LANE_FITS) {
        l.slow.set(d.key, LANE_SLOWS);
        // shown only while the router really turns some back
        if (slowing) bursts.push({ ...places.waiting(d.way, d.lane, lane.length), way: d.way, key: d.key, t: 0 });
        d.light = -1;
        return;
      }
      // where several share a lane, small ones go before the rest
      const at = d.small ? lane.findIndex((x) => !x.small) : -1;
      lane.splice(at === -1 ? lane.length : at, 0, d);
      d.state = 'wait';
    } else if (queue === false && full[d.way]) {
      if (l.one.length >= places.singleHolds(d.way)) {
        l.slow.set(d.key, ONE_QUEUE_SLOWS);
        d.light = -1;
        return;
      }
      l.one.push(d);
      d.state = 'wait';
    } else d.state = 'out';
  }

  /** Never leaves the house: on to a device that gets something from another one, or no further than the router. */
  function handOver(d: Drop, { senders }: Now, places: Places): void {
    const gets = senders
      .map((s) => ({ s, much: s.key === d.key ? 0 : s.share[0] * (1 - s.outside[0]) }))
      .filter(({ s, much }) => much > 0 && places.house(0, s.key) !== undefined);
    let at = random() * gets.reduce((n, g) => n + g.much, 0);
    const to = gets.find((g) => (at -= g.much) <= 0)?.s;
    d.s = 0;
    if (to === undefined) {
      d.state = 'home';
      return;
    }
    [d.way, d.key, d.lane, d.state] = [0, to.key, to.lane, 'out'];
    handed = Math.min(10, handed + 1);
  }

  /** Let through as fast as the line goes: small ones first, then each sender in turn; or simply the first in line. */
  function letGo(way: Way, l: Line, seconds: number, { queue, full }: Now, places: Places): void {
    l.credit = Math.min(1.2, l.credit + PACE[way] * seconds);
    for (let n = 0; n < 4 && l.credit > 0; n++) {
      let next: Drop | undefined;
      if (queue === true) {
        // the first of a lane, once it's there
        const ready = l.lanes.map(([d], lane) => {
          if (d === undefined) return undefined;
          return inPlace(d, places.waiting(way, lane, 0)) ? d : undefined;
        });
        let lane = ready.findIndex((d) => d?.small === true);
        for (let k = 1; k <= ready.length && lane === -1; k++) {
          const i = (l.turn + k) % ready.length;
          if (ready[i] !== undefined) l.turn = lane = i;
        }
        next = l.lanes[lane]?.shift();
      } else next = l.one.shift();
      if (next === undefined) break;
      l.credit -= next.small ? 0.25 : 1;
      if (queue === true) turns[way][next.lane] = 1;
      next.state = 'out';
      next.s = 0;
      // the one line on the way up has gone through the tube already
      if (way === 1 && queue === false && full[1]) {
        const { long, far } = places.outside(1, next.city);
        next.s = Math.max(0, long - far - 8);
      }
    }
  }

  function move(d: Drop, l: Line, seconds: number, now: Now, places: Places): void {
    d.light = d.light < 0 ? -1 : near(d.light, d.gone ? 0 : 1, 10, seconds);
    if (d.light < 0) return;
    // let go of where it stood
    if (d.gone && d.state === 'wait') return;
    let to: Point;
    // no faster than this, px a second: one that crosses the stone is seen to
    let most = ANY;
    const across = ACROSS * (d.small ? HURRY : 1);
    if (d.state === 'in') {
      const track = d.way === 0 ? places.outside(0, d.city) : places.house(1, d.key);
      if (track === undefined) {
        d.gone = true;
        return;
      }
      const { far } = track;
      d.s += (d.s < far ? 60 + 190 * (d.s / far) : LINE) * seconds;
      to = track.at(d.s);
      to.y += d.off * (d.way === 0 ? 0.8 * Math.max(0, Math.min(1, (d.s - far) / 40)) : 0.25);
      // one queue on the way down stands in the tube, before the line's slow end
      const stands = d.way === 0 && now.queue === false && now.full[0];
      if (d.s >= track.long - (stands ? places.singleTail(l.one.length) : 6)) {
        if (d.gone) d.light = -1;
        else if (d.way === 1 && d.inside) handOver(d, now, places);
        else arrive(d, l, now, places);
      }
    } else if (d.state === 'out') {
      const track = d.way === 0 ? places.house(0, d.key) : places.outside(1, d.city);
      if (track === undefined) {
        d.light = -1;
        return;
      }
      const { far } = track;
      const past = far === 0 ? 0 : Math.max(0, d.s - (track.long - far));
      // through the stone first, to where its way out starts
      if (d.s === 0 && !inPlace(d, track.at(0))) most = across;
      else
        d.s +=
          (d.way === 0
            ? HOUSE
            : past > 0
              ? 250 - 190 * Math.min(1, past / far)
              : now.queue === false && now.full[1]
                ? 370
                : LINE) * seconds;
      to = track.at(d.s);
      const room = d.way === 0 ? 0.25 : 0.8 * Math.max(0, Math.min(1, (track.long - far - d.s) / 40)) * Math.min(1, d.s / 60);
      to.y += d.off * room;
      if (d.s >= track.long) {
        d.light = -1;
        if (d.way === 1) flow.onBall?.(1, d.city);
      }
    } else if (d.state === 'home') {
      // into the stone, and gone
      to = places.waiting(1, d.lane, LANE_HOLDS);
      most = across;
      if (inPlace(d, to)) d.gone = true;
    } else {
      const k = l.lanes[d.lane]?.indexOf(d) ?? -1;
      to = k >= 0 ? places.waiting(d.way, d.lane, k) : places.single(d.way, Math.max(0, l.one.indexOf(d)));
      most = across;
    }
    const pull = 1 - Math.exp(-20 * seconds);
    const [x, y] = [d.x, d.y];
    // along the stone at its pace, but into the lane's height as soon as it's in
    d.x += Math.sign(to.x - d.x) * Math.min(Math.abs(to.x - d.x) * pull, most * seconds);
    d.y += (to.y - d.y) * pull;
    // how it moves, evened out, for its tail
    const even = 1 - Math.exp(-14 * seconds);
    const per = Math.max(seconds, 0.001);
    d.vx += ((d.x - x) / per - d.vx) * even;
    d.vy += ((d.y - y) / per - d.vy) * even;
  }

  const flow: Flow = {
    get drops() {
      return drops;
    },
    get bursts() {
      return bursts;
    },
    turns,
    onBall: undefined,
    step(seconds, now, places) {
      if (now.queue !== queued) {
        // what waits is let go of, and the picture finds its new shape
        for (const l of lines) for (const d of [...l.one, ...l.lanes.flat()]) d.gone = true;
        lines = [line(), line()];
        queued = now.queue;
      }
      const there = new Set(now.senders.map((s) => s.key));
      for (const way of WAYS) {
        const l = lines[way];
        const each = rates(way, now);
        for (const [i, s] of now.senders.entries()) {
          const slow = near(l.slow.get(s.key) ?? 1, 1, 0.7, seconds);
          l.slow.set(s.key, slow);
          const due = (l.due.get(s.key) ?? random()) + (each[i] ?? 0) * slow * seconds * (0.8 + 0.4 * random());
          l.due.set(s.key, due >= 1 ? due - 1 : due);
          if (due >= 1) send(way, s, l, now, places);
        }
        // a sender that left takes what waits with it
        const staying = (list: Drop[]): Drop[] => {
          const left = list.filter((d) => !there.has(d.key));
          for (const d of left) d.gone = true;
          return left.length === 0 ? list : list.filter((d) => there.has(d.key));
        };
        l.lanes = l.lanes.map(staying);
        l.one = staying(l.one);
        for (const map of [l.due, l.slow]) for (const key of map.keys()) if (!there.has(key)) map.delete(key);
        // a line that isn't full any more has no queue
        letGo(way, l, now.queue === false && !now.full[way] ? 1 : seconds, now, places);
        for (const [lane, light] of turns[way].entries()) turns[way][lane] = near(light, 0, 6, seconds);
      }
      for (const d of drops) move(d, lines[d.way], seconds, now, places);
      drops = drops.filter((d) => d.light >= 0 && !(d.gone && d.light < 0.03));
      for (const b of bursts) b.t += seconds / BURST_S;
      bursts = bursts.filter((b) => b.t < 1);
    },
    clear() {
      drops = [];
      bursts = [];
      lines = [line(), line()];
      handed = 0;
    },
  };
  return flow;
}
