import { tx } from '@/i18n/core';
import { numberFormat } from '@/i18n/intl';
// The line speed's two boxes: Mbit/s as text ('' follows Smart Queue), to and
// from the kbit/s the router keeps. Pure, so the tests run it.
import { z } from 'zod';
import type { LineSpeed } from './model';

/** The router keeps up to 100 Gbit/s (milkflint.line set). */
const MOST_MBIT = 100_000;

const lineErrorText = (): string => tx('dashboard', 'lineForm.typeASpeedInMbitSSuch');

// A decimal keyboard follows the language of the device. Accept the UI's
// decimal separator as well as a dot, but never accept thousands separators.
function normalized(v: string): string {
  const decimal =
    numberFormat()
      .formatToParts(1.5)
      .find((p) => p.type === 'decimal')?.value ?? '.';
  return v.trim().replace(decimal, '.');
}

function lineTextOk(v: string): boolean {
  const t = normalized(v);
  if (t === '') return true;
  return /^\d{1,6}(?:\.\d{1,3})?$/.test(t) && Number(t) > 0 && Number(t) <= MOST_MBIT;
}

export const mbit = (kbit: number | undefined): string =>
  kbit === undefined ? '' : numberFormat({ useGrouping: false, maximumFractionDigits: 3 }).format(kbit / 1000);
const kbit = (v: string): number | undefined => (v.trim() === '' ? undefined : Math.round(Number(normalized(v)) * 1000));

export const lineForm = (s: LineSpeed): LineForm => ({ down: mbit(s.down), up: mbit(s.up) });
export const lineSpeedFrom = (f: LineForm): LineSpeed => ({ down: kbit(f.down), up: kbit(f.up) });

const way = z.string().refine(lineTextOk, { error: lineErrorText });
export const lineFormSchema = z.object({ down: way, up: way });
export type LineForm = z.infer<typeof lineFormSchema>;
