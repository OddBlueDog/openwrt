// The line speed's two boxes: Mbit/s as text ('' follows Smart Queue), to and
// from the kbit/s the router keeps. Pure, so the tests run it.
import { z } from 'zod';
import type { LineSpeed } from './model';

/** The router keeps up to 100 Gbit/s (milkflint.line set). */
const MOST_MBIT = 100_000;

const LINE_ERROR = 'Type a speed in Mbit/s, such as 500 or 67.5, up to 100,000.';

function lineTextOk(v: string): boolean {
  const t = v.trim();
  if (t === '') return true;
  return /^\d{1,6}(?:\.\d{1,3})?$/.test(t) && Number(t) > 0 && Number(t) <= MOST_MBIT;
}

const mbit = (kbit: number | undefined): string => (kbit === undefined ? '' : String(kbit / 1000));
const kbit = (v: string): number | undefined => (v.trim() === '' ? undefined : Math.round(Number(v.trim()) * 1000));

export const lineForm = (s: LineSpeed): LineForm => ({ down: mbit(s.down), up: mbit(s.up) });
export const lineSpeedFrom = (f: LineForm): LineSpeed => ({ down: kbit(f.down), up: kbit(f.up) });

const way = z.string().refine(lineTextOk, LINE_ERROR);
export const lineFormSchema = z.object({ down: way, up: way });
export type LineForm = z.infer<typeof lineFormSchema>;
