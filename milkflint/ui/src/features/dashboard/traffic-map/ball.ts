// The ball on the traffic map that is the internet: its light, what lands on
// it, and the rings and motes round it. The graphics chip draws it where
// there is one (ball-shader.ts); without, or on a screen that computes its
// graphics on the processor, the canvas draws a plainer one. Traffic leaves
// from places spread over it, and nowhere in particular: the map doesn't
// know where in the world a server is.
import { canvasOklch } from '@/theme/color';
import { BALL_SHADER } from './ball-shader';
import { BALL, type Front, type Point, TUBE_MIDDLE, TUBE_START, type Way } from './front';
import { fineness } from './fineness';
import { blank, type Colours, css, type Pen, pen, type Rgb } from './ink';

export interface BallNow {
  /** Smart Queue looks after the line, or nobody says: milk. Off: glass and light. */
  milk: boolean;
  /** 0 to 1: how much later than usual the internet answers. */
  late: number;
  /** No internet. */
  lost: boolean;
  /** How full each way is, 0 to 1. */
  level: readonly [number, number];
}

/** The parts of the theme it takes. */
export type BallLook = Pick<Colours, 'dark' | 'mono' | 'ways'>;

export interface Ball {
  step: (seconds: number, now: BallNow) => void;
  /** The light round it, the far half of the rings, and the ball; `ratio` is the canvas's pixels to one of the page's. */
  draw: (c: Pen, front: Front, look: BallLook, ratio: number) => void;
  /** What passes before it. */
  drawFront: (c: Pen, front: Front, look: BallLook) => void;
  /** A place on it that can be seen now, and won't be behind the tubes. */
  city: (front: Front) => number;
  /** Over the ball, from a place on it (0) to a tube's mouth (1). */
  over: (front: Front, way: Way, city: number, along: number) => Point;
  /** Something landed there, or left. */
  touch: (way: Way, city: number) => void;
  /** Leans a little towards the pointer: its place over the map, -1 to 1 each way. */
  lookAt: (x: number, y: number) => void;
  /** All milk, or none, at once (reduced motion). */
  settle: (now: BallNow) => void;
  /** 0 to 1: how much of it is milk now. */
  milk: () => number;
  stop: () => void;
}

const TURN = 2 * Math.PI;
const RIPPLE_S = 1.5;
/** As many ripples as the shader takes. */
const RIPPLES = 10;
/** How far round the ball its light reaches, in its radius. */
const REACH = 1.36;
const LEAN = 0.42;

/** The same every time: the circuit and the motes don't change from one visit to the next. */
function dice(seed: number): () => number {
  let n = seed;
  return () => {
    n = (n * 16807) % 2147483647;
    return n / 2147483647;
  };
}

/** A place on the ball: its longitude, and its height and distance from the axis there. */
type Spot = readonly [lon: number, y: number, r: number];
const CITIES: readonly Spot[] = Array.from({ length: 34 }, (_, i) => {
  const y = 0.86 * (1 - (2 * i + 1) / 34);
  return [i * 2.399963, y, Math.sqrt(1 - y * y)];
});

interface Trace {
  /** Longitude and latitude, radians. */
  points: (readonly [number, number])[];
  /** Where light running along it starts, and its pace, 0 to 1. */
  at: number;
  pace: number;
}

/** The circuit on the shell: lines that run round it, step aside and end in a node, never over one another. */
function circuit(random: () => number): Trace[] {
  const STEP = Math.PI / 24;
  const taken = new Set<string>();
  const traces: Trace[] = [];
  for (let n = 0; n < 420 && traces.length < 92; n++) {
    let [a, b] = [Math.floor(random() * 48), Math.floor(random() * 19) - 9];
    const way = random() < 0.5 ? 1 : -1;
    const long = 5 + Math.floor(random() * 12);
    const points: Trace['points'] = [];
    let [run, lean] = [2 + Math.floor(random() * 3), 0];
    const place = (): string => `${(a + 96) % 48},${b}`;
    while (points.length < long && Math.abs(b) <= 9 && !taken.has(place())) {
      taken.add(place());
      points.push([a * STEP, b * STEP]);
      if (run === 0) {
        lean = lean === 0 ? (random() < 0.5 ? 1 : -1) : 0;
        run = lean === 0 ? 2 + Math.floor(random() * 4) : 1 + Math.floor(random() * 2);
      }
      if (lean === 0 || random() < 0.7) a += way;
      b += lean;
      run--;
    }
    if (points.length >= 3) traces.push({ points, at: random(), pace: random() });
  }
  return traces;
}

