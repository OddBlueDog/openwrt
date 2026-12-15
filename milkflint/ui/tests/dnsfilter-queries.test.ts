// Exercise the actual ubus payload, query keys and invalidation with a
// simulated router. The page must never show one record type's verdict
// as the answer for another type.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { QueryObserver } from '@tanstack/react-query';
import { z } from 'zod';
import { allowName, setRules } from '../src/features/dnsfilter/api.ts';
import { dnsFilterQueries } from '../src/features/dnsfilter/queries.ts';
import { createQueryClient } from '../src/lib/query/client.ts';

const batch = z.array(
  z.object({
    id: z.number(),
    params: z.tuple([z.string(), z.literal('milkflint.dnsfilter'), z.string(), z.record(z.string(), z.unknown())]),
  }),
);

test('checking a name sends its record type, waits for Check and refreshes the active verdict after a save', async (t) => {
  const client = createQueryClient();
  const calls: Record<string, unknown>[] = [];
  let exception = false;
  t.mock.method(globalThis, 'fetch', (_url: unknown, init: RequestInit) => {
    const requests = batch.parse(JSON.parse(typeof init.body === 'string' ? init.body : '[]'));
    return Promise.resolve(
      Response.json(
        requests.map(({ id, params: [, , method, args] }) => {
          assert.equal(method, 'check');
          calls.push(args);
          const allowed = exception || args['type'] === 'AAAA';
          return {
            id,
            jsonrpc: '2.0',
            result: [
              0,
              {
                name: args['name'],
                verdict: allowed ? 'allowed' : 'blocked',
                cause: allowed ? 'ownrule' : 'list',
                labels: 2,
                lists: allowed ? [] : ['Ads'],
                action: allowed ? 'forward' : 'null',
              },
            ],
          };
        }),
      ),
    );
  });
  const name = 'typed.example';
  const a = dnsFilterQueries.check(name, 'A');
  const aaaa = dnsFilterQueries.check(name, 'AAAA');
  const observer = new QueryObserver(client, { ...a, enabled: false });
  const stop = observer.subscribe(() => undefined);
  try {
    await client.invalidateQueries({ queryKey: ['dnsfilter'] });
    assert.equal(calls.length, 0);
    observer.setOptions(a);
    await client.query(a);
    assert.equal(observer.getCurrentResult().data?.verdict, 'blocked');
    assert.equal(client.getQueryData(aaaa.queryKey), undefined);
    assert.equal((await client.query(aaaa)).verdict, 'allowed');
    assert.equal(observer.getCurrentResult().data?.verdict, 'blocked');
    exception = true;
    await client.invalidateQueries({ queryKey: ['dnsfilter'] });
    assert.equal(observer.getCurrentResult().data?.verdict, 'allowed');
    assert.deepEqual(calls, [
      { name, type: 'A' },
      { name, type: 'AAAA' },
      { name, type: 'A' },
    ]);
  } finally {
    stop();
    client.clear();
  }
});

test('refused personal rules and disabled exceptions give actionable errors', async (t) => {
  t.mock.method(globalThis, 'fetch', (_url: unknown, init: RequestInit) => {
    const requests = batch.parse(JSON.parse(typeof init.body === 'string' ? init.body : '[]'));
    return Promise.resolve(
      Response.json(
        requests.map(({ id, params: [, , method] }) => ({
          id,
          jsonrpc: '2.0',
          result: [0, { error: method === 'allow' ? 'allow_conflict' : 'rule_limit' }],
        })),
      ),
    );
  });
  await assert.rejects(allowName('shop.example'), /\$badfilter/);
  await assert.rejects(setRules('a.b\n'.repeat(10_001)), /10,000 rules/);
});
