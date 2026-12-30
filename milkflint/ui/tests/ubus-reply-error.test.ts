// A reply that doesn't match its schema: the error names the call and what
// didn't match, rather than a bare zod error that says neither.
import assert from 'node:assert/strict';
import { afterEach, test } from 'node:test';
import { z } from 'zod';
import {
  call,
  exec,
  getSessionId,
  onSessionExpired,
  routerHealth,
  SessionExpiredError,
  setSessionId,
  UbusError,
  UbusReplyError,
  UbusStatus,
  UnreachableError,
} from '../src/lib/ubus.ts';

const request = z.object({ id: z.number() });
const realFetch = globalThis.fetch;

afterEach(() => {
  globalThis.fetch = realFetch;
});

test('a late session.access answer expires only the login it checked', async (t) => {
  const original = getSessionId();
  t.after(() => {
    setSessionId(original);
  });
  let expired = 0;
  t.after(
    onSessionExpired(() => {
      expired++;
    }),
  );
  for (const changed of [true, false]) {
    setSessionId('first');
    const checking = Promise.withResolvers<undefined>();
    const access = Promise.withResolvers<Response>();
    const denied = (id: number) => Response.json({ jsonrpc: '2.0', id, error: { code: -32002, message: 'Access denied' } });
    globalThis.fetch = (_input, init) => {
      const body: unknown = JSON.parse(typeof init?.body === 'string' ? init.body : 'null');
      if (Array.isArray(body)) return Promise.resolve(denied(request.parse(body[0]).id));
      checking.resolve(undefined);
      return access.promise;
    };
    const pending = exec('system', 'info');
    await checking.promise;
    if (changed) setSessionId('second');
    access.resolve(denied(0));
    await assert.rejects(pending, SessionExpiredError);
    assert.equal(expired, changed ? 0 : 1);
  }
});

test('only a matching access denial can sign out the user after a refused call', async (t) => {
  const original = getSessionId();
  setSessionId('active');
  let expired = 0;
  t.after(() => {
    setSessionId(original);
  });
  t.after(
    onSessionExpired(() => {
      expired++;
    }),
  );
  const denied = { code: -32002, message: 'Access denied' };
  const acl = t.mock.method(console, 'error', () => undefined);
  const active = Response.json({ jsonrpc: '2.0', id: 0, result: [0, {}] });
  for (const answer of [
    Response.json({}),
    Response.json({ jsonrpc: '2.0', id: 0 }),
    Response.json({ jsonrpc: '2.0', id: 1, error: denied }),
    Response.json({ jsonrpc: '2.0', id: 0, error: denied }, { status: 503 }),
    Response.json({ jsonrpc: '2.0', id: 0, error: { code: -32000, message: 'Object not found' } }),
    Response.json({ jsonrpc: '2.0', id: 0, result: [UbusStatus.timeout] }),
    active,
  ]) {
    let checks = 0;
    globalThis.fetch = (_input, init) => {
      const body: unknown = JSON.parse(typeof init?.body === 'string' ? init.body : 'null');
      if (Array.isArray(body)) {
        const calls = z.array(request).parse(body);
        return Promise.resolve(Response.json(calls.map(({ id }) => ({ jsonrpc: '2.0', id, error: denied }))));
      }
      checks++;
      return Promise.resolve(answer);
    };
    const refused = (error: unknown): boolean => error instanceof UbusError && error.code === UbusStatus.permissionDenied;
    await Promise.all([assert.rejects(exec('test', 'read'), refused), assert.rejects(exec('test', 'write'), refused)]);
    assert.equal(checks, 1);
    assert.equal(expired, 0);
    assert.equal(acl.mock.callCount(), answer === active ? 2 : 0);
  }
});

test('restart detection needs a valid session.access response to this request', async () => {
  const denied = { code: -32002, message: 'Access denied' };
  for (const [answer, health] of [
    [Response.json({ jsonrpc: '2.0', id: 1, error: denied }), 'down'],
    [Response.json({ jsonrpc: '2.0', id: 0, error: denied }, { status: 503 }), 'down'],
    [Response.json({ jsonrpc: '2.0', id: 0, result: [UbusStatus.timeout] }), 'down'],
    [Response.json({ jsonrpc: '2.0', id: 0, result: [0], error: denied }), 'down'],
    [Response.json({ jsonrpc: '2.0', id: 0, result: [0, {}] }), 'up'],
    [Response.json({ jsonrpc: '2.0', id: 0, error: denied }), 'restarted'],
  ] as const) {
    globalThis.fetch = () => Promise.resolve(answer);
    assert.equal(await routerHealth('active', 1_000), health);
  }
});

test('aborting a timed call leaves the other calls in that tick batched and unaffected', async () => {
  const controller = new AbortController();
  const batches: number[] = [];
  globalThis.fetch = (_input, init) => {
    const batch = z.array(request).parse(JSON.parse(typeof init?.body === 'string' ? init.body : 'null'));
    batches.push(batch.length);
    const signal = init?.signal;
    if (signal) {
      return new Promise((_, reject) => {
        signal.addEventListener('abort', () => {
          reject(new TypeError('connection lost'));
        });
      });
    }
    return Promise.resolve(Response.json(batch.map(({ id }) => ({ jsonrpc: '2.0', id, result: [0] }))));
  };
  const first = exec('test', 'one');
  const timed = exec('uci', 'confirm', {}, { signal: controller.signal });
  const last = exec('test', 'two');
  await Promise.all([first, last]);
  controller.abort();
  await assert.rejects(timed, UnreachableError);
  assert.deepEqual(batches.sort(), [1, 2]);
});

test('a reply of the wrong shape rejects with UbusReplyError naming the call', async () => {
  globalThis.fetch = (_input, init) => {
    const body: unknown = JSON.parse(typeof init?.body === 'string' ? init.body : 'null');
    const replies = (Array.isArray(body) ? body : [body]).map((item) => ({
      jsonrpc: '2.0',
      id: request.parse(item).id,
      result: [0, { values: 3 }],
    }));
    return Promise.resolve(Response.json(replies));
  };
  await assert.rejects(call('uci', 'get', {}, z.object({ values: z.record(z.string(), z.unknown()) })), (err: unknown) => {
    assert.ok(err instanceof UbusReplyError);
    assert.equal(err.object, 'uci');
    assert.equal(err.method, 'get');
    assert.ok(err.message.startsWith('uci.get: '), err.message);
    assert.ok(err.message.includes('values'), err.message);
    return true;
  });
});

// rpcd passes an empty table on as no data at all ([0] alone): a milkflint
// method that answered {} (Home's layout with none saved) must still meet
// its generated schema, as an object with every field left out
test('a typed call answered with an empty table resolves to {}', async () => {
  globalThis.fetch = (_input, init) => {
    const body: unknown = JSON.parse(typeof init?.body === 'string' ? init.body : 'null');
    const replies = (Array.isArray(body) ? body : [body]).map((item) => ({
      jsonrpc: '2.0',
      id: request.parse(item).id,
      result: [0],
    }));
    return Promise.resolve(Response.json(replies));
  };
  const reply = await call('milkflint.home', 'get', {});
  assert.deepEqual(reply, {});
  assert.equal(reply.widgets, undefined);
});
