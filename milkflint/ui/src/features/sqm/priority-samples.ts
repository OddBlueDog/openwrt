// Monotonic milliseconds for all arithmetic. Epoch seconds only at chart
// boundaries. A reading is local to its source, independent of render time.
export const historySeconds = 300;
// Readings come two seconds apart. The count is a second bound on memory, for answers that come faster.
const historyRows = historySeconds / 2;
export const maxGap = 5000;
export const intervalSeconds = (at: number, before: number): number | undefined => {
  const elapsed = at - before;
  return elapsed >= 500 && elapsed <= maxGap ? elapsed / 1000 : undefined;
};
export const counter = (n: number | undefined): n is number => n !== undefined && Number.isSafeInteger(n) && n >= 0;
export const delta = (n: number | undefined, before: number | undefined): number | undefined =>
  counter(n) && counter(before) && n >= before ? n - before : undefined;

export function windowOf<T extends { at: number; seconds: number }>(rows: readonly T[], at: number): T[] {
  return rows.filter((row) => at - row.at + row.seconds * 1000 <= historySeconds * 1000).slice(-historyRows);
}

// Keep the monotonic axis stable through wall-clock corrections.
export const epochSeconds = (at: number): number => (performance.timeOrigin + at) / 1000;
