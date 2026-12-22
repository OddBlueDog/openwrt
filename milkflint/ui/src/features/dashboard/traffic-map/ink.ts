// What the traffic map draws with. The theme's colours as its canvas needs
// them: as numbers, to mix and to fade; every tint on the map comes from the
// theme through here. And the canvas itself, the page's or a worker's.
import { canvasRgb } from '@/theme/color';

export type Rgb = readonly [number, number, number];

const WHITE: Rgb = [255, 255, 255];
const BLACK: Rgb = [0, 0, 0];

/** A theme's colour as red, green and blue, 0 to 255, however it's written: the canvas reads it. */
function channels(colour: string): Rgb {
  const c = document.createElement('canvas').getContext('2d', { willReadFrequently: true });
  if (c === null) return [0, 0, 0];
  c.canvas.width = 1;
  c.canvas.height = 1;
  c.fillStyle = colour;
  c.fillRect(0, 0, 1, 1);
  const [red = 0, green = 0, blue = 0] = c.getImageData(0, 0, 1, 1).data;
  return [red, green, blue];
}

/** What a canvas is drawn on with, on the page or in a worker. */
export type Pen = CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D;
export const pen = (canvas: HTMLCanvasElement | OffscreenCanvas): Pen | null =>
  'toDataURL' in canvas ? canvas.getContext('2d') : canvas.getContext('2d');
/** A canvas that isn't shown: a worker has no document to make one. */
export function blank(width: number, height: number): HTMLCanvasElement | OffscreenCanvas {
  if (typeof document === 'undefined') return new OffscreenCanvas(width, height);
  return Object.assign(document.createElement('canvas'), { width, height });
}

export const mix = (a: Rgb, b: Rgb, part: number): Rgb => {
  const p = Math.max(0, Math.min(1, part));
  return [a[0] + (b[0] - a[0]) * p, a[1] + (b[1] - a[1]) * p, a[2] + (b[2] - a[2]) * p];
};
export const css: (colour: Rgb, alpha?: number) => string = canvasRgb;
/** Light falling on something, and the shade on its other side: over its own colour. */
export const sheen = (alpha: number): string => css(WHITE, alpha);
export const shaded = (alpha: number): string => css(BLACK, alpha);

/** How light a colour looks, 0 to 1. */
const lightness = ([r, g, b]: Rgb): number => (0.3 * r + 0.59 * g + 0.11 * b) / 255;
const grey = ([r, g, b]: Rgb): boolean => Math.max(r, g, b) - Math.min(r, g, b) < 16;

export interface Colours {
  dark: boolean;
  /** The theme has no colours of its own: the ball goes without too. */
  mono: boolean;
  card: Rgb;
  /** Down and up on the card, and small traffic. */
  ways: readonly [Rgb, Rgb];
  small: Rgb;
  /** The same inside the stone, which is dark in every theme. */
  inside: { ways: readonly [Rgb, Rgb]; small: Rgb };
  thread: Rgb;
  glass: Rgb;
  warning: Rgb;
  /** What a busy core gives off. */
  ember: Rgb;
  stone: Rgb;
}

export function readColours(el: Element): Colours {
  const style = getComputedStyle(el);
  const read = (name: string): Rgb => channels(style.getPropertyValue(name).trim());
  const card = read('--card');
  const ways = [read('--chart-2'), read('--chart-1')] as const;
  const small = read('--chart-3');
  const mono = grey(ways[0]) && grey(ways[1]);
  const warning = read('--warning');
  const spark = style.getPropertyValue('--color-brand-spark').trim();
  const lift = (c: Rgb): Rgb => mix(c, WHITE, Math.max(0, 0.66 - lightness(c)));
  return {
    dark: lightness(card) < 0.5,
    mono,
    card,
    ways,
    small,
    // two greys lifted off the dark stone would come out alike
    inside: mono
      ? {
          ways: [
            [246, 246, 246],
            [158, 158, 158],
          ],
          small: WHITE,
        }
      : { ways: [lift(ways[0]), lift(ways[1])], small: lift(small) },
    thread: read('--border'),
    glass: mix(read('--border'), read('--muted-foreground'), 0.35),
    warning,
    ember: mono || spark === '' ? warning : channels(spark),
    stone: read('--brand-stone'),
  };
}
