// The router keeps the last two minutes of the Home page's figures (milkflint.home
// history), and the page takes its own samples too: the two series are about two
// seconds apart each, at times a second or so from each other's. Merged, every
// sample the page already has stays where it is, and the router's fill in only
// where the page has none nearby: comparing each with the last one kept instead
// would collapse a run of interleaved samples into one point.

/**
 * Merges `incoming` into `existing` (both chronological) in O(N + M). Every
 * existing sample stays. An incoming one within `tolerance` seconds of an
 * existing sample doesn't add a point; it stands in for the nearest one (at that
 * sample's time) when `better` says so, once per existing sample. The rest are
 * added in order.
 */
export function mergeSeries<T>(
  existing: readonly T[],
  incoming: readonly T[],
  timeOf: (s: T) => number,
  tolerance: number,
  better: (incoming: T, existing: T) => boolean,
  at: (s: T, t: number) => T,
): T[] {
  const kept = existing.slice();
  const added: T[] = [];
  const replaced = new Set<number>();
  // the first existing sample not before the current incoming one's window
  let k = 0;
  for (const b of incoming) {
    const t = timeOf(b);
    while (k < kept.length && timeOf(kept[k] as T) < t - tolerance) k++;
    let near = -1;
    for (let x = k; x < kept.length && timeOf(kept[x] as T) <= t + tolerance; x++) {
      if (near === -1 || Math.abs(timeOf(kept[x] as T) - t) < Math.abs(timeOf(kept[near] as T) - t)) near = x;
    }
    if (near === -1) added.push(b);
    else if (!replaced.has(near) && better(b, kept[near] as T)) {
      kept[near] = at(b, timeOf(kept[near] as T));
      replaced.add(near);
    }
  }
  const out: T[] = [];
  let i = 0;
  let j = 0;
  while (i < kept.length || j < added.length) {
    const a = kept[i];
    const b = added[j];
    if (b === undefined || (a !== undefined && timeOf(a) <= timeOf(b))) {
      out.push(a as T);
      i++;
    } else {
      out.push(b);
      j++;
    }
  }
  return out;
}
