import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { TimePoint } from '@/components/charts/time-axis';
import type { HomeHistory } from '@/features/dashboard/api';
import type { LiveSample } from '@/features/wifi/api';
import { type LiveBand, liveSeed, liveStart, mergePoints } from '@/features/wifi/live';

test('mergePoints keeps the points there are when the router history interleaves with them', () => {
  const page: [number, number | null][] = [
    [100, 10],
    [102.1, 11],
    [104.3, 12],
    [106.4, 13],
  ];
  const router: [number, number | null][] = [99, 101, 103, 105, 107].map((t) => [t, 50]);
  assert.deepEqual(mergePoints(page, router), page);
  // an empty point near a router one takes its value, at its own time; a gap is filled
  assert.deepEqual(
    mergePoints(
      [
        [100, null],
        [102, 7],
        [110, 8],
      ],
      [
        [100.4, 40],
        [106, 60],
      ],
    ),
    [
      [100, 40],
      [102, 7],
      [106, 60],
      [110, 8],
    ],
  );
});

test('liveSeed puts the router history in the graph and leaves the rates as they were', () => {
  const before: TimePoint[] = [[200, 6_000_000]];
  const band = { radio: 'radio1', down: 5_000_000, up: 1_000_000, airtime: 0.3, history: before } as unknown as LiveBand;
  const state = { ...liveStart(), at: 200_000, bands: [band], history: new Map([['radio1', before]]) };
  const status = { radio1: { iwinfo: { phy: 'phy1' } } } as unknown as LiveSample['status'];
  const history = {
    now: 1000,
    interval: 2,
    radios: ['phy1'],
    samples: [990, 992, 994].map((t) => ({ t, radios: [3_000_000] })),
  } as unknown as HomeHistory;
  // received at 200 s (browser clock): the router's 990..994 land at 190..194
  const next = liveSeed(state, status, { history, at: 200_000 });
  const b = next.bands?.find((x) => x.radio === 'radio1');
  assert.ok(b !== undefined);
  assert.equal(b.down, 5_000_000);
  assert.equal(b.up, 1_000_000);
  assert.equal(b.airtime, 0.3);
  assert.deepEqual(b.history, [
    [190, 3_000_000],
    [192, 3_000_000],
    [194, 3_000_000],
    [200, 6_000_000],
  ]);
  assert.equal(next.historyAt, 200_000);
  assert.equal(next.at, 200_000);
});
