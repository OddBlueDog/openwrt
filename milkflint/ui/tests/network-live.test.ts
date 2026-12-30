// The live view of where the network work runs, from two samples of the
// router's counters: the Ethernet with and without threads of its own (its
// packets handled in softirq), and the CPU a download's CAKE runs on.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { networkLiveOf, type Sample } from '../src/hooks/use-network-live.ts';
import type { NetThread, Pipeline } from '../src/lib/api/pipeline.ts';
import type { CakeQdisc } from '../src/lib/api/stats.ts';

const thread = (name: string, cpus: number[], time: number, wait: number | null = time * 1000): NetThread => ({
  name,
  cpus,
  time,
  wait,
  runs: time,
});

/** four CPUs and four rings, each ring's interrupt on its own CPU */
function pipeline(n: number, threaded: boolean, over: Partial<Pipeline> = {}): Pipeline {
  return {
    cpu: ['cpu', 'cpu0', 'cpu1', 'cpu2', 'cpu3'].map((name) => ({ name, total: n * 200, idle: n * 100, softirq: n * 60 })),
    rss: { dev: 'eth1', rings: 4, table: [0, 128, 0, 0], hash: 'toeplitz' },
    rings: [0, 1, 2, 3].map((ring) => ({
      ring,
      irq: { irq: 100 + ring, cpus: [ring], count: n * 1000 * (ring + 1) },
      thread: threaded ? thread(`napi/mtk_eth-${String(ring + 6)}`, [ring], n * 20) : null,
    })),
    tx: { irq: { irq: 99, cpus: [0], count: n * 500 }, thread: threaded ? thread('napi/mtk_eth-5', [0], n * 10) : null },
    eth_threads: [],
    wifi: { irqs: [], threads: [thread('mt76-tx phy0', [2, 3], n * 5)] },
    rps: [],
    xps: [],
    ...over,
  };
}
const sample = (n: number, p: Pipeline): Sample => ({ at: n * 2000, pipeline: p, bytes: new Map() });
const live = (threaded: boolean, qdiscs: CakeQdisc[] = [], over: Partial<Pipeline> = {}) =>
  networkLiveOf(sample(2, pipeline(2, threaded, over)), sample(1, pipeline(1, threaded, over)), qdiscs);
const cake = (dev: string, more: Partial<CakeQdisc> = {}): CakeQdisc => ({ kind: 'cake', dev, handle: '1:', ...more });

test('no Ethernet thread: softirq, on the CPU of each interrupt, and none of it waits for a CPU', () => {
  const now = live(false);
  assert.equal(now.ethSoftirq, true);
  assert.deepEqual(
    now.rings.map((r) => [r.cpu, r.softirq, r.load, r.irqRate]),
    [0, 1, 2, 3].map((r) => [r, true, undefined, 500 * (r + 1)]),
  );
  assert.deepEqual(now.send, { cpu: 0, irqRate: 250, load: undefined, softirq: true });
  // only the Wi-Fi's threads have waits to show
  assert.deepEqual(
    now.threads.map((t) => t.name),
    ['mt76-tx phy0'],
  );
});

test('threads for the Ethernet: each one’s CPU use, and no softirq', () => {
  const now = live(true);
  assert.equal(now.ethSoftirq, false);
  assert.deepEqual(
    now.rings.map((r) => [r.cpu, r.softirq, r.load]),
    [0, 1, 2, 3].map((r) => [r, false, 0.1]),
  );
  assert.deepEqual([now.send?.softirq, now.send?.load], [false, 0.05]);
  assert.equal(now.threads.length, 6);
});

test('Ethernet threads that can’t be told apart, or no counters of its at all, isn’t softirq', () => {
  const none = { rings: [], tx: { irq: null, thread: null } };
  assert.equal(live(false, [], { ...none, eth_threads: [thread('napi/mtk_eth-5', [0], 1)] }).ethSoftirq, false);
  const empty = live(false, [], none);
  assert.equal(empty.ethSoftirq, false);
  assert.equal(empty.send, undefined);
});

test('one CAKE for the download runs where the one ring with flows does; the upload’s is anywhere', () => {
  const qdiscs = [cake('ifb4eth1'), cake('eth1')];
  const cpus = (over: Partial<Pipeline> = {}): (number | undefined)[] => live(false, qdiscs, over).queues.map((q) => q.cpu);
  assert.deepEqual(cpus(), [1, undefined]);
  // three rings feed it, or the hardware spreads nothing: no one CPU
  assert.deepEqual(cpus({ rss: { dev: 'eth1', rings: 4, table: [0, 43, 43, 42] } }), [undefined, undefined]);
  assert.deepEqual(cpus({ rss: { dev: 'eth1', rings: 4, table: [128, 0, 0, 0] } }), [undefined, undefined]);
  assert.deepEqual(cpus({ rss: null }), [undefined, undefined]);
});

test('a CAKE per ring runs on its ring’s CPU', () => {
  const qdiscs = [
    cake('ifb4eth1', { kind: 'cake_mq', handle: '8001:' }),
    ...[1, 2, 3, 4].map((n) => cake('ifb4eth1', { handle: '0:', parent: `8001:${String(n)}` })),
  ];
  assert.deepEqual(
    live(false, qdiscs, { rss: { dev: 'eth1', rings: 4, table: [0, 43, 43, 42] } }).queues.map((q) => [q.number, q.cpu]),
    [1, 2, 3, 4].map((n) => [n, n - 1]),
  );
});
