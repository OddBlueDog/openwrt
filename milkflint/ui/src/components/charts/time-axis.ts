// What the charts over time (time-chart.tsx and the charts beside them)
// share: their points, where a plot starts when charts one above another
// line up, the clock for their hovers, and a line's rows as drawn.

/** Where a plot starts, px from its chart's left, when charts (and HTML) one above another line up: 5.5rem. */
export const PLOT_LEFT = 88;

export type TimePoint = readonly [number, number | null];

export interface ChartRow {
  t: number;
  v: number | null;
  line: string;
}

/** "14:30:05" within three hours, "14:30" beyond: epoch seconds. */
export function clockText(t: number, seconds: boolean): string {
  return new Date(t * 1000).toLocaleTimeString(undefined, {
    hour: '2-digit',
    minute: '2-digit',
    ...(seconds ? { second: '2-digit' } : {}),
    hourCycle: 'h23',
  });
}

/**
 * A line's rows as drawn: within [from, to], clamped to [0, max], and a null
 * wherever the recording has a gap longer than `gap` (so the line breaks).
 * Guarantees non-decreasing timestamps so area fills never fold backwards.
 */
export function chartRows(
  l: { label: string; points: readonly TimePoint[] },
  from: number,
  to: number,
  max: number,
  gap: number,
  min = 0,
): ChartRow[] {
  let ordered = l.points;
  for (let i = 1; i < ordered.length; i++) {
    const prev = ordered[i - 1];
    const cur = ordered[i];
    if (prev !== undefined && cur !== undefined && cur[0] < prev[0]) {
      ordered = [...ordered].sort((a, b) => a[0] - b[0]);
      break;
    }
  }
  const out: ChartRow[] = [];
  let last: number | undefined;
  for (const [t, v] of ordered) {
    if (!Number.isFinite(t) || t < from || t > to) continue;
    const clamped = v === null || !Number.isFinite(v) ? null : Math.min(Math.max(v, min), max);
    if (last !== undefined && t === last) {
      const prevRow = out[out.length - 1];
      if (prevRow !== undefined && clamped !== null) prevRow.v = clamped;
      continue;
    }
    if (last !== undefined && t - last > gap) out.push({ t: (t + last) / 2, v: null, line: l.label });
    out.push({ t, v: clamped, line: l.label });
    last = t;
  }
  return out;
}

/**
 * Non-null points that have no adjacent non-null neighbour (e.g. a single
 * sample right after boot or an isolated reading between gaps), so the chart
 * can draw a dot instead of leaving an invisible single-vertex path.
 */
export function isolatedPoints(rows: readonly ChartRow[]): ChartRow[] {
  const out: ChartRow[] = [];
  for (let i = 0; i < rows.length; i++) {
    const cur = rows[i];
    if (cur === undefined || cur.v === null) continue;
    const prev = rows[i - 1];
    const next = rows[i + 1];
    const hasPrev = prev !== undefined && prev.v !== null;
    const hasNext = next !== undefined && next.v !== null;
    if (!hasPrev && !hasNext) out.push(cur);
  }
  return out;
}

export interface SparklineAxis {
  points: TimePoint[];
  from: number;
  to: number;
  step: number;
}

/**
 * Maps right-aligned `values` in `slots` to `[t, v]` points and a consistent
 * `[from, to]` axis. When `timeOf` returns `undefined` for leading empty slots,
 * extrapolates `from` / `to` from the known timestamps and `step` rather than
 * mixing raw slot indices (`0`) with epoch seconds.
 */
export function sparklineAxis(
  values: readonly (number | undefined)[],
  slots: number,
  timeOf?: (slot: number) => number | undefined,
  step?: number,
): SparklineAxis {
  const safeSlots = Math.max(1, slots);
  const offset = safeSlots - values.length;

  if (timeOf === undefined) {
    const points: TimePoint[] = values.map((v, i) => [offset + i, v ?? null]);
    const from = 0;
    const to = Math.max(safeSlots - 1, 1);
    return { points, from, to, step: 1 };
  }

  let firstSlot = -1;
  let firstT = 0;
  let lastSlot = -1;
  let lastT = 0;
  const rawTimes: (number | undefined)[] = new Array<number | undefined>(values.length);
  for (let i = 0; i < values.length; i++) {
    const slot = offset + i;
    const t = timeOf(slot);
    rawTimes[i] = t;
    if (t !== undefined) {
      if (firstSlot === -1) {
        firstSlot = slot;
        firstT = t;
      }
      lastSlot = slot;
      lastT = t;
    }
  }

  // When no value slot had a timestamp, try the axis endpoints before falling back to slot indices.
  if (firstSlot === -1) {
    const t0 = timeOf(0);
    const tEnd = timeOf(safeSlots - 1);
    if (t0 !== undefined && tEnd !== undefined && tEnd > t0) {
      const s = step !== undefined && step > 0 ? step : safeSlots > 1 ? (tEnd - t0) / (safeSlots - 1) : 1;
      const points: TimePoint[] = values.map((v, i) => [t0 + (offset + i) * s, v ?? null]);
      return { points, from: t0, to: tEnd, step: s };
    }
    const points: TimePoint[] = values.map((v, i) => [offset + i, v ?? null]);
    return { points, from: 0, to: Math.max(safeSlots - 1, 1), step: 1 };
  }

  const resolvedStep =
    step !== undefined && step > 0
      ? step
      : lastSlot > firstSlot && lastT > firstT
        ? (lastT - firstT) / (lastSlot - firstSlot)
        : 1;

  const to = timeOf(safeSlots - 1) ?? lastT + (safeSlots - 1 - lastSlot) * resolvedStep;
  const rawFrom = timeOf(0);
  const from = rawFrom !== undefined && rawFrom < to ? rawFrom : to - (safeSlots - 1) * resolvedStep;
  const safeTo = Math.max(to, from + resolvedStep);

  const points: TimePoint[] = new Array<TimePoint>(values.length);
  for (let i = 0; i < values.length; i++) {
    const slot = offset + i;
    const t = rawTimes[i] ?? from + slot * resolvedStep;
    points[i] = [t, values[i] ?? null];
  }
  return { points, from, to: safeTo, step: resolvedStep };
}
