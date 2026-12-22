// The router on the traffic map: MilkFlint's stone. Inside it are Smart
// Queue's lanes, each lit as its turn comes (one plain queue has none); its
// struck edges are the processor's cores, lit as far as each is busy, and
// the glow behind it is all of them together.
import { LOGO_SIZE, STONE } from '@/lib/logo';
import { coreArcs, type Front, gateX, laneBack, LANES_EACH, laneY, STONE_BOX, WAYS } from './front';
import { blank, type Colours, css, mix, type Pen, pen, shaded, sheen } from './ink';

/** The stone's middle in the logo's square. */
const MIDDLE = [32, 33] as const;
/** From its edge out to the cores', and how thick those are, in the stone's units. */
const OUT = 13;
const THICK = 6;

/** The faces it's chipped to, in the logo's square, and how each takes a light from the top left. */
const FACES: readonly (readonly [readonly number[], string])[] = [
  [[14, 16, 33, 5, 40, 6, 36, 17, 21, 23], sheen(0.1)],
  [[40, 6, 56, 20, 50, 25, 36, 17], sheen(0.045)],
  [[6, 42, 11, 18, 21, 23, 15, 40], sheen(0.055)],
  [[56, 20, 58, 42, 51, 42, 50, 25], shaded(0.12)],
  [[58, 42, 42, 61, 38, 54, 51, 42], shaded(0.22)],
  [[42, 61, 18, 61, 22, 54, 38, 54], shaded(0.16)],
  [[18, 61, 6, 42, 15, 40, 22, 54], shaded(0.07)],
];

export interface EdgePoint {
  x: number;
  y: number;
  /** Degrees round the stone, clockwise from the right. */
  a: number;
}

/** Points along the stone's edge, a little outside it, in the stone's units from its middle. The page works them out: a worker has no SVG. */
export function stoneEdge(): EdgePoint[] {
  const path = document.createElementNS('http://www.w3.org/2000/svg', 'path');
  path.setAttribute('d', STONE);
  const long = path.getTotalLength();
  const scale = STONE_BOX / LOGO_SIZE;
  return Array.from({ length: 480 }, (_, i) => {
    const at = path.getPointAtLength((i / 480) * long);
    const [x, y] = [(at.x - MIDDLE[0]) * scale, (at.y - MIDDLE[1]) * scale];
    const out = 1 + OUT / Math.hypot(x, y);
    return { x: x * out, y: y * out, a: ((Math.atan2(y, x) * 180) / Math.PI + 360) % 360 };
  }).sort((p, q) => p.a - q.a);
}

interface Spark {
  x: number;
  y: number;
  vx: number;
  vy: number;
  t: number;
  life: number;
}

export interface Stone {
  step: (seconds: number, cores: readonly number[]) => void;
  draw: (
    c: Pen,
    front: Front,
    colours: Colours,
    now: {
      /** Each core, 0 to 1, and all of them together. */
      cores: readonly number[];
      average: number;
      /** Smart Queue's lanes show; how lit each is, by way. */
      lanes: readonly (readonly number[])[] | undefined;
    },
    /** The canvas's pixels to one of the page's. */
    ratio: number,
  ) => void;
  /** Over the drops: the cores' edges and their sparks. */
  drawEdges: (c: Pen, front: Front, colours: Colours, cores: readonly number[]) => void;
}

/** The stone itself, which never changes, as a picture in the canvas's own pixels: where it goes, and its size, in those. */
interface Body {
  picture: HTMLCanvasElement | OffscreenCanvas;
  x: number;
  y: number;
  size: number;
  /** What it was drawn for. */
  of: { stone: Front['stone']; ratio: number; ink: Colours['stone'] };
}

