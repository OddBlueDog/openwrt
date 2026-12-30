// This tab as a member of the bench, against a made-up router.
import assert from 'node:assert/strict';
import { afterEach, mock, test } from 'node:test';
import { BenchMember, LOST_MS } from '../src/features/test-bench/member.ts';
import { Reports } from '../src/features/test-bench/reports.ts';

afterEach(() => {
  mock.reset();
});

/** Answers this tab's calls after `wait`: `polls` in turn, and it keeps what the tab sent. */
function router(
  polls: object[],
  wait: (method: string) => Promise<unknown> = () => Promise.resolve(),
): { polled: Record<string, unknown>[]; reported: Record<string, unknown>[] } {
  const seen = { polled: [] as Record<string, unknown>[], reported: [] as Record<string, unknown>[] };
  const answer = (method: string, args: Record<string, unknown>): object => {
    if (method === 'sync') return { now: 5000 };
    if (method === 'leave') return { left: true };
    if (method === 'report') {
      seen.reported.push(args);
      return { stored: true };
    }
    seen.polled.push(args);
    return { now: 5000, me: 'm1', bench: { id: 'b', name: 'Lab' }, members: [], ...polls.shift() };
  };
  mock.method(globalThis, 'fetch', (url: string, init: { body: string }) => {
    const body = JSON.parse(init.body) as { id: number; params: [string, string, string, Record<string, unknown>] }[];
    const reply =
      url === '/ubus'
        ? body.map(({ id, params: [, , method, args] }) => ({ jsonrpc: '2.0', id, result: [0, answer(method, args)] }))
        : { sid: 'a'.repeat(32), member: 'm1', key: 'k', bench: 'b', name: 'Mac' };
    const methods = url === '/ubus' ? body.map(({ params }) => params[2]) : ['join'];
    return Promise.all(methods.map(wait)).then(() => Response.json(reply));
  });
  mock.timers.enable({ apis: ['setTimeout', 'setInterval'] });
  return seen;
}

/** Lets `ms` go by, and what then follows from it. */
async function later(ms: number): Promise<void> {
  mock.timers.tick(ms);
  for (let i = 0; i < 20; i++) await new Promise(setImmediate);
}

const first = '0a1b2c3d4e5f';
const second = '1a1b2c3d4e5f';
const of = (id: string, state: string): object => ({
  run: { id, t0: 1000, end: 60_000, state, schedule: { dry: true, phases: [], length: 60_000 } },
});

test('a late join response cannot bring a member back after leaving', async () => {
  const hold = Promise.withResolvers<undefined>();
  const seen = router([], (method) => (method === 'join' ? hold.promise : Promise.resolve()));
  const member = new BenchMember();
  const joining = member.join({ token: 'x' });
  await member.leave();
  hold.resolve(undefined);
  await joining;
  await later(0);
  assert.equal(member.session, undefined);
  assert.equal(seen.polled.length, 0);
});

test('reports leave room for UTF-8 and the spaces the router adds', async () => {
  const seen = router([]);
  const reports = new Reports(first, 17);
  // Fewer than 30,000 JS characters together, over 32 KiB of UTF-8.
  for (let i = 0; i < 6; i++) reports.record(['err', i, '故障'.repeat(1200)]);
  await reports.flush('a'.repeat(32));
  assert.ok(seen.reported.length > 1);
  assert.equal(seen.reported.flatMap((r) => r['records']).length, 6);
  for (const [i, r] of seen.reported.entries()) {
    assert.equal(r['seq'], 17 + i);
    assert.ok(Buffer.byteLength(JSON.stringify(r)) < 32 * 1024);
  }
});

