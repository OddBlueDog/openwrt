// The traffic map's front half as plain geometry: the ball that is the
// internet, the line's two tubes, and the lanes inside the router's stone.
// Drawn in the ball's own units (its radius is BALL) and in the stone's (it
// stands in a square of STONE_BOX), so one drawing serves a wide card, where
// the line runs right from the ball, and a phone, where it runs left. Pure,
// so the tests run it.
import type { MapLayout } from './geometry';

export interface Point {
  x: number;
  y: number;
}
/** Down (to the devices) and up. */
export type Way = 0 | 1;
export const WAYS = [0, 1] as const;

/** The ball's radius, in its own units. */
export const BALL = 94;
/** Where the tubes start (they open into the ball like horns before it), half their height, and each one's middle. */
export const TUBE_START = 126;
export const TUBE_HALF = 17;
export const TUBE_MIDDLE = [-30, 30] as const;

/** The square the stone stands in, in its own units. */
export const STONE_BOX = 240;
/** Lanes inside the stone each way: the busiest devices', and the last for everyone else. */
export const LANES_EACH = 5;
const LANE_PITCH = 12.5;
const LANE_FIRST = [-58, 12] as const;
/** Where a lane lets go: on the devices' side going down, on the line's going up. */
const GATE = 72;
/** Between two that wait in a lane, how many may stand in it, and how many fit with those still coming along it. */
const WAIT_PITCH = 9.5;
export const LANE_HOLDS = 6;
export const LANE_FITS = 12;

export interface Front {
  ball: Point & { r: number };
  stone: Point & { size: number };
  side: 1 | -1;
  /** The tubes' far end, under the stone's edge, in the ball's units. */
  tubeEnd: number;
  /** A place in the ball's units, and in the stone's, on the card. */
  fromBall: (x: number, y: number) => Point;
  fromStone: (x: number, y: number) => Point;
}

export function frontOf({ ball, stone, side }: Pick<MapLayout, 'ball' | 'stone' | 'side'>): Front {
  const k = ball.r / BALL;
  const q = stone.size / STONE_BOX;
  return {
    ball,
    stone,
    side,
    tubeEnd: (Math.abs(stone.x - ball.x) - 80 * q) / k,
    fromBall: (x, y) => ({ x: ball.x + side * k * x, y: ball.y + k * y }),
    fromStone: (x, y) => ({ x: stone.x + side * q * x, y: stone.y + q * y }),
  };
}

/** A lane's height in the stone, in its units. */
export const laneY = (way: Way, lane: number): number => LANE_FIRST[way] + LANE_PITCH * lane;
/** Where a lane lets go, and which way it fills from there. */
export const gateX = (way: Way): number => (way === 0 ? GATE : -GATE);
export const laneBack = (way: Way): number => (way === 0 ? -1 : 1);

/** The place of the `k`th that waits in a lane. */
export function waitingAt(f: Front, way: Way, lane: number, k: number): Point {
  return f.fromStone(gateX(way) + laneBack(way) * (13 + WAIT_PITCH * k), laneY(way, lane));
}

/** Along the tube, 0 where it meets the ball to 1 at the stone, `off` to its middle's side. */
export function inTube(f: Front, way: Way, along: number, off = 0): Point {
  const from = TUBE_START - 14;
  return f.fromBall(from + (f.tubeEnd - from) * along, TUBE_MIDDLE[way] + off);
}

/**
 * Each core's stretch of the stone's edge, as degrees round it clockwise from
 * the right: half of them over it, half under, clear of the two sides where
 * the line and the streams meet it. Core 1 is at the top left.
 */
export function coreArcs(count: number): (readonly [number, number])[] {
  const GAP = 12;
  const over = Math.ceil(count / 2);
  const split = (from: number, to: number, parts: number): (readonly [number, number])[] => {
    const each = (to - from - GAP * (parts - 1)) / parts;
    return Array.from({ length: parts }, (_, i) => [from + i * (each + GAP), from + i * (each + GAP) + each] as const);
  };
  return [...split(208, 332, over), ...split(28, 152, count - over)];
}
/** Where a core's figure goes: outside the middle of its stretch, from the stone's middle in its units. */
export function coreWords(count: number): Point[] {
  return coreArcs(count).map(([from, to]) => {
    const a = (((from + to) / 2) * Math.PI) / 180;
    return { x: Math.cos(a) * 205, y: Math.sin(a) * 126 };
  });
}

/** How long the tube is, px. */
export const tubeLong = (f: Front): number => ((f.tubeEnd - TUBE_START + 14) * f.ball.r) / BALL;

/**
 * Without Smart Queue everything stands in one line, before the slow part:
 * on the way down in the tube, on the way up in the stone and on into it.
 */
export function singleFile(f: Front, way: Way, k: number): Point {
  const zig = k % 2 === 0 ? 4 : -4;
  if (way === 0) return f.fromBall(Math.max(TUBE_START, f.tubeEnd - 10 - 9 * k), TUBE_MIDDLE[0] - zig);
  // the up line's way out is the tube's start: the queue reaches back from there, through the tube, into the stone
  const x = TUBE_START + 8 + 9 * k;
  return f.fromBall(x, TUBE_MIDDLE[1] - zig);
}
/** How far along its way in (over the ball and through the tube) one going down gets before it stands `k`th in that line, px short of the end. */
export const singleFileTail = (f: Front, k: number): number => ((10 + 9 * k) * f.ball.r) / BALL;
/** How many stand in that one line before it's as long as it can be drawn. */
export function singleFileHolds(f: Front, way: Way): number {
  const tube = Math.max(0, f.tubeEnd - TUBE_START - 14) / 9;
  // on the way up it goes on across the stone
  const across = way === 1 ? (2 * 80 * (f.stone.size / STONE_BOX)) / (f.ball.r / BALL) / 9 : 0;
  return Math.max(4, Math.floor(tube + across));
}
