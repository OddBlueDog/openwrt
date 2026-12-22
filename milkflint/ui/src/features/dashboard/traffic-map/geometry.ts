// Where everything on the traffic map goes, for the room it has. Wide: the
// internet's ball, the line, the router's stone, the bands and cables, and
// the devices, left to right. Narrow (a phone, a two-column widget): the
// ball and the line across the top, running left to the stone, and the
// devices down a stem from it, with no places for the bands (each device
// says its own). Pure, so the tests run it.

/** A box by its left edge and its middle's height. */
export interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** A band's (or the cables') place: a round one the streams run into, and the words under it. */
export interface Node extends Box {
  node: { x: number; y: number; r: number };
}

export interface MapLayout {
  kind: 'wide' | 'narrow';
  width: number;
  height: number;
  /** The internet's ball. */
  ball: { x: number; y: number; r: number };
  /** The stone's middle, and its size (the square it stands in). */
  stone: { x: number; y: number; size: number };
  /** Which way the line runs from the ball: 1 right, -1 left. */
  side: 1 | -1;
  /** What leads to the internet's page: over the ball and its words. */
  internet: Box;
  /** The words over and under the two tubes: `down` and `up` are their tops. */
  line: { x: number; w: number; down: number; up: number };
  /** There's room for each core's figure round the stone. */
  coreWords: boolean;
  /** The words about the router and the line. */
  words: { x: number; y: number; w: number };
  /** Each branch's place, in order; none when narrow. */
  branches: Node[];
  list: {
    x: number;
    w: number;
    top: number;
    /** What shows of it. */
    height: number;
    /** All of it: more than `height` when it scrolls. */
    content: number;
    /** From one row's middle to the next one's. */
    pitch: number;
    /** A row's height. */
    row: number;
    /** The first row's middle. */
    first: number;
    /** Every device listed, one line each: where a line has the room for a name and both rates. */
    dense: boolean;
  };
}

/** The room round the map, as the card's own padding (px-5). */
const EDGE = 20;
/** From this width there's room for the bands in a column of their own. */
export const WIDE = 800;

const ROW = 46;
/** The least a row and the space under it take. */
const ROW_PITCH = 54;
const DENSE_ROW = 30;
const DENSE_PITCH = 34;
/** The least a one-line row needs; narrower, every device keeps its two lines and the list scrolls further. */
const DENSE_W = 290;

// narrow: the ball, the line and the stone across the top, their words, then the list
const STEM_STONE = 96;
const STEM_BALL = 34;
const STEM_AXIS = 50;
const STEM_TOP = 176;
/** Narrower than this the figures take more lines, so the list starts lower, and closer to its stem. */
const STEM_SLIM = 330;
const STEM_SLIM_TOP = 200;
const STEM_X = 74;
const STEM_SLIM_X = 60;
/** Two rows of Home tall, every pixel counts: a touch closer than elsewhere. */
const STEM_PITCH = 50;
/** Rows on a phone, where the card is as tall as it needs. */
const PHONE_SLOTS = 7;

/** Under the stone: what's said of the line, and three figures. */
const WORDS = 118;
/** A band's round place, and its words' width under it. */
const NODE = 24;
const NODE_W = 112;
/** From this width each core's figure has room beside the stone. */
const CORE_WORDS = 1040;

const clamp = (low: number, v: number, high: number): number => Math.max(low, Math.min(high, v));

const stemTop = (width: number): number => (width < STEM_SLIM ? STEM_SLIM_TOP : STEM_TOP);

/** How many devices have a row of their own (the last may be "N more"), before every one is listed. */
export function slotsFor(width: number, height: number | undefined): number {
  if (height === undefined) return PHONE_SLOTS;
  return Math.max(2, Math.floor(width >= WIDE ? height / ROW_PITCH : (height - stemTop(width)) / STEM_PITCH));
}