interface Uniforms {
  time: number;
  clock: number;
  boil: number;
  beat: number;
  upset: number;
  flow: number;
  tilt: number;
  spin: number;
  stir: number;
  core: number;
  inner: number;
  milk: number;
  night: number;
  side: number;
  lost: number;
  mono: number;
}
interface Chip {
  canvas: HTMLCanvasElement | OffscreenCanvas;
  paint: (
    size: number,
    u: Uniforms,
    level: readonly [number, number],
    hits: Float32Array,
    ways: Float32Array,
    inks: readonly [Rgb, Rgb],
  ) => void;
  /** Lost: the browser took it away. Back: it may be set up again. */
  state: () => 'here' | 'lost' | 'back';
  stop: () => void;
}

/** Graphics worked out on the processor, by the names such drivers go by: `failIfMajorPerformanceCaveat` lets some by. */
const SOFTWARE = /swiftshader|llvmpipe|softpipe|software|basic render/i;
function inSoftware(g: WebGLRenderingContext): boolean {
  const named = g.getExtension('WEBGL_debug_renderer_info');
  return SOFTWARE.test(String(g.getParameter(named === null ? g.RENDERER : named.UNMASKED_RENDERER_WEBGL)));
}

/** The shader set up, with the circuit as two pictures of the unrolled shell; undefined where it can't run, or not quickly. */
function chip(traces: readonly Trace[]): Chip | undefined {
  const canvas = blank(1, 1);
  const wanted: WebGLContextAttributes = {
    alpha: true,
    premultipliedAlpha: true,
    antialias: false,
    failIfMajorPerformanceCaveat: true,
    // a slow chip draws it every other frame, and the map shows the last one meanwhile
    preserveDrawingBuffer: true,
  };
  const g = 'toDataURL' in canvas ? canvas.getContext('webgl', wanted) : canvas.getContext('webgl', wanted);
  if (g === null) return undefined;
  // given back at once rather than when it's collected: a browser has only so many
  const giveBack = (): void => {
    g.getExtension('WEBGL_lose_context')?.loseContext();
  };
  if (inSoftware(g)) {
    giveBack();
    return undefined;
  }
  const program = g.createProgram();
  for (const [kind, text] of [
    [g.VERTEX_SHADER, 'attribute vec2 at; void main() { gl_Position = vec4(at, 0., 1.); }'],
    [g.FRAGMENT_SHADER, BALL_SHADER],
  ] as const) {
    const shader = g.createShader(kind);
    if (shader === null) {
      giveBack();
      return undefined;
    }
    g.shaderSource(shader, text);
    g.compileShader(shader);
    g.attachShader(program, shader);
  }
  g.linkProgram(program);
  if (g.getProgramParameter(program, g.LINK_STATUS) !== true) {
    giveBack();
    return undefined;
  }
  g.useProgram(program);
  // one triangle over all of it
  g.bindBuffer(g.ARRAY_BUFFER, g.createBuffer());
  g.bufferData(g.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), g.STATIC_DRAW);
  const corner = g.getAttribLocation(program, 'at');
  g.enableVertexAttribArray(corner);
  g.vertexAttribPointer(corner, 2, g.FLOAT, false, 0, 0);

  const [W, H] = [2048, 1024];
  // each line on the sheet, and once more a turn to either side for the seam
  const flat = traces.map((t) => t.points.map(([lon, lat]) => [(lon / (2 * Math.PI)) * W, (0.5 - lat / Math.PI) * H] as const));
  const sheet = (
    paint: (x: Pen, points: (readonly [number, number])[], t: Trace) => void,
  ): HTMLCanvasElement | OffscreenCanvas => {
    const el = blank(W, H);
    const x = pen(el);
    if (x === null) return el;
    x.fillStyle = css([0, 0, 0]);
    x.fillRect(0, 0, W, H);
    x.lineCap = 'round';
    x.lineJoin = 'round';
    for (const [i, t] of traces.entries())
      for (const by of [-W, 0, W])
        paint(
          x,
          (flat[i] ?? []).map(([a, b]) => [a + by, b]),
          t,
        );
    return el;
  };
  const wire = (x: Pen, points: readonly (readonly [number, number])[]): void => {
    x.beginPath();
    for (const [a, b] of points) x.lineTo(a, b);
    x.stroke();
  };
  // red: the line; green: its glow; blue: the nodes at its ends
  const lines = sheet((x, points) => {
    x.globalCompositeOperation = 'lighter';
    for (const [wide, glow] of [
      [30, 10],
      [22, 16],
      [15, 26],
      [9, 50],
      [5, 90],
    ] as const) {
      x.lineWidth = wide;
      x.strokeStyle = css([0, glow, 0]);
      wire(x, points);
    }
    x.lineWidth = 3.4;
    x.strokeStyle = css([255, 0, 0]);
    wire(x, points);
    for (const end of [points[0], points[points.length - 1]])
      for (const [r, tone] of [
        [13, [0, 50, 30]],
        [6.5, [60, 90, 255]],
      ] as const) {
        if (end === undefined) continue;
        x.beginPath();
        x.arc(...end, r, 0, 7);
        x.fillStyle = css(tone);
        x.fill();
      }
  });
  // the order light runs along it: red, how far along; green, where it starts; blue, its pace
  const order = sheet((x, points, t) => {
    x.lineWidth = 34;
    x.lineCap = 'butt';
    for (let k = 1; k < points.length; k++) {
      const [from, to] = [points[k - 1], points[k]];
      if (from === undefined || to === undefined) continue;
      const between = (f: number): readonly [number, number] => [
        from[0] + (to[0] - from[0]) * f,
        from[1] + (to[1] - from[1]) * f,
      ];
      for (let j = 0; j < 8; j++) {
        const along = ((k - 1 + (j + 0.5) / 8) / 32) * 255;
        x.strokeStyle = css([along, t.at * 255, t.pace * 255]);
        wire(x, [between(j / 8), between((j + 1.3) / 8)]);
      }
    }
  });
  for (const [i, from] of [lines, order].entries()) {
    g.activeTexture(g.TEXTURE0 + i);
    g.bindTexture(g.TEXTURE_2D, g.createTexture());
    g.pixelStorei(g.UNPACK_FLIP_Y_WEBGL, true);
    g.texImage2D(g.TEXTURE_2D, 0, g.RGB, g.RGB, g.UNSIGNED_BYTE, from);
    g.texParameteri(g.TEXTURE_2D, g.TEXTURE_WRAP_S, g.REPEAT);
    g.texParameteri(g.TEXTURE_2D, g.TEXTURE_WRAP_T, g.CLAMP_TO_EDGE);
    g.texParameteri(g.TEXTURE_2D, g.TEXTURE_MIN_FILTER, g.LINEAR);
    g.texParameteri(g.TEXTURE_2D, g.TEXTURE_MAG_FILTER, i === 0 ? g.LINEAR : g.NEAREST);
  }
  const at = new Map<string, WebGLUniformLocation | null>();
  const place = (name: string): WebGLUniformLocation | null => {
    if (!at.has(name)) at.set(name, g.getUniformLocation(program, name));
    return at.get(name) ?? null;
  };
  g.uniform1i(place('lines'), 0);
  g.uniform1i(place('order'), 1);
  let state: 'here' | 'lost' | 'back' = 'here';
  // (typed as an event of each kind of canvas, which TypeScript can't join)
  const on = (what: string, act: (e: Event) => void): void => {
    (canvas as EventTarget).addEventListener(what, act);
  };
  // the browser takes it away when the graphics chip changes or falls over, and gives it back if asked
  on('webglcontextlost', (e) => {
    e.preventDefault();
    state = 'lost';
  });
  on('webglcontextrestored', () => {
    state = 'back';
  });
  return {
    canvas,
    state: () => state,
    paint(size, u, level, hits, ways, [down, up]) {
      if (canvas.width !== size) {
        canvas.width = size;
        canvas.height = size;
        g.viewport(0, 0, size, size);
      }
      g.clearColor(0, 0, 0, 0);
      g.clear(g.COLOR_BUFFER_BIT);
      g.uniform1f(place('px'), size / 2 / REACH);
      g.uniform2f(place('mid'), size / 2, size / 2);
      for (const [name, v] of Object.entries(u)) g.uniform1f(place(name), v as number);
      g.uniform2f(place('level'), ...level);
      g.uniform3f(place('downInk'), down[0] / 255, down[1] / 255, down[2] / 255);
      g.uniform3f(place('upInk'), up[0] / 255, up[1] / 255, up[2] / 255);
      g.uniform4fv(place('hits'), hits);
      g.uniform1fv(place('ways'), ways);
      g.drawArrays(g.TRIANGLES, 0, 3);
    },
    stop() {
      // a browser keeps only so many of these
      g.getExtension('WEBGL_lose_context')?.loseContext();
    },
  };
}

