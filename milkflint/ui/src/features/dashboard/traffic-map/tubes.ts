// The line on the traffic map: two glass tubes that open out of the
// internet's ball like horns, one for each way, as full as that way of the
// line is. A full one's glass turns the warning colour.
import { BALL, type Front, TUBE_HALF, TUBE_MIDDLE, TUBE_START, WAYS } from './front';
import { type Colours, css, type Pen, sheen } from './ink';

/** Under the stone's edge, so no end of it shows. */
const TUCK = 8;
/** Where a way starts to look full. */
const HOT_FROM = 0.93;

interface Horn {
  shape: Path2D;
  walls: Path2D;
}

/** The surface's two waves, one over the other: how high, how long, how fast, how strong, and how far over the other. */
const WAVES = [
  { lap: 2.6, long: 74, pace: 2.2, alpha: { light: 0.16, dark: 0.16 }, over: 2 },
  { lap: 1.8, long: 52, pace: 3.4, alpha: { light: 0.3, dark: 0.4 }, over: 0 },
] as const;
/** From one point along a surface to the next. */
const STEP = 4;

/** Drawn in the ball's units, for a tube that long. */
function horn(way: 0 | 1, end: number): Horn {
  const out = way === 0 ? -1 : 1;
  const y = TUBE_MIDDLE[way];
  const [far, near] = [y + out * TUBE_HALF, y - out * TUBE_HALF];
  // where its outer edge meets the ball
  const a = 0.93;
  const r = BALL - 1;
  const [ox, oy] = [Math.cos(a) * r, out * Math.sin(a) * r];
  const outer = [ox + Math.sin(a) * 30, oy - out * Math.cos(a) * 30, TUBE_START - 34, far, TUBE_START, far] as const;
  const inner = [TUBE_START - 22, near, BALL + 5, out * 9, r, out * 1.5] as const;
  const shape = new Path2D();
  shape.moveTo(ox, oy);
  shape.bezierCurveTo(...outer);
  shape.lineTo(end + TUCK, far);
  shape.lineTo(end + TUCK, near);
  shape.lineTo(TUBE_START, near);
  shape.bezierCurveTo(...inner);
  shape.arc(0, 0, r, out * 0.02, out * a, out < 0);
  shape.closePath();
  const walls = new Path2D();
  walls.moveTo(ox, oy);
  walls.bezierCurveTo(...outer);
  walls.lineTo(end + TUCK, far);
  walls.moveTo(end + TUCK, near);
  walls.lineTo(TUBE_START, near);
  walls.bezierCurveTo(...inner);
  return { shape, walls };
}

export interface Tubes {
  /** `level` 0 to 1 each way; `time` moves the surface. */
  draw: (c: Pen, front: Front, colours: Colours, level: readonly [number, number], time: number) => void;
}

export function lineTubes(): Tubes {
  let made: { end: number; horns: readonly [Horn, Horn]; waves: { sin: number[]; cos: number[] }[] } | undefined;
  return {
    draw(c, front, colours, level, time) {
      const end = front.tubeEnd;
      if (made?.end !== end) {
        // each wave at rest: adding how far it has run is then two products a point
        const at = Array.from({ length: Math.floor((end + TUCK) / STEP) + 1 }, (_, i) => i * STEP * 2 * Math.PI);
        const waves = WAVES.map(({ long }) => ({
          sin: at.map((a) => Math.sin(a / long)),
          cos: at.map((a) => Math.cos(a / long)),
        }));
        made = { end, horns: [horn(0, end), horn(1, end)], waves };
      }
      const k = front.ball.r / BALL;
      c.save();
      c.translate(front.ball.x, front.ball.y);
      c.scale(k * front.side, k);
      for (const w of WAYS) {
        const { shape, walls } = made.horns[w];
        const ink = colours.ways[w];
        const y = TUBE_MIDDLE[w];
        c.fillStyle = css(ink, 0.06);
        c.fill(shape);
        c.save();
        c.clip(shape);
        // a trickle still shows; nothing, with no line to carry it
        const full = level[w] < 0.001 ? 0 : Math.max(0.05, level[w]);
        const top = y + TUBE_HALF - full * 2 * TUBE_HALF;
        // a full tube has no room to lap; nearly full, it fills its horn too
        const room = full === 0 ? 0 : Math.min(1, (1 - full) * 6);
        const spill = w === 0 ? Math.max(0, (level[0] - 0.8) * 5) * 44 : 0;
        const run = w === 0 ? -1 : 1;
        for (const [n, { lap, pace, alpha, over }] of WAVES.entries()) {
          const { sin = [], cos = [] } = made.waves[n] ?? {};
          const ran = run * time * pace;
          const [rise, fall] = [lap * room * Math.cos(ran), lap * room * Math.sin(ran)];
          const surface = top - over * room;
          c.beginPath();
          c.moveTo(0, y + 60);
          for (let i = 0; i < sin.length; i++) {
            const x = i * STEP;
            const lift = spill === 0 ? 0 : spill * Math.max(0, 1 - (x - 40) / 86) ** 2;
            c.lineTo(x, surface - lift + (sin[i] ?? 0) * rise + (cos[i] ?? 0) * fall);
          }
          c.lineTo(end + TUCK, y + 60);
          c.fillStyle = css(ink, colours.dark ? alpha.dark : alpha.light);
          c.fill();
        }
        c.restore();
        const hot = Math.max(0, (level[w] - HOT_FROM) / (1 - HOT_FROM));
        const tone = hot > 0.4 ? colours.warning : colours.glass;
        const strong = hot > 0.4 ? 0.75 + 0.25 * Math.sin(time * 3.2) : 0.9;
        const glass = c.createLinearGradient(40, 0, TUBE_START + 10, 0);
        glass.addColorStop(0, css(tone, 0));
        glass.addColorStop(0.45, css(tone, 0.6 * strong));
        glass.addColorStop(1, css(tone, strong));
        c.lineWidth = (1.5 + 1.2 * hot) / Math.max(0.6, k);
        c.strokeStyle = glass;
        c.stroke(walls);
        // the light on it
        c.fillStyle = sheen(colours.dark ? 0.1 : 0.55);
        c.fillRect(TUBE_START, y - TUBE_HALF + 4, end - TUBE_START - 6, 3);
      }
      c.restore();
    },
  };
}
