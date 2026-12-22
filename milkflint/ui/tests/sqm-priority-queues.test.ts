import assert from 'node:assert/strict';
import { test } from 'node:test';
import { queuesConfirmed, type CakeQdisc, type CakeTin } from '../src/lib/api/stats.ts';
import { savedDirections, type Direction } from '../src/features/sqm/cake.ts';
import { priorityMap } from '../src/features/priorities/priority-match.ts';
import { recordQueues, type QueueHistory } from '../src/features/sqm/priority-queues.ts';
import { busySummary } from '../src/features/sqm/priority-load.ts';

test('known empty, failed and legacy queue reads differ', () => {
  assert.equal(queuesConfirmed({ qdiscs: [] }), false);
  assert.equal(queuesConfirmed({ qdiscs: [], qdiscs_ok: true }), true);
  assert.equal(queuesConfirmed({ qdiscs: [{ kind: 'cake', dev: 'wan' }], qdiscs_ok: false }), false);
  assert.equal(queuesConfirmed(undefined), false);
  assert.deepEqual(
    Object.values(priorityMap)
      .map((m) => [m.dscp, m.tin])
      .sort(([a = 0], [b = 0]) => a - b),
    [
      [0, 1],
      [1, 0],
      [32, 3],
      [34, 2],
      [46, 3],
    ],
  );
});

const options = { bandwidth: 1000, diffserv: 'diffserv4', wash: true };
function fixture(
  tick: number,
  changes: (id: number, index: number) => Partial<CakeTin> = () => ({}),
  ids = [1, 3, 10],
  load = 0.9,
): Direction {
  const dev = 'ifb4pppoe-wan';
  const child = (id: number): CakeQdisc => ({
    dev,
    kind: 'cake',
    handle: '0:',
    parent: '12:' + id.toString(16),
    options,
    bytes: Math.round((load * 2000 * tick) / ids.length),
    tins: Array.from({ length: 4 }, (_, index) => ({
      sent_bytes: tick * 100,
      sent_packets: tick * 10,
      backlog_bytes: 0,
      avg_delay_us: 100,
      peak_delay_us: 200,
      target_us: 1000,
      drops: tick,
      ecn_mark: tick,
      ack_drops: 0,
      ...changes(id, index),
    })),
  });
  const root: CakeQdisc = { dev, kind: 'cake_mq', handle: '12:', options, bytes: 100_000 * tick };
  return { dev, download: true, root, queues: ids.map(child) };
}

test('strict PPPoE selection, duplicate handles on distinct parents, hex sort, stale estimates, independent maxima', () => {
  const d = fixture(1);
  const extra: CakeQdisc = { kind: 'cake', dev: 'eth1' };
  const q = [extra, { ...extra, dev: 'wg_out' }, d.root, ...d.queues, { ...extra, dev: d.dev, parent: '11:4' }];
  assert.deepEqual(savedDirections(q, 'wan'), []);
  assert.deepEqual(savedDirections(q, 'pppoe-wan'), [d]);
  const first = recordQueues(undefined, 0, d);
  const second = recordQueues(
    first,
    2500,
    fixture(
      2,
      (id) =>
        id === 1
          ? { sent_bytes: 100, avg_delay_us: 99000, peak_delay_us: 80000 }
          : { avg_delay_us: id === 3 ? 2100 : 0, peak_delay_us: id === 10 ? 2500 : 2300 },
      [10, 3, 1],
    ),
  );
  const c = second.latest?.classes[3];
  assert.deepEqual(
    second.source.queues.map((q) => q.parent),
    ['12:1', '12:3', '12:a'],
  );
  assert.equal(c?.rate, 640);
  assert.equal(c.avg, 2100);
  assert.equal(c.avgQueue, 3);
  assert.equal(c.peak, 2500);
  assert.equal(c.peakQueue, 10);
  assert.equal(c.marks, 3);
  assert.equal(c.drops, 3);
  assert.equal(c.acks, 0);
  assert.equal(recordQueues(second, 2500, d), second);
  assert.equal(recordQueues(second, 5000, fixture(3, undefined, [1, 3])).latest, undefined);
  assert.equal(recordQueues(second, 8000, d).latest, undefined);
  assert.equal(recordQueues(second, 4500, d).latest, undefined);
  const changed = fixture(3);
  const changedChild = changed.queues[0];
  assert.ok(changedChild);
  changedChild.handle = '2:';
  assert.equal(recordQueues(second, 4500, changed).latest, undefined);
  changedChild.options = { ...options, diffserv: 'diffserv3' };
  assert.equal(recordQueues(second, 4500, changed).mode, undefined);
});