interface Ring {
  r: number;
  lean: number;
  roll: number;
  pace: number;
  /** The stretches of it that are drawn, radians. */
  parts: readonly (readonly [number, number])[];
  thick: number;
}
const RINGS: readonly Ring[] = [
  {
    r: 1.17,
    lean: 1.2,
    roll: 0.36,
    pace: 0.34,
    parts: [
      [0, 2.9],
      [3, 3.08],
      [3.18, 6],
      [6.08, 6.2],
    ],
    thick: 1.6,
  },
  {
    r: 1.25,
    lean: 1.3,
    roll: -0.5,
    pace: -0.23,
    parts: [
      [0, 1.5],
      [1.56, 1.62],
      [1.68, 4.4],
      [4.5, 6.2],
    ],
    thick: 1,
  },
];

/** Steps to each stretch of a ring, and how far into the next one each reaches, so none shows between them. */
const RING_STEPS = 40;
const RING_OVER = 1.15;
/** A ring is this many strengths, brightest at the bead that runs round it. */
const STRENGTHS = 7;

/** A step of a ring at rest: its angle, and where it starts and ends, as cosines and sines. */
interface RingStep {
  a: number;
  c0: number;
  s0: number;
  c1: number;
  s1: number;
  /** The last of its stretch: what comes next isn't joined to it. */
  last: boolean;
}
const RING_PATHS = RINGS.map((g) => ({
  ...g,
  steps: g.parts.flatMap(([from, to]) =>
    Array.from({ length: RING_STEPS }, (_, k): RingStep => {
      const each = (to - from) / RING_STEPS;
      const a = from + each * k;
      const b = a + each * RING_OVER;
      return { a, c0: Math.cos(a), s0: Math.sin(a), c1: Math.cos(b), s1: Math.sin(b), last: k === RING_STEPS - 1 };
    }),
  ),
}));

