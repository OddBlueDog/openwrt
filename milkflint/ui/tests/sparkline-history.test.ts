import assert from 'node:assert/strict';
import { test } from 'node:test';
import { chartRows, isolatedPoints, sparklineAxis } from '@/components/charts/time-axis';
import { appendSample, HISTORY, mergeHistory, type Sample, seedSamples } from '@/features/dashboard/readings';

test('sparklineAxis extrapolates leading empty slots without mixing epoch seconds and slot 0', () => {
  const now = 1_796_203_532;
  const times = [now - 8, now - 6, now - 4, now - 2, now];
  const values = [10, 20, 30, 25, 15];
  const slots = 60;
  // Exact pattern Tile uses: undefined for slots before times starts
  const axis = sparklineAxis(values, slots, (slot) => times[slot - (slots - times.length)], 2);
  assert.equal(axis.step, 2);
  assert.equal(axis.to, now);
  assert.equal(axis.from, now - 59 * 2);
  assert.equal(axis.points.length, 5);
  assert.deepEqual(axis.points[0], [now - 8, 10]);
  assert.deepEqual(axis.points[4], [now, 15]);
});

test('sparklineAxis infers step from known timestamps when step is omitted', () => {
  const now = 1_796_203_532;
  const times = [now - 20, now - 15, now - 10, now - 5, now];
  const slots = 120;
  const axis = sparklineAxis([1, 2, 3, 4, 5], slots, (slot) => times[slot - (slots - times.length)]);
  assert.equal(axis.step, 5);
  assert.equal(axis.to, now);
  assert.equal(axis.from, now - 119 * 5);
});

test('sparklineAxis falls back to slot indices when no timestamps are known', () => {
  const axis = sparklineAxis([4, 8], 10);
  assert.equal(axis.from, 0);
  assert.equal(axis.to, 9);
  assert.equal(axis.step, 1);
  assert.deepEqual(axis.points, [
    [8, 4],
    [9, 8],
  ]);
});

test('isolatedPoints picks only single non-null vertices without adjacent neighbours', () => {
  const rows = [
    { t: 10, v: 5, line: 'a' },
    { t: 12, v: null, line: 'a' },
    { t: 14, v: 7, line: 'a' },
    { t: 16, v: 8, line: 'a' },
    { t: 18, v: null, line: 'a' },
    { t: 20, v: 3, line: 'a' },
  ];
  assert.deepEqual(
    isolatedPoints(rows).map((r) => r.t),
    [10, 20],
  );
});

test('seedSamples aligns router timestamps to browser clock and caps at HISTORY', () => {
  const routerNow = 1_700_000_200;
  const browserNow = 1_700_000_215; // browser 15 s ahead
  const seeded = seedSamples(
    {
      now: routerNow,
      interval: 2,
      radios: ['phy0'],
      samples: Array.from({ length: 64 }, (_, i) => ({
        t: routerNow - (63 - i) * 2,
        cpu: 0.25,
        memory: 0.4,
        wan_down: 500_000,
        wan_up: 100_000,
        wifi_down: 220_000,
        wifi_up: 50_000,
        devices: 6,
        conntrack: 150,
        radios: [250_000],
      })),
    },
    browserNow,
  );
  assert.equal(seeded.length, HISTORY);
  assert.equal(seeded.at(-1)?.t, browserNow);
  assert.equal(seeded.at(0)?.t, browserNow - (HISTORY - 1) * 2);
  assert.equal(seeded.at(0)?.conntrack, 150);
});

test('mergeHistory merges chronological samples in O(N+M), deduplicating near timestamps', () => {
  const mk = (t: number, wanDown: number | undefined): Sample => ({
    t,
    cpu: wanDown === undefined ? undefined : 0.1,
    memory: 0.4,
    wanDown,
    wanUp: wanDown,
    wifiDown: wanDown,
    wifiUp: wanDown,
    devices: 5,
    conntrack: 100,
  });
  const existing = [mk(100, 1000), mk(102, undefined), mk(110, 2000)];
  // Incoming fills the gap at 104..108 and gives 102 its rates (at 102's time); 110 already has its own
  const incoming = [mk(102.2, 1500), mk(104, 1600), mk(106, 1700), mk(108, 1800), mk(110.3, 2100)];
  const merged = mergeHistory(existing, incoming);
  assert.deepEqual(
    merged.map((s) => [s.t, s.wanDown]),
    [
      [100, 1000],
      [102, 1500],
      [104, 1600],
      [106, 1700],
      [108, 1800],
      [110, 2000],
    ],
  );
});