export function mapLayout({
  width,
  height,
  branches,
  rows,
  dense: every,
}: {
  width: number;
  /** The height it's given; undefined on a phone, where it takes what it needs. */
  height: number | undefined;
  branches: number;
  /** Rows listed, "N more" included. */
  rows: number;
  dense: boolean;
}): MapLayout {
  const wide = width >= WIDE;
  const top = wide ? 0 : stemTop(width);
  const inner = width - 2 * EDGE;
  const device = clamp(224, inner * 0.27, 310);
  const stemX = EDGE + (width < STEM_SLIM ? STEM_SLIM_X : STEM_X);
  const dense = every && (wide ? device : width - stemX - EDGE) >= DENSE_W;
  const least = dense ? DENSE_PITCH : wide || height === undefined ? ROW_PITCH : STEM_PITCH;
  const tall = height ?? top + Math.max(1, rows) * least;
  const room = tall - top;
  // few rows spread out a little; more than fit scroll (only when every device is listed)
  const pitch = rows === 0 || every ? least : Math.floor(clamp(Math.min(least, room / rows), room / rows, 64));
  const content = Math.max(room, rows * pitch);
  const list = {
    top,
    height: room,
    content,
    pitch,
    row: dense ? DENSE_ROW : Math.min(ROW, pitch - 6),
    // in the middle beside the stone; from the top under it
    first: Math.round((wide || every ? (content - rows * pitch) / 2 : 0) + pitch / 2),
    dense,
  };
  if (!wide) {
    const x = stemX;
    const ball = { x: width - EDGE - STEM_BALL * 1.2, y: STEM_AXIS, r: STEM_BALL };
    const stone = { x: EDGE + 38, y: STEM_AXIS, size: STEM_STONE };
    const between = { from: stone.x + STEM_STONE * 0.47, to: ball.x - STEM_BALL * 0.9 };
    const internetW = 112;
    return {
      kind: 'narrow',
      width,
      height: tall,
      ball,
      stone,
      side: -1,
      internet: { x: ball.x - internetW / 2, y: STEM_AXIS + 22, w: internetW, h: 2 * STEM_BALL + 44 },
      line: { x: between.from, w: between.to - between.from, down: STEM_AXIS - 37, up: STEM_AXIS + 21 },
      coreWords: false,
      words: { x, y: 126, w: width - x - EDGE },
      branches: [],
      list: { ...list, first: pitch / 2, x, w: width - x - EDGE },
    };
  }
  const listX = width - EDGE - device;
  // the words under the stone keep their room; what's over it is the picture's
  const stone = clamp(150, Math.min(inner * 0.2, (tall - WORDS) / 0.93), 240);
  const axis = Math.max(stone / 2 + 6, (tall - WORDS) / 2 + 4);
  const r = clamp(54, Math.min(inner * 0.074, axis / 1.3, tall * 0.23), 94);
  const ballX = 14 + r * 1.25;
  const tubeX = ballX + r * 1.34;
  // the stone's own width in its square; what's left over is the line's and the streams'
  const across = stone * 0.82;
  const spare = listX - tubeX - across - 2 * NODE;
  const stoneX = tubeX + spare * 0.39 + across / 2;
  const nodeX = stoneX + across / 2 + spare * 0.32 + NODE;
  const cell = tall / Math.max(1, branches);
  const edge = nodeX - NODE_W / 2;
  const wordsW = clamp(170, 2 * (edge - stoneX) - 8, 250);
  const lineX = tubeX - r * 0.2;
  return {
    kind: 'wide',
    width,
    height: tall,
    ball: { x: ballX, y: axis, r },
    stone: { x: stoneX, y: axis, size: stone },
    side: 1,
    internet: { x: Math.max(6, ballX - r * 1.12), y: axis + 29, w: r * 2.24, h: 2 * r + 58 },
    line: { x: lineX, w: stoneX - across * 0.36 - lineX - 4, down: axis - (r * 47) / 94 - 42, up: axis + (r * 47) / 94 + 6 },
    coreWords: width >= CORE_WORDS && stone >= 190,
    words: { x: stoneX - wordsW / 2, y: axis + stone / 2 + 6, w: wordsW },
    branches: Array.from({ length: branches }, (_, i) => {
      const y = cell * (i + 0.5);
      const h = Math.min(106, cell - 4);
      return { x: edge, y, w: NODE_W, h, node: { x: nodeX, y: y - h / 2 + NODE + 2, r: NODE } };
    }),
    list: { ...list, x: listX, w: device },
  };
}
