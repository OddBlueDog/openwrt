// What draws the traffic map: the internet's ball, the line's tubes, the
// stone, the streams and the drops on one canvas, in one loop. It knows
// nothing of the page, which tells it what to show (stage.ts), so it can run
// in a worker (worker.ts): however long the page takes over a new reading's
// graphs and figures, the next frame of this comes on time. A reading only
// sets where things are heading: every width, place and level eases there,
// so a jump from one reading to the next is a glide. The loop runs while the
// map is on screen; with reduced motion there's none, and each reading is
// drawn once, already where it's going, without the drops.
import { type Ball, internetBall } from './ball';
import { type Burst, type Drop, type Places, type Sender, type Track, trafficFlow } from './flow';
import {
  BALL,
  type Front,
  frontOf,
  inTube,
  type Point,
  singleFile,
  singleFileHolds,
  singleFileTail,
  tubeLong,
  waitingAt,
  type Way,
  WAYS,
} from './front';
import type { MapLayout } from './geometry';
import { type Colours, css, mix, type Pen, pen, type Rgb } from './ink';
import { clock, type Glide, glideAt, near, type Spring, spring, still } from './motion';
import { type EdgePoint, routerStone } from './stone';
import { lineTubes } from './tubes';

/** What a link moves, as wide as its traffic each way (model.ts, streamWidth). */
export interface Stream {
  key: string;
  down: number;
  up: number;
}
/** From the stone to a row, over its branch's place when the map has one. */
export interface Leaf extends Stream {
  branch: string;
  row: string;
  /** Passes behind the others, and fainter ("N more"'s, which may cross them). */
  behind?: boolean;
}

/** A device's row, as the streams that end at it need it. */
export interface RowNow {
  /** Its middle, in the list. */
  y: Glide;
  /** 0 to 1: how much of it there is. */
  light: Glide;
  /** Folded away behind "N more". */
  folded: boolean;
}

/** A reading, as the map shows it. */
export interface Scene {
  layout: MapLayout;
  /** From the stone to each branch's place, in the layout's order; none when narrow. */
  trunks: readonly Stream[];
  leaves: readonly Leaf[];
  /** Who sends what; each one's key is its leaf's. */
  senders: readonly Sender[];
  /** The line: how full each way is, 0 to 1. */
  level: readonly [number, number];
  full: readonly [boolean, boolean];
  /** Smart Queue shapes it; undefined when that isn't known. */
  queue: boolean | undefined;
  /** It has dropped or marked something in the last seconds. */
  slowing: boolean;
  /** 0 to 1: how much later than usual the internet answers. */
  late: number;
  /** No internet. */
  lost: boolean;
  /** How busy each core is, and all of them together, 0 to 1. */
  cores: readonly number[];
  average: number;
  /** The streams to pick out (a hovered device's way), by key; all of them alike when undefined. */
  lit: ReadonlySet<string> | undefined;
}

/** What the page tells the engine. Plain data: it may have to cross to a worker. */
export type Told =
  | {
      kind: 'scene';
      scene: Scene;
      rows: ReadonlyMap<string, RowNow>;
      /** How far the list is scrolled, px. */
      scrolled: number;
      /** The canvas's pixels to one of the page's. */
      ratio: number;
    }
  | { kind: 'scroll'; top: number }
  | { kind: 'look'; x: number; y: number }
  | { kind: 'colours'; colours: Colours }
  /** `still`: with reduced motion nothing runs, and what it's told is drawn once. */
  | { kind: 'run'; running: boolean; still: boolean };

/** What the page works out for it before it starts. */
export interface Start {
  colours: Colours;
  /** Along the stone's edge (stone.ts). */
  edge: readonly EdgePoint[];
  /** How long the page has been open, seconds: the ball has been turning since then. */
  age: number;
}

export interface Engine {
  tell: (what: Told) => void;
  stop: () => void;
}