test('mergeHistory keeps every sample of two series interleaved a second or so apart', () => {
  const mk = (t: number, wanDown: number): Sample => ({
    t,
    cpu: 0.1,
    memory: 0.4,
    wanDown,
    wanUp: wanDown,
    wifiDown: wanDown,
    wifiUp: wanDown,
    devices: 5,
    conntrack: 100,
  });
  // the page's polls (2.0-2.3 s apart) and the router's samples (2 s apart) a second or so from them:
  // comparing each with the last one kept collapsed the whole run into one point
  const page = [100, 102.1, 104.3, 106.4, 108.6, 110.7].map((t, i) => mk(t, 1000 + i));
  const router = [99, 101, 103, 105, 107, 109, 111].map((t, i) => mk(t, 2000 + i));
  const merged = mergeHistory(page, router);
  // every page sample stays as it was; the router's near one add nothing
  assert.deepEqual(
    merged.map((s) => s.t),
    page.map((s) => s.t),
  );
  assert.deepEqual(
    merged.map((s) => s.wanDown),
    page.map((s) => s.wanDown),
  );
  // the router's samples fill a gap in the page's (the tab was hidden), before and after it too
  const gappy = [mk(100, 1), mk(102, 2), mk(112, 3), mk(114, 4)];
  const filled = mergeHistory(
    gappy,
    [96, 98, 104, 106, 108, 110, 116].map((t) => mk(t + 0.2, 9)),
  );
  assert.deepEqual(
    filled.map((s) => s.t),
    [96.2, 98.2, 100, 102, 104.2, 106.2, 108.2, 110.2, 112, 114, 116.2],
  );
});

test('appendSample keeps chronological order when a stalled reading arrives behind router history', () => {
  const mk = (t: number, devices: number): Sample => ({
    t,
    cpu: 0.1,
    memory: 0.4,
    wanDown: 1000,
    wanUp: 500,
    wifiDown: 400,
    wifiUp: 200,
    devices,
    conntrack: 100,
  });
  // Router history already filled up to t=115; a stalled live reading arrives with t=110
  const seeded = [mk(109, 4), mk(111, 4), mk(113, 4), mk(115, 5)];
  const afterLate = appendSample(seeded, mk(110, 5));
  assert.deepEqual(
    afterLate.map((s) => s.t),
    [109, 111, 113, 115],
  );
  // A stalled reading falling in a gap before the end is inserted in order, never appended backwards
  const gappy = [mk(100, 4), mk(115, 5)];
  const inserted = appendSample(gappy, mk(108, 5));
  assert.deepEqual(
    inserted.map((s) => s.t),
    [100, 108, 115],
  );
  // Replacing a tail sample within tolerance never steps backwards past the prior sample
  const close = [mk(100, 4), mk(104.5, 4), mk(105.5, 5)];
  const replaced = appendSample(close, mk(104.2, 5));
  assert.deepEqual(
    replaced.map((s) => s.t),
    [100, 104.5, 105.5],
  );
});

test('chartRows sorts out-of-order points so area fills never fold backwards', () => {
  const rows = chartRows(
    {
      label: 'Devices',
      points: [
        [100, 4],
        [102, 4],
        [115, 5],
        [110, 5],
        [117, 5],
      ],
    },
    100,
    120,
    10,
    5,
  );
  // Timestamps must be strictly increasing, with a clean null break across 102..110
  for (let i = 1; i < rows.length; i++) {
    assert.ok((rows[i]?.t ?? 0) > (rows[i - 1]?.t ?? 0));
  }
  assert.deepEqual(
    rows.map((r) => [r.t, r.v]),
    [
      [100, 4],
      [102, 4],
      [106, null],
      [110, 5],
      [115, 5],
      [117, 5],
    ],
  );
});
