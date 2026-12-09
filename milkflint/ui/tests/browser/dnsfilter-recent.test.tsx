// The newest lookups as the card reads them: a router that takes `newest`
// answers them newest first; one from before it refuses the argument, and
// then every page (oldest first, 500 at a time) is read and turned round.
// Their times of day from the answer's `now`, or, from a router that
// doesn't send it, the hours' `now`, asked right after. The first 50 are
// read every 10 s, more than that every 30 s.
import { expect, test, vi } from 'vitest';
import type { z } from 'zod';
import { getLastLookups } from '@/features/dnsfilter/api';
import { dnsFilterQueries } from '@/features/dnsfilter/queries';
import type * as Ubus from '@/lib/ubus';

const router: { newest: boolean; now: boolean; kept: number; asked: unknown[] } = vi.hoisted(() => ({
  newest: true,
  // whether its answer carries the front's clock (an older router's doesn't)
  now: false,
  kept: 1200,
  asked: [],
}));

vi.mock('@/lib/ubus', async (importOriginal) => {
  const real = await importOriginal<typeof Ubus>();
  // a lookup `i` of those kept (0 the oldest), `at` seconds after the front started
  const row = (i: number) => ({
    at: 100 + i,
    device: 'phone',
    name: `n${String(i)}.example`,
    type: 1,
    outcome: 'forwarded',
    lists: [],
    took_us: 1000,
  });
  return {
    ...real,
    call: (object: string, method: string, params: Record<string, number>, schema: z.ZodType): Promise<unknown> => {
      router.asked.push({ method, ...params });
      if (method === 'hours') return Promise.resolve(schema.parse({ now: 100 + router.kept, hours: [], bounds_us: [] }));
      if (method !== 'recent') return Promise.reject(new real.UbusError(object, method, real.UbusStatus.methodNotFound));
      const { newest, skip } = params;
      if (newest !== undefined) {
        if (!router.newest) return Promise.reject(new real.UbusError(object, method, real.UbusStatus.invalidArgument));
        const rows = Array.from({ length: Math.min(newest, router.kept) }, (_, i) => row(router.kept - 1 - i));
        const now = router.now ? { now: 100 + router.kept } : {};
        return Promise.resolve(schema.parse({ rows, kept: router.kept, more: router.kept > rows.length, ...now }));
      }
      const from = skip ?? 0;
      const rows = Array.from({ length: Math.max(0, Math.min(500, router.kept - from)) }, (_, i) => row(from + i));
      return Promise.resolve(schema.parse({ rows, more: router.kept - from > 500 }));
    },
  };
});

test('a router that takes newest, its clock not in the answer: the hours asked for it', async () => {
  router.newest = true;
  router.now = false;
  router.asked = [];
  const got = await getLastLookups(50);
  expect(got.rows.map((r) => r.name).slice(0, 2)).toEqual(['n1199.example', 'n1198.example']);
  expect(got.rows).toHaveLength(50);
  expect([got.kept, got.more]).toEqual([1200, true]);
  expect(router.asked).toEqual([{ method: 'recent', newest: 50 }, { method: 'hours' }]);
  // the newest was a second ago by the front's clock: a second before this browser's now
  expect(Date.now() / 1000 - (got.rows[0]?.when ?? 0)).toBeCloseTo(1, 0);
});

test('a router that takes newest and says its clock: one ask, newest first, with how many it keeps', async () => {
  router.newest = true;
  router.now = true;
  router.asked = [];
  const got = await getLastLookups(50);
  expect(got.rows.map((r) => r.name).slice(0, 2)).toEqual(['n1199.example', 'n1198.example']);
  expect([got.kept, got.more]).toEqual([1200, true]);
  // no hours asked for its clock
  expect(router.asked).toEqual([{ method: 'recent', newest: 50 }]);
  expect(Date.now() / 1000 - (got.rows[0]?.when ?? 0)).toBeCloseTo(1, 0);
});

test('a router from before newest: every page read and turned round, the newest kept', async () => {
  router.newest = false;
  router.now = false;
  router.asked = [];
  const got = await getLastLookups(50);
  expect(got.rows.map((r) => r.name).slice(0, 2)).toEqual(['n1199.example', 'n1198.example']);
  expect(got.rows).toHaveLength(50);
  expect([got.kept, got.more]).toEqual([1200, true]);
  expect(router.asked.filter((a) => (a as { skip?: number }).skip !== undefined)).toEqual([
    { method: 'recent', skip: 0 },
    { method: 'recent', skip: 500 },
    { method: 'recent', skip: 1000 },
  ]);
  // its clock from the hours, asked after the pages
  expect(router.asked.at(-1)).toEqual({ method: 'hours' });
});

test('the first 50 read every 10 s; more than that, every 30 s', () => {
  expect(dnsFilterQueries.recent(50).every).toBe(10_000);
  expect(dnsFilterQueries.recent(100).every).toBe(30_000);
  expect(dnsFilterQueries.recent(2000).every).toBe(30_000);
});
