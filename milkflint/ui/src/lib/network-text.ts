// Words for where the network work runs (the CPU lanes on Performance
// Tuning and Smart Queue).
import type { NetworkLive } from '@/hooks/use-network-live';
import { tx } from '@/i18n/core';

/** [1, 2, 3] -> "CPUs 1–3" */
export function cpuText(cpus: readonly number[]): string {
  if (cpus.length === 0) return tx('api', 'cpus.none');
  const ranges: [number, number][] = [];
  for (const c of cpus) {
    const last = ranges.at(-1);
    if (last !== undefined && c === last[1] + 1) last[1] = c;
    else ranges.push([c, c]);
  }
  const list = ranges.map(([a, b]) => (a === b ? String(a) : `${String(a)}–${String(b)}`)).join(', ');
  return tx('api', 'cpus.list', { count: cpus.length, list });
}

/** One sentence on how a download flow travels through the CPUs now. */
export function pathSentence(live: NetworkLive): string {
  const multi = live.queues.some((q) => q.download && q.number > 0);
  const pinned = live.queues.some((q) => q.download && q.cpu !== undefined);
  if (live.rss?.spreading === true) {
    const rings = live.rings.filter((r) => r.share > 0);
    const where = cpuText([...new Set(rings.map((r) => r.cpu).filter((c) => c !== undefined))].sort((a, b) => a - b));
    // one CAKE: packet-steering.sh gives it one ring, whose CPU does the whole download
    if (!multi && pinned && rings.length === 1) return tx('api', 'path.rss.oneRing', { where });
    return tx('api', multi && pinned ? 'path.rss.ownQueues' : 'path.rss.oneCake', { rings: rings.length, where });
  }
  if (live.rps.length > 0) {
    // a PPPoE line's download ifb has a sub-queue per CPU (sqm-scripts' XPS)
    return tx('api', multi && pinned ? 'path.rps.ownQueues' : 'path.rps', { cpus: cpuText(live.rps) });
  }
  return tx('api', 'path.local');
}