test('a refused batch splits, skipping only an individual record that cannot fit', async () => {
  const kept: unknown[][] = [];
  const sent: number[] = [];
  mock.method(globalThis, 'fetch', (_url: string, init: { body: string }) => {
    const calls = JSON.parse(init.body) as {
      id: number;
      params: [string, string, string, { records: unknown[][]; seq: number }];
    }[];
    const responses = calls.map(({ id, params: [, , , { records, seq }] }) => {
      const large = records.some((r) => r[2] === 'large');
      if (!large) {
        kept.push(...records);
        sent.push(seq);
      }
      return { jsonrpc: '2.0', id, result: [0, large ? { error: 'the report is too long' } : { stored: true }] };
    });
    return Promise.resolve(Response.json(responses));
  });
  const reports = new Reports(first, 9);
  reports.record(['visible', 1]);
  reports.record(['err', 2, 'large']);
  reports.record(['end', 3, 'completed']);
  await reports.flush('a'.repeat(32));
  assert.deepEqual(kept, [
    ['visible', 1],
    ['end', 3, 'completed'],
  ]);
  assert.deepEqual(sent, [9, 10]);
});

test('an answer to a poll from before leaving cannot start a run', async () => {
  const hold = Promise.withResolvers<undefined>();
  const seen = router([of(first, 'running')], (method) => (method === 'poll' ? hold.promise : Promise.resolve()));
  const member = new BenchMember();
  await member.join({ token: 'x' });
  await later(0);
  assert.equal(seen.polled.length, 1);
  await member.leave();
  hold.resolve(undefined);
  await later(1000);
  assert.equal(member.getState().status, 'out');
  assert.equal(member.getState().run, undefined);
  assert.equal(member.getState().poll, undefined);
  assert.equal(member.getState().me, undefined);
});

test('joining another bench forgets the old schedule, even if the run id is reused', async () => {
  const seen = router([of(first, 'running'), of(first, 'done')]);
  const member = new BenchMember();
  await member.join({ token: 'x' });
  await later(0);
  await member.leave();
  assert.equal(member.getState().schedule, undefined);
  await member.join({ token: 'y' });
  await later(0);
  assert.deepEqual(
    seen.polled.map((p) => p['run']),
    ['', ''],
  );
});

test('a different run already collecting ends our old run before switching the report destination', async () => {
  const seen = router([of(first, 'running'), of(second, 'collecting'), of(second, 'done')]);
  const member = new BenchMember();
  await member.join({ token: 'x' });
  await later(0);
  await later(1000);
  await later(1000);
  assert.equal(member.getState().run?.id, second);
  assert.deepEqual(
    seen.reported.map((r) => r['run']),
    [first],
  );
});

test('a final report whose reply was lost goes again during collection', async () => {
  let reports = 0;
  const seen = router([of(first, 'running'), of(first, 'stopping'), of(first, 'collecting'), of(first, 'done')], (method) =>
    method === 'report' && ++reports === 1 ? Promise.reject(new TypeError('Failed to fetch')) : Promise.resolve(),
  );
  const member = new BenchMember();
  await member.join({ token: 'x' });
  await later(0);
  for (let i = 0; i < 3; i++) await later(1000);
  assert.equal(seen.reported.length, 2);
  assert.deepEqual(seen.reported[1], seen.reported[0]);
  assert.equal((seen.reported[1]?.['records'] as unknown[][]).at(-1)?.[0], 'end');
});

test('opening a page in the middle of a run skips phases that have already finished', async () => {
  const phases = [0, 3000].map((start) => ({ kind: 'idle', start, dur: 3000, roles: {} }));
  const run = { id: first, t0: 1000, end: 7000, state: 'running', schedule: { dry: true, phases, length: 6000 } };
  const seen = router([{ run }, of(first, 'stopping')]);
  const member = new BenchMember();
  await member.join({ token: 'x' });
  await later(0);
  await later(50);
  await later(1000);
  const records = seen.reported.flatMap((r) => r['records'] as unknown[][]);
  assert.deepEqual(
    records.filter((r) => r[0] === 'mark').map((r) => r[1]),
    [1],
  );
});