const WIDTH = 3.2;
const LIGHT = 14;
const LEVEL = 2.4;

/** Longest step anything takes at once: a tab that comes back doesn't jump. */
const LONGEST_S = 0.05;

// ---- how it's drawn ----

/** Each way's middle, off the middle of a stream that carries both, px. */
const APART = { wide: 8, narrow: 4.5 } as const;
/** Between streams that leave the same place, and how far that goes. */
const BESIDE = 4;
const MOST_BESIDE = 12;
/** Where a stream fades out, at the edges of a list that scrolls. */
const FADE_PX = 26;
const CORNER = 16;
/** How strong a stream's colour is over the card, and one that isn't picked out. */
const BODY = { light: 0.24, dark: 0.34 } as const;
const DIMMED = 0.18;
const BEHIND = 0.6;
/** A drop's size, and a small one's. */
const DROP = 4;
const SMALL_DROP = 2.8;

interface LiveStream {
  want: Leaf | Stream;
  /** Widths each way. */
  ways: [Spring, Spring];
  light: Spring;
  /** Gone from the scene: it drains, then goes. */
  leaving: boolean;
}

/** A stretch of a stream: the points along it, and the same as a line to draw. */
interface Line {
  points: readonly Point[];
  path: Path2D;
}
function lineOf(points: readonly Point[]): Line {
  const path = new Path2D();
  for (const { x, y } of points) path.lineTo(x, y);
  return { points, path };
}
/** A leaf's line, and what it was worked out from: the rest of that only a new scene changes. */
interface LeafLine extends Line {
  y: number;
  off: number;
}
/** A way through the house, and the two lines it's made of. */
interface House {
  trunk: Line | undefined;
  leaf: Line;
  track: Track;
}

/** Drawn alike, if not as tall: things may go from one to the other. */
export const sameShape = (a: MapLayout, b: MapLayout): boolean => a.kind === b.kind && a.width === b.width;

const ease = (v: number): number => {
  const c = Math.max(0, Math.min(1, v));
  return c * c * (3 - 2 * c);
};

/** One bend from a place to another, leaving and arriving level. */
function bend(from: Point, to: Point): Point[] {
  const m = (from.x + to.x) / 2;
  return Array.from({ length: 17 }, (_, i) => {
    const t = i / 16;
    const u = 1 - t;
    const [a, b, c, d] = [u * u * u, 3 * u * u * t, 3 * u * t * t, t * t * t];
    return { x: a * from.x + (b + c) * m + d * to.x, y: (a + b) * from.y + (c + d) * to.y };
  });
}

/** A line to follow, by px along it. */
function trackOf(points: readonly Point[]): Track {
  const at = [0];
  for (let i = 1; i < points.length; i++) {
    const [p, q] = [points[i - 1], points[i]];
    if (p !== undefined && q !== undefined) at.push((at[i - 1] ?? 0) + Math.hypot(q.x - p.x, q.y - p.y));
  }
  const long = at[at.length - 1] ?? 0;
  return {
    long,
    far: 0,
    at(s) {
      const i = Math.max(
        1,
        at.findIndex((v) => v >= Math.min(s, long)),
      );
      const [p, q] = [points[i - 1], points[i]];
      if (p === undefined || q === undefined) return { x: 0, y: 0 };
      const [from, to] = [at[i - 1] ?? 0, at[i] ?? 0];
      const f = Math.max(0, Math.min(1, (s - from) / Math.max(0.01, to - from)));
      return { x: p.x + (q.x - p.x) * f, y: p.y + (q.y - p.y) * f };
    },
  };
}

