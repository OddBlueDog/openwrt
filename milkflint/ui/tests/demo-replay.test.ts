// The demo's replay draws counters between recorded samples, and only
// counters: a list sorted by a figure moves its items along between
// samples, and another item at the same place is not a counter that grew.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { answerAt } from '@/demo/replay';
import type { Entry } from '@/demo/recording';

/** An entry answered with `data` at each of `times` (ms). */
const entry = (times: number[], data: unknown[]): Entry => ({
  params: {},
  samples: times.map((t, i) => ({ t, r: [0, data[i]] })),
});

/** The data the entry answers `elapsed` ms in, times left as recorded. */
const at = (e: Entry, elapsed: number): unknown => {
  const r = answerAt(e, elapsed, 0);
  return Array.isArray(r) ? r[1] : r;
};

test('a counter in a list is drawn between samples', () => {
  const e = entry([0, 10_000], [{ ports: [{ name: 'lan1', rx_bytes: 1000 }] }, { ports: [{ name: 'lan1', rx_bytes: 3000 }] }]);
  assert.deepEqual(at(e, 5000), { ports: [{ name: 'lan1', rx_bytes: 2000 }] });
});

test('another lookup at the same place in the last lookups is not drawn between the two', () => {
  const e = entry(
    [0, 10_000],
    [
      { rows: [{ device: 'pixel-8', name: 'a.example', type: 1, took_us: 0 }] },
      { rows: [{ device: 'pixel-8', name: 'b.example', type: 28, took_us: 5_000_000 }] },
    ],
  );
  // halfway, the first sample's row as it was: no type or time made up between the two
  assert.deepEqual(at(e, 5000), { rows: [{ device: 'pixel-8', name: 'a.example', type: 1, took_us: 0 }] });
});

test('the busiest list re-sorted between samples keeps each count with its own name', () => {
  const e = entry(
    [0, 10_000],
    [
      {
        rows: [
          { key: 'x.example', count: 10 },
          { key: 'y.example', count: 20 },
        ],
      },
      {
        rows: [
          { key: 'y.example', count: 40 },
          { key: 'x.example', count: 50 },
        ],
      },
    ],
  );
  assert.deepEqual(at(e, 5000), {
    rows: [
      { key: 'x.example', count: 10 },
      { key: 'y.example', count: 20 },
    ],
  });
});

test('a process told by its pid keeps its counters when only its state changes', () => {
  const e = entry(
    [0, 10_000],
    [{ processes: [{ pid: 7, state: 'S', ticks: 100 }] }, { processes: [{ pid: 7, state: 'R', ticks: 300 }] }],
  );
  assert.deepEqual(at(e, 5000), { processes: [{ pid: 7, state: 'S', ticks: 200 }] });
});