test('a stalled poll stops loads after five seconds even without a failed response', async () => {
  const hold = Promise.withResolvers<undefined>();
  let polls = 0;
  const seen = router([of(first, 'running'), of(first, 'running')], (method) =>
    method === 'poll' && ++polls > 1 ? hold.promise : Promise.resolve(),
  );
  const member = new BenchMember();
  await member.join({ token: 'x' });
  await later(0);
  for (let i = 0; i < LOST_MS + 2000; i += 1000) await later(1000);
  const records = seen.reported.flatMap((r) => r['records'] as unknown[][]);
  assert.equal(records.filter((r) => r[0] === 'lost').length, 1);
  hold.resolve(undefined);
  await later(0);
  await member.leave();
  assert.equal(seen.reported.flatMap((r) => r['records'] as unknown[][]).filter((r) => r[0] === 'found').length, 1);
});

test('a page opened again during a run goes on with the results where it was', async () => {
  const run = { id: '0a1b2c3d4e5f', t0: 1000, end: 60_000 };
  const schedule = { dry: true, phases: [], length: 60_000 };
  const seen = router([{ run: { ...run, state: 'running', schedule, next_seq: 58 } }, { run: { ...run, state: 'stopping' } }]);
  const member = new BenchMember();
  await member.join({ token: 'x' });
  await later(0);
  assert.equal(member.getState().run?.id, run.id);
  // the run stops: what the page holds goes to the router
  await later(1000);
  assert.deepEqual(
    seen.reported.map((r) => r['seq']),
    [58],
  );
});

test('a second bench in the same tab numbers its signals anew', async () => {
  const signals = [{ n: 7, from: 'm2', pair: 'p', kind: 'bye' }];
  const seen = router([{ signals }]);
  const member = new BenchMember();
  await member.join({ token: 'x' });
  await later(0);
  await later(1000);
  await member.join({ token: 'y' });
  await later(0);
  assert.deepEqual(
    seen.polled.map((p) => p['signals']),
    [0, 7, 0],
  );
});

test("a run's last report, still on its way as the next run starts, takes nothing from that one", async () => {
  const hold = Promise.withResolvers<undefined>();
  const seen = router([of(first, 'running'), of(first, 'stopping'), of(second, 'running'), of(second, 'stopping')], (method) =>
    method === 'report' ? hold.promise : Promise.resolve(),
  );
  const member = new BenchMember();
  await member.join({ token: 'x' });
  await later(0);
  await later(1000);
  await later(1000);
  assert.equal(member.getState().run?.id, second);
  await later(1000);
  hold.resolve(undefined);
  await later(0);
  assert.deepEqual(
    seen.reported.map((r) => [r['run'], r['seq']]),
    [
      [first, 0],
      [second, 0],
    ],
  );
});

test('results whose reply was lost go again as they were, and what came after them next', async () => {
  const phases = [0, 3000].map((start) => ({ kind: 'idle', start, dur: 3000, roles: {} }));
  const run = { id: '0a1b2c3d4e5f', t0: 5000, end: 60_000, state: 'running', schedule: { dry: true, phases, length: 50_000 } };
  const seen = router(Array.from({ length: 20 }, () => ({ run })));
  // the router has the first report, but its answer gets lost
  const answered = globalThis.fetch;
  let lost = 0;
  mock.method(globalThis, 'fetch', async (url: string, init: RequestInit) => {
    const reply = await answered(url, init);
    if (lost === 0 && seen.reported.length === 1) {
      lost++;
      throw new TypeError('Failed to fetch');
    }
    return reply;
  });
  const member = new BenchMember();
  await member.join({ token: 'x' });
  for (let i = 0; i < 100; i++) await later(100);
  const sent = seen.reported.map((r) => JSON.stringify([r['seq'], r['records']]));
  assert.equal(lost, 1);
  assert.equal(sent[1], sent[0]);
  // the router keeps the first with a number: those have both phases' marks
  const kept = seen.reported.filter((r, i) => seen.reported.findIndex((q) => q['seq'] === r['seq']) === i);
  const marks = kept.flatMap((r) => r['records'] as unknown[][]).filter((r) => r[0] === 'mark');
  assert.deepEqual(
    marks.map((r) => r[1]),
    [0, 1],
  );
});