test('missing fields invalidate only affected metrics, unknown mode never inferred from count', () => {
  const base = recordQueues(undefined, 0, fixture(1));
  const d = fixture(2, (id) => (id === 1 ? { drops: 0, ecn_mark: undefined, avg_delay_us: undefined } : {}));
  const q = recordQueues(base, 2000, d);
  assert.equal(q.latest?.classes[2]?.rate, 1200);
  assert.equal(q.latest.classes[2].marks, undefined);
  assert.equal(q.latest.classes[2].drops, undefined);
  assert.equal(q.latest.classes[2].avg, undefined);
  d.root.options = { bandwidth: 'unlimited', diffserv: 'diffserv4' };
  assert.equal(recordQueues(base, 2000, d).latest?.share, undefined);
  d.root.options = { bandwidth: 1000 };
  assert.equal(recordQueues(base, 2000, d).mode, undefined);
  const missing = fixture(2);
  const leaf = missing.queues[1];
  assert.ok(leaf);
  delete leaf.bytes;
  assert.equal(recordQueues(base, 2000, missing).latest?.rate, undefined);
  const plain = fixture(2);
  const child = plain.queues[0];
  assert.ok(child);
  const root = { ...child, parent: undefined };
  const one = { ...plain, root, queues: [root] };
  assert.equal(recordQueues(recordQueues(undefined, 0, one), 2000, one).latest?.classes[0]?.rate, 0);
});

test('qualification and warning streaks respect the individual queue, gaps, duration, clearance and hysteresis', () => {
  let q: QueueHistory | undefined;
  const run = (i: number, noisy: number, load = 0.9) => {
    q = recordQueues(
      q,
      i * 2000,
      fixture(i, (id, tin) => (tin === 3 && id === noisy ? { avg_delay_us: 3500 } : {}), [1, 2, 3], load),
    );
    return q;
  };
  run(0, 0);
  run(1, 1);
  run(2, 2);
  assert.deepEqual(run(3, 3).warnings, []);
  assert.equal(run(4, 3).load.busy, true);
  const fifth = run(5, 3);
  assert.deepEqual(fifth.warnings, [{ queue: 3, tin: 3, seconds: 6, background: true }]);
  assert.equal(busySummary(fifth.intervals, 3).highest, 3500);
  assert.equal(busySummary(fifth.intervals.slice(1), 3).highest, undefined);
  assert.equal(run(6, 0).warnings.length, 1);
  assert.equal(run(7, 0).warnings.length, 0);
  const low = (i: number, bytes: number) => {
    const d = fixture(i, undefined, [1, 2, 3]);
    for (const child of d.queues) child.bytes = bytes;
    q = recordQueues(q, i * 2000, d);
    return q;
  };
  assert.equal(low(8, 4700).load.busy, true);
  assert.equal(low(9, 5100).load.busy, true);
  assert.equal(low(10, 5500).load.busy, false);
  assert.equal(run(14, 3).latest, undefined);
  assert.equal(run(15, 3).load.busy, false);
  assert.deepEqual(run(16, 3).warnings, []);
});
test('only backlog or drops cannot establish a short wait and idle is a gap', () => {
  const first = recordQueues(undefined, 0, fixture(0));
  for (const values of [{ backlog_bytes: 100 }, { sent_bytes: 0, backlog_bytes: 30 }, { drops: 2, sent_packets: 2 }]) {
    const q = recordQueues(
      first,
      2000,
      fixture(1, () => values),
    );
    assert.equal(q.latest?.classes[2]?.waiting, true);
    assert.equal(q.latest.classes[2].avg, undefined);
  }
  const idle = recordQueues(
    first,
    2000,
    fixture(1, () => ({ sent_bytes: 0 })),
  );
  assert.equal(idle.latest?.classes[3]?.avg, undefined);
  assert.equal(idle.latest?.classes[3]?.waiting, false);
});

test('a late child reset discards earlier provisional warnings and requires a new run', () => {
  const sample = (i: number, reset = false) =>
    fixture(i, (id, tin) => {
      if (id === 10 && reset) return { sent_bytes: 0 };
      if (id === 1 && tin === 3) return { avg_delay_us: 9000 };
      return {};
    });
  let history = recordQueues(undefined, 0, sample(0));
  for (let i = 1; i < 3; i++) history = recordQueues(history, i * 2000, sample(i));
  const reset = recordQueues(history, 6000, sample(3, true));
  assert.equal(reset.latest, undefined);
  assert.deepEqual(reset.warnings, []);
  assert.equal(reset.streaks.size, 0);
  assert.deepEqual(recordQueues(reset, 8000, sample(4)).warnings, []);
});