/** What of the rings and motes is on one side of the ball, for one frame. */
interface Half {
  /** For each ring, a line for each strength it has there. */
  rings: { lines: (Path2D | undefined)[]; bead: Point | undefined }[];
  motes: { x: number; y: number; r: number; alpha: number }[];
}

/** It's drawn afresh no oftener than this, seconds: it turns too slowly for a 120 Hz screen to show the frames between. */
const FRESH_S = 0.0092;

const near = (v: number, to: number, rate: number, seconds: number): number => to + (v - to) * Math.exp(-rate * seconds);

/** `age`: seconds it has been turning already, so one that's made again goes on where the last one was. */
export function internetBall(age: number): Ball {
  const random = dice(20261);
  const traces = circuit(random);
  let drawn = chip(traces);
  const motes = Array.from({ length: 54 }, () => ({
    r: 1.03 + 0.27 * random(),
    a: random() * 7,
    lean: random() * 3.2,
    roll: random() * 6.3,
    pace: (0.12 + 0.3 * random()) * (random() < 0.5 ? 1 : -1),
    size: 0.4 + 0.8 * random() ** 2,
    wink: random() * 7,
  })).map((m) => ({ ...m, cl: Math.cos(m.lean), sl: Math.sin(m.lean), cr: Math.cos(m.roll), sr: Math.sin(m.roll) }));
  /** What has landed or left lately. Each keeps its place until it's done: the shader tells them apart by it. */
  const touches: { way: Way; city: number; t: number }[] = Array.from({ length: RIPPLES }, () => ({ way: 0, city: 0, t: 1 }));
  const hits = new Float32Array(4 * RIPPLES);
  const by = new Float32Array(RIPPLES);
  let time = age;
  // clocks whose pace changes: added up, never worked out from the time
  let [clock, boil, beat] = [age, age, 0];
  let milk: number | undefined;
  let late = 0;
  let lost = 0;
  let level: readonly [number, number] = [0, 0];
  let [tilt, lean] = [LEAN, 0];
  let look: readonly [number, number] = [0, 0];
  let mono = false;
  // a slow graphics chip gets a coarser ball
  const how = fineness();
  let frame = 0;
  /** Since it was last drawn afresh, seconds, and with which colours. */
  let since = Infinity;
  let painted: BallLook | undefined;
  /** What's round it this frame: behind it, and before it. */
  let halves: readonly [Half, Half] | undefined;

  const turn = (): number => time * 0.16 + lean;
  const flow = (): number => Math.min(1, 0.25 + 0.75 * Math.max(...level));
  /** A place as it faces the eye now: right, up, and towards us. */
  function facing([lon, y, r]: Spot): readonly [number, number, number] {
    const back = Math.cos(lon + turn()) * r;
    return [Math.sin(lon + turn()) * r, y * Math.cos(tilt) - back * Math.sin(tilt), back * Math.cos(tilt) + y * Math.sin(tilt)];
  }
  const spot = (city: number): Spot => CITIES[city % CITIES.length] ?? [0, 0, 1];

  /** The colours of its light: they warm as the internet gets late, and pale into the milk. */
  function light(l: number, chroma: number, hue: number, a: number, pearl: number): string {
    const to = hue > 270 ? 385 : 415;
    const h = hue + (to - hue) * late * (1 - pearl);
    return canvasOklch(l + 9 * pearl, (mono ? late : 1) * chroma * (1 - 0.6 * pearl) * (1 - lost), h, a);
  }

  /** The rings and motes round a ball that size, as they are now: those behind it, and those before it. */
  function around(r: number): readonly [Half, Half] {
    const pearl = milk ?? 1;
    const thin = Math.min(1, r / 70);
    const out: readonly [Half, Half] = [
      { rings: [], motes: [] },
      { rings: [], motes: [] },
    ];
    for (const g of RING_PATHS) {
      const spin = time * g.pace;
      const [cl, sl, cr, sr] = [Math.cos(g.lean), Math.sin(g.lean), Math.cos(g.roll), Math.sin(g.roll)];
      const [cs, ss] = [Math.cos(spin), Math.sin(spin)];
      // all its turns as one: a place on it at rest, c and s, is on the map at c * xc + s * xs, c * yc + s * ys
      const size = g.r * r;
      const [xc, xs] = [(cs * cr - ss * cl * sr) * size, (-ss * cr - cs * cl * sr) * size];
      const [yc, ys] = [-(cs * sr + ss * cl * cr) * size, (ss * sr - cs * cl * cr) * size];
      const lines: readonly [(Path2D | undefined)[], (Path2D | undefined)[]] = [[], []];
      // the line it's on, while the steps that follow go on with it
      let on: Path2D | undefined;
      let [side, strength, x, y]: [0 | 1, number, number, number] = [0, 0, 0, 0];
      for (const { a, c0, s0, c1, s1, last } of g.steps) {
        const which = (s0 * cs + c0 * ss) * sl > 0 ? 1 : 0;
        // brightest at the bead that runs round it (at -3 spin), and trailing off behind
        const behind = ((((-4 * spin - a) * -Math.sign(g.pace)) % TURN) + 2 * TURN) % TURN;
        const bright = Math.min(STRENGTHS - 1, Math.floor(STRENGTHS * Math.exp(-behind * 0.75)));
        if (on === undefined || which !== side || bright !== strength) {
          on?.lineTo(x, y);
          [side, strength] = [which, bright];
          on = lines[side][strength] ??= new Path2D();
          on.moveTo(c0 * xc + s0 * xs, c0 * yc + s0 * ys);
        } else on.lineTo(c0 * xc + s0 * xs, c0 * yc + s0 * ys);
        x = c1 * xc + s1 * xs;
        y = c1 * yc + s1 * ys;
        if (!last) continue;
        on.lineTo(x, y);
        on = undefined;
      }
      const [hc, hs] = [Math.cos(-4 * spin), Math.sin(-4 * spin)];
      const bead = { x: hc * xc + hs * xs, y: hc * yc + hs * ys };
      const before = Math.sin(-3 * spin) * sl > 0;
      out[0].rings.push({ lines: lines[0], bead: before ? undefined : bead });
      out[1].rings.push({ lines: lines[1], bead: before ? bead : undefined });
    }
    for (const [i, m] of motes.entries()) {
      if (pearl > 0.5 && i % 3 !== 0) continue;
      const a = m.a + time * m.pace;
      const [x, up] = [Math.cos(a), Math.sin(a)];
      const [y, z] = [up * m.cl, up * m.sl];
      const px = (x * m.cr - y * m.sr) * m.r;
      const py = -(x * m.sr + y * m.cr) * m.r;
      // not over the tubes and the words beside it
      if (Math.hypot(px, py) > 1 && Math.abs(px) > 0.55) continue;
      const before = z > 0;
      out[before ? 1 : 0].motes.push({
        x: px * r,
        y: py * r,
        r: m.size * thin * (1 + 0.35 * z),
        alpha: (0.3 + 0.6 * Math.abs(Math.sin(time * 0.9 + m.wink))) * (before ? 0.9 : 0.45),
      });
    }
    return out;
  }

  /** One half of them: behind the ball, or before it. */
  function round(c: Pen, { ball }: Front, { dark }: BallLook, { rings, motes: some }: Half, before: boolean): void {
    const pearl = milk ?? 1;
    const thin = Math.min(1, ball.r / 70);
    const ink = dark ? light(82, 0.12, 225, 1, pearl) : light(56 + 8 * pearl, 0.17, 256, 1, pearl);
    c.save();
    c.translate(ball.x, ball.y);
    // one colour for all of it, let through as each part needs
    c.strokeStyle = ink;
    c.fillStyle = ink;
    const spot = (x: number, y: number, r: number, alpha: number): void => {
      c.globalAlpha = alpha;
      c.beginPath();
      c.arc(x, y, r, 0, 7);
      c.fill();
    };
    for (const [n, { lines, bead }] of rings.entries()) {
      for (const [i, path] of lines.entries()) {
        if (path === undefined) continue;
        c.lineWidth = (RINGS[n]?.thick ?? 1) * thin * (0.7 + 0.1 * i);
        c.globalAlpha = (0.2 + 0.11 * i) * (before ? 1 : 0.5);
        c.stroke(path);
      }
      if (bead !== undefined) spot(bead.x, bead.y, 2.3 * thin, 0.95);
    }
    for (const m of some) spot(m.x, m.y, m.r, m.alpha);
    c.restore();
  }

  /** Without the graphics chip: the same two states, plainer. */
  function plain(c: Pen, { ball }: Front, { dark }: BallLook): void {
    const pearl = milk ?? 1;
    const { x, y, r } = ball;
    const halo = c.createRadialGradient(x, y, r * 0.96, x, y, r * 1.28);
    halo.addColorStop(0, light(dark ? 72 : 66, 0.15, 256, dark ? 0.5 : 0.36, pearl));
    halo.addColorStop(1, light(66, 0.15, 276, 0, pearl));
    c.fillStyle = halo;
    c.beginPath();
    c.arc(x, y, r * 1.28, 0, 7);
    c.fill();
    c.beginPath();
    c.arc(x, y, r, 0, 7);
    if (pearl < 1) {
      const glass = c.createRadialGradient(x, y, 0, x, y, r);
      glass.addColorStop(0, light(94, 0.05, 215, 1, 0));
      glass.addColorStop(0.12, light(74, 0.15, 235, 1, 0));
      glass.addColorStop(0.42, light(34, 0.14, 272, 1, 0));
      glass.addColorStop(0.86, light(20, 0.08, 272, 1, 0));
      glass.addColorStop(1, light(62, 0.16, 250, 1, 0));
      c.fillStyle = glass;
      c.fill();
    }
    if (pearl > 0) {
      const white = c.createRadialGradient(x - r * 0.38, y - r * 0.44, r * 0.05, x, y, r * 1.05);
      white.addColorStop(0, light(100, 0, 265, 1, 0));
      white.addColorStop(0.45, light(97, 0.006, 265, 1, 0));
      white.addColorStop(0.8, light(90.5, 0.025, 265, 1, 0));
      white.addColorStop(1, light(77.5, 0.055, 265, 1, 0));
      c.globalAlpha = pearl;
      c.fillStyle = white;
      c.fill();
      c.globalAlpha = 1;
    }
  }

  return {
    step(seconds, now) {
      time += seconds;
      since += seconds;
      milk =
        milk === undefined ? Number(now.milk) : now.milk ? Math.min(1, milk + seconds / 1.6) : Math.max(0, milk - seconds / 1.1);
      late = near(late, now.late, 1.6, seconds);
      lost = near(lost, Number(now.lost), 2.4, seconds);
      level = now.level;
      clock += seconds * (0.6 + flow());
      boil += seconds * (0.55 + 0.8 * late + 0.35 * flow());
      beat = (beat + seconds * (1.7 + 3 * late)) % TURN;
      tilt = near(tilt, LEAN + 0.24 * look[1], 3, seconds);
      lean = near(lean, 0.4 * look[0], 3, seconds);
      for (const t of touches) t.t = Math.min(1, t.t + seconds / RIPPLE_S);
      how.step(seconds);
      if (how.now().every === 0 && drawn !== undefined) {
        // too much for it even at its coarsest: the plain one, then
        drawn.stop();
        drawn = undefined;
      }
    },
    settle(now) {
      milk = Number(now.milk);
      late = now.late;
      lost = Number(now.lost);
      level = now.level;
      since = Infinity;
    },
    milk: () => milk ?? 1,
    draw(c, front, theme, ratio) {
      mono = theme.mono;
      halves = around(front.ball.r);
      round(c, front, theme, halves[0], false);
      if (drawn?.state() === 'back') {
        drawn.stop();
        drawn = chip(traces);
        [since, frame] = [Infinity, 0];
      }
      if (drawn === undefined || drawn.state() === 'lost') {
        plain(c, front, theme);
        return;
      }
      const { x, y, r } = front.ball;
      const half = REACH * r;
      const { fine, every } = how.now();
      if ((since >= FRESH_S || painted !== theme) && frame++ % every === 0) {
        [since, painted] = [0, theme];
        for (const [i, t] of touches.entries()) {
          hits.set([...facing(spot(t.city)), t.t], 4 * i);
          by[i] = t.way;
        }
        const angle = turn();
        const u: Uniforms = {
          time,
          clock,
          boil,
          beat,
          upset: late,
          flow: flow(),
          tilt,
          spin: angle % TURN,
          stir: (angle * 0.55) % TURN,
          core: (angle * 0.4) % TURN,
          inner: (angle * 1.8) % TURN,
          milk: milk ?? 1,
          night: Number(theme.dark),
          side: front.side,
          lost,
          mono: Number(theme.mono),
        };
        drawn.paint(Math.round(2 * half * ratio * fine), u, level, hits, by, theme.ways);
      }
      c.drawImage(drawn.canvas, x - half, y - half, 2 * half, 2 * half);
    },
    drawFront(c, front, theme) {
      if (halves !== undefined) round(c, front, theme, halves[1], true);
    },
    city(front) {
      const seen = CITIES.flatMap((s, i) => {
        const [x, , z] = facing(s);
        return z > 0.22 && x * front.side < 0.62 ? [i] : [];
      });
      return seen[Math.floor(Math.random() * seen.length)] ?? 0;
    },
    over({ ball, side, fromBall }, way, city, along) {
      const [gx, gy] = facing(spot(city));
      const k = ball.r / BALL;
      const mouth = fromBall(TUBE_START - 14, TUBE_MIDDLE[way]);
      // it lifts off the ball, and comes down along the tube
      const from = { x: ball.x + gx * ball.r, y: ball.y - gy * ball.r };
      const lift = { x: from.x + (gx * 34 + 10 * side) * k, y: from.y - (gy * 34 + 16) * k };
      const last = { x: mouth.x - 52 * k * side, y: mouth.y };
      const v = 1 - along;
      const mix = (a: number, b: number, e: number, d: number): number =>
        v * v * v * a + 3 * v * v * along * b + 3 * v * along * along * e + along * along * along * d;
      return { x: mix(from.x, lift.x, last.x, mouth.x), y: mix(from.y, lift.y, last.y, mouth.y) };
    },
    touch(way, city) {
      // with as many running as the shader takes, one more makes none: cutting another short would show
      const free = touches.find((t) => t.t >= 1);
      if (free !== undefined) Object.assign(free, { way, city, t: 0 });
    },
    lookAt(x, y) {
      look = [x, y];
    },
    stop() {
      drawn?.stop();
    },
  };
}