/** Draws the map on a canvas, the page's or a worker's; `drawn` is called once there's something on it. */
export function mapEngine(
  canvas: HTMLCanvasElement | OffscreenCanvas,
  { colours: first, edge, age, drawn }: Start & { drawn: () => void },
): Engine {
  const context = pen(canvas);
  const trunks = new Map<string, LiveStream>();
  const leaves = new Map<string, LiveStream & { want: Leaf }>();
  const flow = trafficFlow();
  const tubes = lineTubes();
  const stone = routerStone(edge);
  const ball: Ball = internetBall(age);
  flow.onBall = ball.touch;
  let scene: Scene | undefined;
  let front: Front | undefined;
  const level: [number, number] = [0, 0];
  let cores: number[] = [];
  let average = 0;
  let time = 0;
  let rows: ReadonlyMap<string, RowNow> = new Map();
  let [scrolled, ratio] = [0, 1];
  let [running, stands] = [false, false];
  let frame: number | undefined;
  let last: number | undefined;
  /** The moment that's drawn, by the clock the rows glide by. */
  let moment = 0;
  let shown = false;
  let colours = first;
  // The streams' lines, each way, and the ways through the house along them: kept from frame to frame, as between
  // two readings most of them stay where they are. A new scene starts them over; a row that moves, its own.
  const trunkLines = [new Map<string, Line | undefined>(), new Map<string, Line | undefined>()] as const;
  const leafLines = [new Map<string, LeafLine>(), new Map<string, LeafLine>()] as const;
  const houses = [new Map<string, House>(), new Map<string, House>()] as const;

  // ---- where things are ----

  /** A row's middle on the map now, and how much of it shows (it fades where the list is cut off). */
  function rowAt(key: string, { list, height }: MapLayout): { y: number; light: number } {
    const row = rows.get(key);
    if (row === undefined) return { y: height / 2, light: 0 };
    const light = Math.max(0, glideAt(row.light, moment).at);
    const { at: y } = glideAt(row.y, moment);
    if (list.content <= list.height + 1) return { y: list.top + y, light };
    const at = list.top + y - scrolled;
    const foot = list.top + list.height;
    const seen = ease((at - list.top + 4) / FADE_PX) * ease((foot + 4 - at) / FADE_PX);
    return { y: Math.max(list.top - 6, Math.min(foot + 6, at)), light: light * seen };
  }

  /** Where the streams leave the stone, each way. */
  function leaving(way: Way, layout: MapLayout): Point {
    const { x, y, size } = layout.stone;
    return layout.kind === 'wide'
      ? { x: x + size * 0.38, y: y + size * (way === 0 ? -0.135 : 0.16) }
      : { x: x + (way === 0 ? APART.narrow : -APART.narrow), y: y + size * 0.3 };
  }

  /** The way from the stone to a branch's place. */
  function trunkLine(way: Way, branch: string, layout: MapLayout): Line | undefined {
    const known = trunkLines[way];
    if (known.has(branch)) return known.get(branch);
    const i = scene?.trunks.findIndex((t) => t.key === branch) ?? -1;
    const node = layout.branches[i]?.node;
    const line =
      node === undefined
        ? undefined
        : lineOf(bend(leaving(way, layout), { x: node.x, y: node.y + (way === 0 ? -APART.wide : APART.wide) }));
    known.set(branch, line);
    return line;
  }

  /** Where a leaf leaves its branch's place, off its middle: side by side in the rows' order, so none cross. */
  const beside = new Map<string, number>();
  /** The leaves in the order they're drawn: those that pass behind the others first. */
  let ordered: readonly (LiveStream & { want: Leaf })[] = [];
  /** Both of those, once the leaves there are have changed. */
  function arrange(): void {
    beside.clear();
    const mates = new Map<string, Leaf[]>();
    for (const { want } of leaves.values()) {
      if (rows.get(want.row)?.folded === false) mates.set(want.branch, [...(mates.get(want.branch) ?? []), want]);
    }
    for (const list of mates.values())
      for (const [i, l] of list.entries()) {
        const off = (i - (list.length - 1) / 2) * BESIDE;
        beside.set(l.key, Math.max(-MOST_BESIDE, Math.min(MOST_BESIDE, off)));
      }
    ordered = [...leaves.values()].sort((a, b) => Number(b.want.behind === true) - Number(a.want.behind === true));
  }

  function leafPoints(way: Way, leaf: Leaf, layout: MapLayout, y: number, off: number): Point[] {
    const apart = way === 0 ? -1 : 1;
    if (layout.kind === 'narrow') {
      // down the stem, round a corner, and across
      const from = leaving(way, layout);
      const to = y + apart * APART.narrow;
      const r = Math.min(CORNER, Math.max(0, to - from.y));
      const corner = Array.from({ length: 7 }, (_, i) => {
        const t = i / 6;
        return { x: from.x + r * t * t, y: to - r * (1 - t) * (1 - t) };
      });
      return [from, ...corner, { x: layout.list.x + 2, y: to }];
    }
    const node = layout.branches[scene?.trunks.findIndex((t) => t.key === leaf.branch) ?? -1]?.node;
    if (node === undefined) return [];
    return bend({ x: node.x, y: node.y + apart * APART.wide + off }, { x: layout.list.x + 2, y: y + apart * APART.wide });
  }

  /** The way from a branch's place to a row. */
  function leafLine(way: Way, leaf: Leaf, layout: MapLayout): Line {
    const { y } = rowAt(leaf.row, layout);
    const off = beside.get(leaf.key) ?? 0;
    const was = leafLines[way].get(leaf.key);
    if (was?.y === y && was.off === off) return was;
    const line = { ...lineOf(leafPoints(way, leaf, layout, y, off)), y, off };
    leafLines[way].set(leaf.key, line);
    return line;
  }

  const places: Places = {
    outside(way, city) {
      if (front === undefined) return { long: 0, far: 0, at: () => ({ x: 0, y: 0 }) };
      const f = front;
      const far = (150 * f.ball.r) / BALL;
      const tube = tubeLong(f);
      const from = (s: number): Point =>
        s < far ? ball.over(f, way, city, Math.max(0, s / far)) : inTube(f, way, Math.min(1, (s - far) / tube));
      const long = far + tube;
      return { long, far, at: way === 0 ? from : (s) => from(long - s) };
    },
    house(way, key) {
      const stream = leaves.get(key);
      if (scene === undefined || stream === undefined || stream.leaving) return undefined;
      const trunk = trunkLine(way, stream.want.branch, scene.layout);
      const leaf = leafLine(way, stream.want, scene.layout);
      const was = houses[way].get(key);
      if (was?.trunk === trunk && was?.leaf === leaf) return was.track;
      const points = [...(trunk?.points ?? []), ...leaf.points];
      const track = trackOf(way === 0 ? points : points.reverse());
      houses[way].set(key, { trunk, leaf, track });
      return track;
    },
    waiting: (way, lane, k) => (front === undefined ? { x: 0, y: 0 } : waitingAt(front, way, lane, k)),
    single: (way, k) => (front === undefined ? { x: 0, y: 0 } : singleFile(front, way, k)),
    singleHolds: (way) => (front === undefined ? 0 : singleFileHolds(front, way)),
    singleTail: (k) => (front === undefined ? 0 : singleFileTail(front, k)),
    city: () => (front === undefined ? 0 : ball.city(front)),
  };

  // ---- moving ----

  function step(seconds: number): void {
    if (scene === undefined) return;
    const jump = seconds === Infinity;
    const to = (s: Spring, target: number, stiffness: number): Spring =>
      jump ? still(target) : spring(s, target, seconds, stiffness);
    const count = leaves.size;
    for (const streams of [trunks, leaves])
      for (const [key, s] of streams) {
        s.ways = [to(s.ways[0], s.leaving ? 0 : s.want.down, WIDTH), to(s.ways[1], s.leaving ? 0 : s.want.up, WIDTH)];
        s.light = to(s.light, scene.lit === undefined || scene.lit.has(key) ? 1 : DIMMED, LIGHT);
        if (s.leaving && s.ways[0].at + s.ways[1].at < 0.1) streams.delete(key);
      }
    if (leaves.size !== count) arrange();
    const now = { milk: scene.queue !== false, late: scene.late, lost: scene.lost, level };
    if (jump) {
      [level[0], level[1]] = scene.level;
      cores = [...scene.cores];
      ({ average } = scene);
      ball.settle(now);
      flow.clear();
      return;
    }
    time += seconds;
    for (const w of WAYS) level[w] = near(level[w], scene.level[w], LEVEL, seconds);
    cores = scene.cores.map((c, i) => near(cores[i] ?? 0, c, 2.6, seconds));
    average = near(average, scene.average, 2.6, seconds);
    flow.step(seconds, scene, places);
    stone.step(seconds, cores);
    ball.step(seconds, now);
  }

  // ---- drawing ----

  /**
   * A stretch of a stream. Its colour is mixed with the card's rather than
   * let through, so where streams of one way run together they're one.
   */
  function ribbon(c: Pen, { points, path }: Line, width: number, ink: Rgb, alpha: number): void {
    if (alpha < 0.005 || points.length < 2) return;
    c.lineWidth = Math.max(1, width);
    c.strokeStyle = css(mix(colours.card, ink, alpha));
    c.stroke(path);
  }

  /** A thread where nothing flows, and as wide as the traffic where it does. */
  function stream(c: Pen, line: Line, way: Way, width: number, light: number, strength = 1): void {
    ribbon(c, line, 1, colours.thread, Math.max(0, 1 - width) * light);
    if (width > 0.2)
      ribbon(c, line, width, colours.ways[way], (colours.dark ? BODY.dark : BODY.light) * light * strength * Math.min(1, width));
  }

  function drawStreams(c: Pen, layout: MapLayout): void {
    c.lineCap = 'butt';
    c.lineJoin = 'round';
    const width = (s: LiveStream, w: Way): number => Math.max(0, s.ways[w].at);
    for (const w of WAYS) {
      for (const [key, s] of trunks) {
        const line = trunkLine(w, key, layout);
        if (line !== undefined) stream(c, line, w, width(s, w), s.light.at);
      }
      if (layout.kind === 'narrow') drawStem(c, w, layout);
      for (const s of ordered) {
        const { light } = rowAt(s.want.row, layout);
        if (light < 0.01) continue;
        stream(c, leafLine(w, s.want, layout), w, width(s, w), light * s.light.at, s.want.behind === true ? BEHIND : 1);
      }
    }
  }

  /** Down the stem from the stone, the streams together: narrower past each row that takes its own. */
  function drawStem(c: Pen, w: Way, layout: MapLayout): void {
    const from = leaving(w, layout);
    const turns = [...leaves.values()]
      .map((s) => ({ width: Math.max(0, s.ways[w].at), light: s.light.at, ...{ at: rowAt(s.want.row, layout) } }))
      .filter((t) => t.at.light > 0.01)
      .sort((a, b) => a.at.y - b.at.y);
    // widths as their traffic adds up: by their squares
    let left = turns.reduce((sum, t) => sum + t.width ** 2, 0);
    let { y } = from;
    for (const t of turns) {
      const next = Math.max(y, t.at.y - CORNER);
      ribbon(
        c,
        lineOf([
          { x: from.x, y },
          { x: from.x, y: next + 1 },
        ]),
        Math.min(8, Math.sqrt(left)),
        left > 0.04 ? colours.ways[w] : colours.thread,
        left > 0.04 ? (colours.dark ? BODY.dark : BODY.light) * Math.max(...turns.map((v) => v.light)) : 1,
      );
      left = Math.max(0, left - t.width ** 2);
      y = next;
    }
  }

  /** The colour of what's drawn there: the stone and the ball have their own light. */
  function inkAt(x: number, y: number, way: Way, small: boolean, f: Front): Rgb {
    const { x: sx, size } = f.stone;
    const inStone = Math.abs(x - sx) < size * 0.375 && Math.abs(y - f.stone.y) < size * 0.42;
    const overBall = Math.hypot(x - f.ball.x, y - f.ball.y) < f.ball.r;
    // over the milk the card's colours show better than the light ones
    const lifted = inStone || (overBall && ball.milk() < 0.5);
    const set = lifted ? colours.inside : colours;
    return small ? set.small : set.ways[way];
  }

  const litOf = (key: string): number => leaves.get(key)?.light.at ?? (scene?.lit === undefined ? 1 : DIMMED);

  /** A drop's colour, and its tail's two ends, by the colour they're made from: there are many, of a few colours. */
  const dropInks = new WeakMap<Rgb, { whole: string; tail: string; end: string }>();
  function dropInk(ink: Rgb): { whole: string; tail: string; end: string } {
    const known = dropInks.get(ink) ?? { whole: css(ink), tail: css(ink, 0.55), end: css(ink, 0) };
    dropInks.set(ink, known);
    return known;
  }

  function drawDrop(c: Pen, d: Drop, f: Front, scale: number): void {
    const ink = inkAt(d.x, d.y, d.way, d.small, f);
    const leaf = leaves.get(d.key);
    // one that runs to a row that's cut off, or folded away, fades with it
    const seen =
      leaf === undefined || scene === undefined || d.state === 'wait' || Math.abs(d.x - f.stone.x) < f.stone.size / 2
        ? 1
        : (d.way === 0 ? d.state === 'out' : d.state === 'in')
          ? rowAt(leaf.want.row, scene.layout).light
          : 1;
    const alpha = Math.max(0, d.light) * litOf(d.key) * seen;
    if (alpha < 0.02) return;
    // smaller the further off it is
    const out = f.side * (d.x - f.ball.x);
    const tube = (126 * f.ball.r) / BALL;
    const size = (d.small ? SMALL_DROP : DROP) * scale * (out < tube ? Math.max(0.5, 1 - (tube - out) / (2.2 * f.ball.r)) : 1);
    const quick = Math.hypot(d.vx, d.vy);
    const { whole, tail: strong, end } = dropInk(ink);
    c.globalAlpha = Math.min(1, alpha);
    if (quick > 60) {
      const long = Math.min(17, quick * 0.06) * scale;
      const [x, y] = [d.x - (d.vx / quick) * long, d.y - (d.vy / quick) * long];
      const tail = c.createLinearGradient(d.x, d.y, x, y);
      tail.addColorStop(0, strong);
      tail.addColorStop(1, end);
      c.beginPath();
      c.moveTo(d.x, d.y);
      c.lineTo(x, y);
      c.lineWidth = size * 1.7;
      c.strokeStyle = tail;
      c.stroke();
    }
    c.beginPath();
    c.arc(d.x, d.y, size, 0, 2 * Math.PI);
    c.fillStyle = whole;
    c.fill();
    if (!d.small) return;
    c.globalAlpha = Math.min(1, 0.7 * alpha);
    c.beginPath();
    c.arc(d.x, d.y, size * 2.05, 0, 2 * Math.PI);
    c.lineWidth = 1.5 * scale;
    c.strokeStyle = whole;
    c.stroke();
  }

  /** One too many: it bursts at the back of its own lane, which tells its sender to slow down. */
  function drawBurst(c: Pen, b: Burst, scale: number): void {
    c.lineWidth = (1.6 * (1 - b.t) + 0.4) * scale;
    c.strokeStyle = css(colours.inside.ways[b.way], (1 - b.t) * litOf(b.key));
    for (let k = 0; k < 6; k++) {
      const a = (k * Math.PI) / 3 + 0.4;
      const [from, to] = [(2 + 4 * b.t) * scale, (4 + 6 * b.t) * scale];
      c.beginPath();
      c.moveTo(b.x + Math.cos(a) * from, b.y + Math.sin(a) * from);
      c.lineTo(b.x + Math.cos(a) * to, b.y + Math.sin(a) * to);
      c.stroke();
    }
  }

  function draw(): void {
    if (scene === undefined || front === undefined || context === null) return;
    const { layout } = scene;
    const c = context;
    const [w, h] = [Math.round(layout.width * ratio), Math.round(layout.height * ratio)];
    if (canvas.width !== w || canvas.height !== h) {
      canvas.width = w;
      canvas.height = h;
    }
    c.setTransform(ratio, 0, 0, ratio, 0, 0);
    c.clearRect(0, 0, layout.width, layout.height);
    drawStreams(c, layout);
    ball.draw(c, front, colours, ratio);
    ball.drawFront(c, front, colours);
    tubes.draw(c, front, colours, level, time);
    // one queue stands in no lanes; what a stone too small for them would show is only stripes
    const lanes = scene.queue === true ? flow.turns : undefined;
    stone.draw(c, front, colours, { cores, average, lanes }, ratio);
    const scale = Math.max(0.6, Math.min(1, layout.stone.size / 200));
    for (const d of flow.drops) drawDrop(c, d, front, scale);
    c.globalAlpha = 1;
    for (const b of flow.bursts) drawBurst(c, b, scale);
    stone.drawEdges(c, front, colours, cores);
    if (!shown) {
      shown = true;
      drawn();
    }
  }

  // ---- the loop ----

  function tick(now: number): void {
    const seconds = last === undefined ? 0 : Math.min(LONGEST_S, (now - last) / 1000);
    last = now;
    moment = clock(now);
    step(seconds);
    draw();
    frame = requestAnimationFrame(tick);
  }

  /** Runs while there's something to see; with reduced motion, draws what there is once. */
  function run(): void {
    if (stands || !running || scene === undefined) {
      if (frame !== undefined) cancelAnimationFrame(frame);
      frame = undefined;
    } else if (frame === undefined) {
      last = undefined;
      frame = requestAnimationFrame(tick);
    }
    if (!stands) return;
    moment = Infinity;
    step(Infinity);
    draw();
  }

  /** What a new reading changes: where things are heading, which the loop takes them to. */
  function show(next: Scene): void {
    const before = scene;
    scene = next;
    if (front === undefined || before?.layout !== next.layout) front = frontOf(next.layout);
    // in the scene's order, whatever order they first came in: it's how they lie side by side
    const renew = <S extends Stream>(live: Map<string, LiveStream & { want: S }>, wanted: readonly S[]): void => {
      const kept = new Map(live);
      live.clear();
      for (const want of wanted) {
        const s = kept.get(want.key);
        live.set(
          want.key,
          s === undefined
            ? { want, ways: [still(0), still(0)], light: still(1), leaving: false }
            : Object.assign(s, { want, leaving: false }),
        );
      }
      for (const [key, s] of kept) if (!live.has(key)) live.set(key, Object.assign(s, { leaving: true }));
    };
    renew(trunks, next.trunks);
    renew(leaves, next.leaves);
    for (const known of [...trunkLines, ...leafLines, ...houses]) known.clear();
    arrange();
    // the map changed shape: what's on its way would fly across it
    if (before !== undefined && !sameShape(before.layout, next.layout)) flow.clear();
  }

  return {
    tell(what) {
      switch (what.kind) {
        case 'scene':
          ({ rows, scrolled, ratio } = what);
          show(what.scene);
          run();
          return;
        case 'scroll':
          scrolled = what.top;
          if (stands) draw();
          return;
        case 'look':
          ball.lookAt(what.x, what.y);
          return;
        case 'colours':
          ({ colours } = what);
          if (stands) draw();
          return;
        case 'run':
          ({ running, still: stands } = what);
          run();
      }
    },
    stop() {
      if (frame !== undefined) cancelAnimationFrame(frame);
      frame = undefined;
      ball.stop();
    },
  };
}