export function routerStone(round: readonly EdgePoint[]): Stone {
  const shape = new Path2D(STONE);
  let arcs: EdgePoint[][] = [];
  /** Each core's whole stretch of the edge. */
  let stretches: Path2D[] = [];
  let body: Body | undefined;
  let sparks: Spark[] = [];

  /** Into the stone's units, whichever way the line runs: the stone itself never turns round. */
  function within(c: Pen, { stone }: Front, paint: () => void): void {
    c.save();
    c.translate(stone.x, stone.y);
    c.scale(stone.size / STONE_BOX, stone.size / STONE_BOX);
    paint();
    c.restore();
  }

  function arcsFor(count: number): EdgePoint[][] {
    if (arcs.length === count) return arcs;
    arcs = coreArcs(count).map(([from, to]) => round.filter((p) => p.a >= from && p.a <= to));
    stretches = arcs.map((arc) => along(arc, 1));
    return arcs;
  }

  /** The first part of a stretch of the edge, 0 to 1 of it. */
  function along(arc: readonly EdgePoint[], part: number): Path2D {
    const path = new Path2D();
    const count = Math.max(2, Math.ceil(arc.length * part));
    for (let i = 0; i < count; i++) {
      const p = arc[i];
      if (p !== undefined) path.lineTo(p.x, p.y);
    }
    return path;
  }

  /** Struck from the flint, with its faces: drawn once for the place and size it has. */
  function bodyFor({ stone }: Front, { stone: ink }: Colours, ratio: number): Body | undefined {
    const was = body?.of;
    if (
      was?.ratio === ratio &&
      was.ink === ink &&
      was.stone.x === stone.x &&
      was.stone.y === stone.y &&
      was.stone.size === stone.size
    )
      return body;
    const scale = (stone.size / LOGO_SIZE) * ratio;
    const middle = { x: stone.x * ratio, y: stone.y * ratio };
    // from a whole pixel to a whole pixel, so it goes onto the canvas as it is
    const reach = Math.ceil(MIDDLE[1] * scale) + 2;
    const [x, y, size] = [Math.floor(middle.x) - reach, Math.floor(middle.y) - reach, 2 * reach + 1];
    const picture = blank(size, size);
    const c = pen(picture);
    if (c === null) return undefined;
    c.translate(middle.x - x, middle.y - y);
    c.scale(scale, scale);
    c.translate(-MIDDLE[0], -MIDDLE[1]);
    c.fillStyle = css(ink);
    c.fill(shape);
    c.clip(shape);
    for (const [corners, shade] of FACES) {
      c.beginPath();
      for (let i = 0; i < corners.length; i += 2) c.lineTo(corners[i] ?? 0, corners[i + 1] ?? 0);
      c.closePath();
      c.fillStyle = shade;
      c.fill();
    }
    body = { picture, x, y, size, of: { stone, ratio, ink } };
    return body;
  }

  return {
    step(seconds, cores) {
      for (const [i, arc] of arcsFor(cores.length).entries()) {
        const busy = cores[i] ?? 0;
        // a busy one throws sparks
        if (Math.random() >= Math.max(0, busy - 0.55) * 60 * seconds) continue;
        const from = arc[Math.floor((arc.length - 1) * Math.min(1, busy))];
        if (from === undefined) continue;
        const way = Math.atan2(from.y, from.x) + (Math.random() - 0.5) * 1.3;
        const quick = 70 + 120 * Math.random();
        sparks.push({
          x: from.x,
          y: from.y,
          vx: Math.cos(way) * quick,
          vy: Math.sin(way) * quick,
          t: 0,
          life: 0.2 + 0.28 * Math.random(),
        });
      }
      for (const s of sparks) {
        s.t += seconds;
        s.vy += 90 * seconds;
        s.x += s.vx * seconds;
        s.y += s.vy * seconds;
      }
      // never over the words under it
      sparks = sparks.filter((s) => s.t < s.life && s.y < 0.5 * STONE_BOX);
    },

    draw(c, front, colours, { average, lanes }, ratio) {
      within(c, front, () => {
        // as far as the card goes, on a phone
        const reach = Math.min(158, (Math.min(front.stone.x, front.stone.y) * STONE_BOX) / front.stone.size);
        const glow = c.createRadialGradient(0, 0, 60, 0, 0, reach);
        glow.addColorStop(0, css(colours.ember, 0.6 * average));
        glow.addColorStop(1, css(colours.ember, 0));
        c.fillStyle = glow;
        c.beginPath();
        c.arc(0, 0, reach, 0, 2 * Math.PI);
        c.fill();
      });
      const it = bodyFor(front, colours, ratio);
      if (it !== undefined) c.drawImage(it.picture, it.x / ratio, it.y / ratio, it.size / ratio, it.size / ratio);
      if (lanes === undefined) return;
      within(c, front, () => {
        c.scale(front.side, 1);
        c.lineCap = 'round';
        c.lineWidth = 8.5;
        for (const w of WAYS)
          for (let lane = 0; lane < LANES_EACH; lane++) {
            const y = laneY(w, lane);
            const [gate, back] = [gateX(w), gateX(w) + laneBack(w) * 138];
            c.beginPath();
            c.moveTo(gate, y);
            c.lineTo(back, y);
            c.strokeStyle = sheen(0.055);
            c.stroke();
            const lit = lanes[w]?.[lane] ?? 0;
            if (lit < 0.03) continue;
            const shine = c.createLinearGradient(gate, 0, back, 0);
            shine.addColorStop(0, css(colours.inside.ways[w], 0.85 * lit));
            shine.addColorStop(0.55, css(colours.inside.ways[w], 0));
            c.strokeStyle = shine;
            c.stroke();
          }
      });
    },

    drawEdges(c, front, colours, cores) {
      within(c, front, () => {
        c.lineCap = 'round';
        c.lineJoin = 'round';
        const thick = Math.max(THICK, (3 * STONE_BOX) / front.stone.size);
        for (const [i, arc] of arcsFor(cores.length).entries()) {
          const whole = stretches[i];
          c.lineWidth = thick;
          c.strokeStyle = css(colours.thread);
          if (whole !== undefined) c.stroke(whole);
          const busy = Math.max(0, Math.min(1, cores[i] ?? 0));
          if (busy < 0.005) continue;
          const ember = mix(mix(colours.thread, colours.ember, 0.55), colours.ember, busy * 1.4);
          const lit = along(arc, busy);
          if (busy > 0.5) {
            c.lineWidth = thick * 2.3;
            c.strokeStyle = css(ember, 0.56 * (busy - 0.5));
            c.stroke(lit);
          }
          c.lineWidth = thick;
          c.strokeStyle = css(ember);
          c.stroke(lit);
        }
        for (const s of sparks) {
          const left = 1 - s.t / s.life;
          c.beginPath();
          c.moveTo(s.x, s.y);
          c.lineTo(s.x - s.vx * 0.045, s.y - s.vy * 0.045);
          c.lineWidth = 0.6 + 1.6 * left;
          c.strokeStyle = css(colours.ember, left);
          c.stroke();
        }
      });
    },
  };
}
