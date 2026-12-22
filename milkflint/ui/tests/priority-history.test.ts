import assert from 'node:assert/strict';
import { test } from 'node:test';
import { recordMatches, matchActivity } from '../src/features/priorities/priority-history.ts';

test('bandwidth uses elapsed time and excludes overlapping device resets from the total', () => {
  const first = recordMatches(
    undefined,
    0,
    { rule_0: 5, rule_1: 7, ignored_client: 3 },
    { rule_0: 600, rule_1: 900, ignored_client: 100 },
  );
  const next = recordMatches(
    first,
    2500,
    { rule_0: 6, rule_1: 9, ignored_client: 4 },
    { rule_0: 1600, rule_1: 2900, ignored_client: 1100 },
  );
  assert.equal(matchActivity(first, 'all').bps, undefined);
  assert.deepEqual(matchActivity(next, 'all').bandwidth, [[2.5, 9600]]);
  assert.equal(matchActivity(next, 'all').rate, 1.2);
  assert.equal(matchActivity(next, 'rule_1').bps, 6400);
  assert.equal(matchActivity(next, 'ignored_client').bps, 3200);
  assert.equal(matchActivity(recordMatches(next, 4500, next.hits, next.bytes), 'all').bps, 0);
  for (const read of [
    recordMatches(next, 10000, next.hits, next.bytes),
    recordMatches(next, 4500, next.hits),
    recordMatches(next, 4500, next.hits, { ...next.bytes, rule_0: 3 }),
    recordMatches(next, 4500, next.hits, { rule_0: 1700 }),
  ])
    assert.equal(matchActivity(read, 'all').bps, undefined);
});

test('LAN activity uses deltas, supports a rule filter and never logs the initial total', () => {
  const initial = recordMatches(undefined, 1000, { rule_0: 400, teams_audio: 100 });
  assert.equal(matchActivity(initial, 'all').rate, undefined);
  const read = recordMatches(initial, 3000, { rule_0: 410, teams_audio: 150 });
  assert.equal(recordMatches(read, 3000, read.hits), read);
  assert.equal(matchActivity(read, 'all').rate, 30);
  assert.equal(matchActivity(read, 'rule_0').rate, 5);
  assert.deepEqual(matchActivity(read, 'rule_0').recent, [{ key: 'rule_0', time: 3, count: 10 }]);
  const steady = recordMatches(read, 5100, read.hits);
  assert.equal(matchActivity(steady, 'all').rate, 0);
  assert.equal(matchActivity(steady, 'all').recent.length, 2);
});
test('counter reset, replaced rules, time reversal and gaps do not produce a spike', () => {
  const base = recordMatches(undefined, 1000, { rule_0: 100 });
  const read = recordMatches(base, 3000, { rule_0: 200 });
  for (const h of [
    recordMatches(read, 5000, { rule_0: 5 }),
    recordMatches(read, 5000, { rule_1: 400 }),
    recordMatches(read, 1000, { rule_0: 250 }),
  ]) {
    assert.equal(h.intervals.length, 0);
  }
  const back = recordMatches(read, 20000, { rule_0: 9000 });
  assert.equal(matchActivity(back, 'all').rate, undefined);
  assert.equal(matchActivity(back, 'all').recent.length, 1);
  assert.equal(matchActivity(recordMatches(back, 22000, { rule_0: 9010 }), 'all').rate, 5);
});
test('history and recent matches stay bounded', () => {
  let h = recordMatches(undefined, 0, { rule_0: 0 });
  for (let i = 1; i <= 325; i++) h = recordMatches(h, i * 2000, { rule_0: i });
  // five minutes of two-second readings
  assert.equal(h.intervals.length, 150);
  assert.equal(h.intervals[0]?.time, 352);
  assert.equal(matchActivity(h, 'all').recent.length, 30);
  assert.equal(matchActivity(h, 'all').recent[0]?.time, 650);
  assert.equal(matchActivity(recordMatches(h, 1000000, { rule_0: 9999 }), 'all').recent.length, 0);
});
