import assert from 'node:assert/strict';
import { afterEach, test } from 'node:test';
import { QueryObserver } from '@tanstack/react-query';
import { z } from 'zod';
import { prioritySnapshotGate, readPrioritySnapshot } from '../src/features/lan/queries.ts';
import { feature as priorities } from '../src/features/priorities/feature.ts';
import { priorityData } from '../src/features/priorities/model.ts';
import { priorityQueries } from '../src/features/priorities/queries.ts';
import { feature as sqm } from '../src/features/sqm/feature.ts';
import { sqmData } from '../src/features/sqm/model.ts';
import { sqmQueries } from '../src/features/sqm/queries.ts';
import { createQueryClient } from '../src/lib/query/client.ts';
import { login, logout } from '../src/lib/session.ts';

const original = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = original;
});

const requests = z.array(
  z.object({
    id: z.number(),
    params: z.tuple([z.string(), z.string(), z.string(), z.record(z.string(), z.unknown())]),
  }),
);

function connections(cost: number, result = 0) {
  const calls: Record<string, unknown>[] = [];
  globalThis.fetch = (_url, init) => {
    const batch = requests.parse(JSON.parse(typeof init?.body === 'string' ? init.body : '[]'));
    return Promise.resolve(
      Response.json(
        batch.map(({ id, params: [, object, method, args] }) => {
          assert.equal(object + '.' + method, 'milkflint.connections.list');
          calls.push(args);
          return {
            id,
            jsonrpc: '2.0',
            result: [
              result,
              {
                total: 0,
                count: 0,
                max: 4096,
                offloaded: 0,
                partial: false,
                cost_ms: cost,
                cut: 0,
                rows: [],
                devices: [],
                family: { ipv4: 0, ipv6: 0 },
                proto: { tcp: 0, udp: 0, other: 0 },
              },
            ],
          };
        }),
      ),
    );
  };
  return calls;
}

test('the finder reopens when the cooldown expires during a countdown tick', (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const clock = t.mock.method(performance, 'now', () => 0);
  const gate = prioritySnapshotGate(createQueryClient());
  const changes: number[] = [];
  t.after(gate.subscribe(() => changes.push(gate.snapshot())));
  gate.wait(1000);
  // The timer fires just before its deadline. The next clock read is already past it.
  clock.mock.mockImplementation(() => 1000);
  clock.mock.mockImplementationOnce(() => 999.9);
  t.mock.timers.tick(1000);
  t.mock.timers.tick(1);
  assert.deepEqual(changes, [1, 0]);
});

test('snapshot admission is single-flight and cost-limited across owners and reads never stay cached', async (t) => {
  let now = 10;
  t.mock.method(performance, 'now', () => now);
  const client = createQueryClient();
  const calls = connections(90);
  const one = readPrioritySnapshot(client, { rows: 100 });
  await assert.rejects(readPrioritySnapshot(client, { rows: 200, addrs: ['192.168.1.7'] }), /current connection reading/);
  assert.equal((await one).cost_ms, 90);
  assert.equal(client.getQueryCache().getAll().length, 0);
  await client.invalidateQueries();
  now += 8999;
  await assert.rejects(readPrioritySnapshot(client, { rows: 100 }), /Wait 1 s/);
  now++;
  await readPrioritySnapshot(client, { rows: 200, addrs: ['192.168.1.8'] });
  assert.deepEqual(calls, [{ rows: 100 }, { rows: 200, addrs: ['192.168.1.8'] }]);
  assert.equal(client.getQueryCache().getAll().length, 0);
  // Signing out resets the session cooldown gate immediately.
  globalThis.fetch = (_url, init) => {
    const body = typeof init?.body === 'string' ? init.body : '';
    if (body.includes('"logout":true')) return Promise.resolve(Response.json({}));
    const batch = requests.parse(JSON.parse(body === '' ? '[]' : body));
    return Promise.resolve(
      Response.json(
        batch.map(({ id, params: [, object, method] }) => {
          if (object === 'session' && method === 'login')
            return { id, jsonrpc: '2.0', result: [0, { ubus_rpc_session: 'a'.repeat(32) }] };
          if (object === 'milkflint.adminpassword') return { id, jsonrpc: '2.0', result: [0, { set: true }] };
          return { id, jsonrpc: '2.0', result: [0, {}] };
        }),
      ),
    );
  };
  await login('root', 'secret');
  await logout();
  const afterSignOut = connections(0);
  await readPrioritySnapshot(client, { rows: 100 });
  assert.equal(afterSignOut.length, 1);
});

test('a failed connection read does not retry and uses the five second cooldown even on a scope change', async (t) => {
  let now = 0;
  t.mock.method(performance, 'now', () => now);
  const client = createQueryClient();
  const calls = connections(0, 4);
  await assert.rejects(readPrioritySnapshot(client, { rows: 100 }), /notFound/);
  assert.equal(client.getQueryCache().getAll().length, 0);
  now = 4999;
  await assert.rejects(readPrioritySnapshot(client, { rows: 100, family: 'ipv6' }), /Wait/);
  assert.equal(calls.length, 1);
  now = 5000;
  const retry = connections(0);
  await readPrioritySnapshot(client, { rows: 100 });
  assert.equal(retry.length, 1);
});

const empty = { sqm: [], milkflint: [], firewall: [], wanDevice: 'eth1', wanProto: 'dhcp', devices: [] };
const pages = [
  ['Smart Queue', sqm, sqmQueries.settings().queryKey, sqmData(empty)],
  ['Traffic priorities', priorities, priorityQueries.settings().queryKey, priorityData(empty)],
] as const;
for (const [name, feature, queryKey, data] of pages)
  test(name + ' prefetch skips stale but observed settings, preserving the active form and counter version', async () => {
    const client = createQueryClient();
    let calls = 0;
    globalThis.fetch = () => {
      calls++;
      return Promise.resolve(Response.json([]));
    };
    client.setQueryData(queryKey, data, { updatedAt: 1 });
    const observer = new QueryObserver(client, { queryKey, queryFn: () => Promise.resolve(data), refetchOnMount: false });
    const stop = observer.subscribe(() => undefined);
    feature.prefetch(client);
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
    assert.equal(calls, 0);
    assert.equal(client.getQueryState(queryKey)?.dataUpdatedAt, 1);
    stop();
    feature.prefetch(client);
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
    assert.equal(calls, 1);
    client.clear();
  });
