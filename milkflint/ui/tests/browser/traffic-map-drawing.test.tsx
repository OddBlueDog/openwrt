// What the traffic map keeps from one frame to the next, so a frame costs
// little: the ball isn't drawn afresh oftener than anyone could see, and the
// stone is a picture. Kept things go wrong by being kept too long, so here's
// what must make each of them be drawn again.
import 'virtual:milkflint-themes.css';
import '@/styles.css';
import { afterEach, expect, test, vi } from 'vitest';
import { type BallNow, internetBall } from '@/features/dashboard/traffic-map/ball';
import { frontOf } from '@/features/dashboard/traffic-map/front';
import { type Colours, readColours } from '@/features/dashboard/traffic-map/ink';
import { routerStone, stoneEdge } from '@/features/dashboard/traffic-map/stone';

afterEach(() => {
  vi.restoreAllMocks();
});

const at = (stone: number) => frontOf({ ball: { x: 60, y: 60, r: 30 }, stone: { x: 200.3, y: 100.7, size: stone }, side: 1 });
function canvas(): CanvasRenderingContext2D {
  const c = Object.assign(document.createElement('canvas'), { width: 400, height: 200 }).getContext('2d');
  if (c === null) throw new Error('no canvas');
  return c;
}

/** A method of the browser's own, to call from what stands in for it. */
const own = (of: object, name: string): unknown => Object.getOwnPropertyDescriptor(of, name)?.value;

/** This browser's graphics are worked out on the processor, where the map draws a plainer ball: say they aren't. */
function asOnAChip(): { painted: () => number } {
  type GetContext = (this: HTMLCanvasElement, kind: string, wanted?: object) => null;
  const context = own(HTMLCanvasElement.prototype, 'getContext') as GetContext;
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockImplementation(function (this: HTMLCanvasElement, kind, wanted) {
    return context.call(this, kind, { ...(wanted as object | undefined), failIfMajorPerformanceCaveat: false });
  });
  const parameter = own(WebGLRenderingContext.prototype, 'getParameter') as (
    this: WebGLRenderingContext,
    name: number,
  ) => unknown;
  vi.spyOn(WebGLRenderingContext.prototype, 'getParameter').mockImplementation(function (this: WebGLRenderingContext, name) {
    const got = parameter.call(this, name);
    return typeof got === 'string' ? 'A graphics chip' : got;
  });
  const draws = vi.spyOn(WebGLRenderingContext.prototype, 'drawArrays');
  return { painted: () => draws.mock.calls.splice(0).length };
}

test('the ball is drawn afresh each frame at 60 a second, every other one at 120, and at once for new colours', () => {
  const chip = asOnAChip();
  const c = canvas();
  const colours = readColours(document.documentElement);
  const now: BallNow = { milk: true, late: 0, lost: false, level: [0.5, 0.1] };
  const ball = internetBall(0);
  const run = (frames: number, seconds: number, look: Colours = colours): number => {
    for (let i = 0; i < frames; i++) {
      if (seconds > 0) ball.step(seconds, now);
      ball.draw(c, at(120), look, 1);
      ball.drawFront(c, at(120), look);
    }
    return chip.painted();
  };
  expect(run(1, 0)).toBe(1);
  expect(run(24, 1 / 60)).toBe(24);
  expect(run(24, 1 / 120)).toBe(12);
  // drawn again with nothing moved (a list scrolled, with reduced motion): the picture there is
  run(1, 1 / 60);
  expect(run(3, 0)).toBe(0);
  expect(run(1, 0, { ...colours })).toBe(1);
  // a new reading with reduced motion, which takes no steps
  ball.settle({ ...now, late: 1 });
  expect(run(1, 0)).toBe(1);
  ball.stop();
});

test('the stone is kept as a picture, and drawn again for another size, place, sharpness or theme', () => {
  const c = canvas();
  const colours = readColours(document.documentElement);
  const stone = routerStone(stoneEdge());
  const fill = vi.spyOn(CanvasRenderingContext2D.prototype, 'clip');
  const draw = (size: number, look: Colours, ratio = 1): { drawn: number; middle: number[]; side: number } => {
    c.setTransform(ratio, 0, 0, ratio, 0, 0);
    c.clearRect(0, 0, 400, 200);
    stone.draw(c, at(size), look, { cores: [0, 0], average: 0, lanes: undefined }, ratio);
    const px = (x: number, y: number): number[] => [...c.getImageData(x * ratio, y * ratio, 1, 1).data];
    // its middle, and a place only a bigger one covers
    return { drawn: fill.mock.calls.splice(0).length, middle: px(200, 100), side: px(150, 100)[3] ?? 0 };
  };
  const first = draw(80, colours);
  expect(first).toMatchObject({ drawn: 1, side: 0 });
  expect(first.middle[3]).toBe(255);
  expect(draw(80, colours)).toEqual({ ...first, drawn: 0 });
  expect(draw(140, colours)).toMatchObject({ drawn: 1, side: 255 });
  expect(draw(80, colours, 1.5).drawn).toBe(1);
  const red = draw(80, { ...colours, stone: [200, 20, 20] });
  expect(red.drawn).toBe(1);
  expect(red.middle[0]).toBeGreaterThan(150);
});
