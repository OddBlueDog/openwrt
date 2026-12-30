// What a save sends rpcd (applyChanges), against a fake /ubus: unchecked for
// most configs; for the firewall, with rollback armed, checked by nft, then
// kept or undone.
import assert from 'node:assert/strict';
import { afterEach, test, type TestContext } from 'node:test';
import { z } from 'zod';
import { applyChanges, applyVerified, FirewallRejectedError } from '../src/lib/api/uci.ts';
import { getSessionId, SessionExpiredError, setSessionId, UbusError, UbusStatus, UnreachableError } from '../src/lib/ubus.ts';

const request = z.object({
  id: z.number(),
  params: z.tuple([z.string(), z.string(), z.string(), z.record(z.string(), z.unknown())]),
});
const realFetch = globalThis.fetch;

interface Rpcd {
  /** fw4 check in turn: an nft error, undefined for success, null or a status if RPC failed */
  checks?: (string | undefined | null | number)[];
  /** `uci apply` answers noData: nothing was staged */
  nothingStaged?: boolean;
  /** after the apply: requests lost, then confirmations or rollbacks with only the answer lost */
  lost?: number;
  answersLost?: number;
  /** Requests after the apply with no reply until the browser cancels them. */
  hanging?: number;
}

function fakeRpcd({ checks = [], nothingStaged = false, lost = 0, answersLost = 0, hanging = 0 }: Rpcd): string[] {
  const calls: string[] = [];
  let armed = false;
  globalThis.fetch = (_input, init) => {
    if (armed && hanging > 0) {
      hanging -= 1;
      calls.push('hang');
      const signal = init?.signal;
      if (!signal) return Promise.reject(new Error('unbounded request'));
      return new Promise((_, reject) => {
        signal.addEventListener('abort', () => {
          reject(new TypeError('request timed out'));
        });
      });
    }
    if (armed && lost > 0) {
      lost -= 1;
      calls.push('lost');
      return Promise.reject(new TypeError('fetch failed'));
    }
    const reply = { arrives: true };
    const body: unknown = JSON.parse(typeof init?.body === 'string' ? init.body : 'null');
    const replies = (Array.isArray(body) ? body : [body]).map((item) => {
      const { id, params } = request.parse(item);
      const [, object, method, args] = params;
      const what = `${object}.${method}`;
      calls.push(what === 'uci.apply' ? `uci.apply ${JSON.stringify(args)}` : what);
      if (what === 'uci.changes') return { jsonrpc: '2.0', id, result: [0, { changes: {} }] };
      if (what === 'uci.apply' && nothingStaged) return { jsonrpc: '2.0', id, result: [5] };
      if (what === 'uci.apply') armed = args['rollback'] === true;
      if (what === 'uci.confirm' || what === 'uci.rollback') {
        if (!armed) return { jsonrpc: '2.0', id, result: [5] };
        armed = false;
        reply.arrives = answersLost === 0;
      }
      if (what === 'file.exec') {
        const fault = checks.shift();
        if (typeof fault === 'number') return { jsonrpc: '2.0', id, result: [fault] };
        if (fault === null) return { jsonrpc: '2.0', id, result: [6] };
        return {
          jsonrpc: '2.0',
          id,
          result: [0, fault === undefined ? { code: 0 } : { code: 1, stderr: `Error: ${fault}` }],
        };
      }
      return { jsonrpc: '2.0', id, result: [0] };
    });
    return reply.arrives ? Promise.resolve(Response.json(replies)) : Promise.reject(new TypeError('fetch failed'));
  };
  return calls;
}

afterEach(() => {
  globalThis.fetch = realFetch;
});

const network = { op: 'set', config: 'network', section: 'lan', values: { ipaddr: '192.168.2.1' } } as const;
const firewall = { op: 'set', config: 'firewall', section: 'r', values: { name: 'x' } } as const;

test('verification outliving its login cannot confirm or discard a new login’s work', async (t) => {
  const original = getSessionId();
  t.after(() => {
    setSessionId(original);
  });
  for (const rejected of [false, true]) {
    setSessionId('first');
    const calls = fakeRpcd({});
    const rpcd = globalThis.fetch;
    const sessions = new Set<string>();
    globalThis.fetch = (input, init) => {
      const body: unknown = JSON.parse(typeof init?.body === 'string' ? init.body : 'null');
      for (const item of z.array(request).parse(body)) sessions.add(item.params[0]);
      return rpcd(input, init);
    };
    await assert.rejects(
      applyVerified([firewall], () => {
        setSessionId('second');
        return rejected ? Promise.reject(new Error('network gone')) : Promise.resolve();
      }),
      rejected ? /network gone/ : SessionExpiredError,
    );
    assert.deepEqual([...sessions], ['first']);
    assert.ok(!calls.includes('uci.confirm'));
    assert.ok(calls.includes('uci.rollback'));
  }
});

test('after an undo, discard the edits rpcd staged again in every affected config', async () => {
  const calls = fakeRpcd({ checks: [undefined, 'invalid rule'] });
  await assert.rejects(applyChanges([network, firewall, network]), FirewallRejectedError);
  assert.deepEqual(calls.slice(calls.indexOf('uci.rollback')), ['uci.rollback', 'uci.revert', 'uci.revert']);
  assert.ok(!calls.includes('uci.confirm'));
});

test('a change outside the firewall applies unchecked', async () => {
  const calls = fakeRpcd({});
  assert.deepEqual(await applyChanges([network]), { nothingChanged: false });
  assert.ok(calls.includes('uci.apply {"rollback":false}'), calls.join('\n'));
  assert.ok(!calls.includes('file.exec'));
  assert.ok(!calls.includes('uci.confirm'));
});

test('a firewall change applies with rollback, is checked again, and kept', async () => {
  const calls = fakeRpcd({ checks: [undefined, undefined] });
  assert.deepEqual(await applyChanges([firewall]), { nothingChanged: false });
  const apply = calls.indexOf('uci.apply {"rollback":true,"timeout":60,"discard":true}');
  assert.ok(apply > 0, calls.join('\n'));
  assert.equal(calls.filter((c) => c === 'file.exec').length, 2);
  assert.ok(calls.lastIndexOf('file.exec') > apply);
  assert.equal(calls.at(-1), 'uci.confirm');
});

test('a firewall change nft won’t load is rolled back and rejected', async () => {
  const calls = fakeRpcd({ checks: [undefined, 'log prefix is too long'] });
  await assert.rejects(applyChanges([firewall]), (err: unknown) => {
    assert.ok(err instanceof FirewallRejectedError);
    assert.equal(err.fault, 'log prefix is too long');
    assert.equal(err.message, 'The firewall couldn’t load this (log prefix is too long), so it was undone.');
    return true;
  });
  assert.deepEqual(calls.slice(-2), ['uci.rollback', 'uci.revert']);
  assert.equal(calls.filter((c) => c === 'file.exec').length, 2);
  assert.ok(!calls.includes('uci.confirm'));
});

const missingLink = "No such file or directory; did you mean flowtable 'ft' in table inet 'fw4'?";
const missingTable =
  'Could not process rule: No such file or directory\ndelete flowtable inet fw4 ft\n                          ^^';

test('a link disappearing during fw4 check gets a fresh check, never an extra write or unchecked apply', async () => {
  for (const checks of [
    [missingLink, undefined, undefined],
    [undefined, missingLink, undefined],
    [missingTable, undefined, undefined],
    [undefined, missingTable, undefined],
  ]) {
    const calls = fakeRpcd({ checks });
    await applyChanges([network, firewall]);
    assert.equal(calls.filter((c) => c === 'file.exec').length, 3);
    assert.equal(calls.filter((c) => c === 'uci.set').length, 2);
    assert.deepEqual(
      calls.filter((c) => c.startsWith('uci.apply')),
      ['uci.apply {"rollback":true,"timeout":60,"discard":true}'],
    );
    assert.equal(calls.at(-1), 'uci.confirm');
    assert.ok(!calls.includes('uci.rollback'));
  }
});

test('only retry a missing rule on the exact flowtable delete, and only once', async () => {
  const unavailable = 'Could not process rule: No such file or directory';
  for (const [diagnostic, count] of [
    [missingTable, 3],
    [unavailable, 2],
    [unavailable + '\ndelete flowtable inet custom ft', 2],
    [unavailable + '\ndelete chain inet fw4 filter\ndelete flowtable inet fw4 ft', 2],
  ] as const) {
    const calls = fakeRpcd({ checks: [undefined, diagnostic, diagnostic] });
    await assert.rejects(applyChanges([firewall]), (e) => e instanceof FirewallRejectedError && e.fault === unavailable);
    assert.equal(calls.filter((c) => c === 'file.exec').length, count, diagnostic);
    assert.deepEqual(calls.slice(-2), ['uci.rollback', 'uci.revert']);
  }
});

test('a missing flowtable link still rolls back if the second check fails or cannot run', async () => {
  for (const next of [missingLink, 'invalid rule', null]) {
    const calls = fakeRpcd({ checks: [undefined, missingLink, next] });
    await assert.rejects(
      applyChanges([firewall]),
      (err) => err instanceof FirewallRejectedError && err.fault === (next ?? missingLink),
    );
    assert.equal(calls.filter((c) => c === 'file.exec').length, 3);
    assert.deepEqual(calls.slice(-2), ['uci.rollback', 'uci.revert']);
    assert.ok(!calls.includes('uci.confirm'));
  }
});

test('nothing staged: nothing changed', async () => {
  fakeRpcd({ nothingStaged: true });
  assert.deepEqual(await applyChanges([network]), { nothingChanged: true });
});

test('a firewall that already fails its check is applied unchecked', async () => {
  const calls = fakeRpcd({ checks: ['already broken'] });
  assert.deepEqual(await applyChanges([firewall]), { nothingChanged: false });
  assert.ok(calls.includes('uci.apply {"rollback":false}'), calls.join('\n'));
  assert.equal(calls.filter((c) => c === 'file.exec').length, 1);
});

/** Waits end at once, and the clock moves on by as much. */
function skipWaits(t: TestContext): () => number {
  let now = 0;
  t.mock.method(performance, 'now', () => now);
  t.mock.method(globalThis, 'setTimeout', (then: () => void, ms: number) => {
    now += ms;
    queueMicrotask(then);
  });
  return () => now;
}

test('a save that moves the network this page comes through is checked and kept once the router answers again', async (t) => {
  skipWaits(t);
  const calls = fakeRpcd({ checks: [undefined, undefined], lost: 3 });
  assert.deepEqual(await applyChanges([firewall]), { nothingChanged: false });
  assert.equal(calls.filter((c) => c === 'lost').length, 3);
  assert.equal(calls.filter((c) => c === 'file.exec').length, 2);
  assert.equal(calls.at(-1), 'uci.confirm');
  assert.ok(!calls.includes('uci.rollback'));
});

test('a firewall nft won’t load is still undone when the connection was lost at first', async (t) => {
  skipWaits(t);
  const calls = fakeRpcd({ checks: [undefined, 'invalid rule'], lost: 2 });
  await assert.rejects(applyChanges([firewall]), FirewallRejectedError);
  assert.deepEqual(calls.slice(-2), ['uci.rollback', 'uci.revert']);
  assert.ok(!calls.includes('uci.confirm'));
});

test('a confirmation that arrived, with only its answer lost, is a save that was kept', async (t) => {
  skipWaits(t);
  const calls = fakeRpcd({ checks: [undefined, undefined], answersLost: 1 });
  assert.deepEqual(await applyChanges([firewall]), { nothingChanged: false });
  assert.equal(calls.filter((c) => c === 'uci.confirm').length, 2);
});

test('an undo whose answer was lost still reports the firewall error after the retry', async (t) => {
  skipWaits(t);
  const calls = fakeRpcd({ checks: [undefined, 'invalid rule'], answersLost: 1 });
  await assert.rejects(applyChanges([firewall]), FirewallRejectedError);
  assert.equal(calls.filter((c) => c === 'uci.rollback').length, 2);
  assert.ok(!calls.includes('uci.confirm'));
});

test('a check available before the apply must still run afterwards', async () => {
  const calls = fakeRpcd({ checks: [undefined, UbusStatus.methodNotFound] });
  await assert.rejects(applyChanges([firewall]), UbusError);
  assert.deepEqual(calls.slice(-2), ['uci.rollback', 'uci.revert']);
  assert.ok(!calls.includes('uci.confirm'));
});

test('a legacy router without a firewall check still accepts a save', async () => {
  const calls = fakeRpcd({ checks: [UbusStatus.methodNotFound, UbusStatus.methodNotFound] });
  assert.deepEqual(await applyChanges([firewall]), { nothingChanged: false });
  assert.equal(calls.at(-1), 'uci.confirm');
});

test('a router that doesn’t come back is said before it undoes the save', async (t) => {
  const clock = skipWaits(t);
  const calls = fakeRpcd({ checks: [undefined], lost: Infinity });
  await assert.rejects(applyChanges([firewall]), UnreachableError);
  assert.ok(clock() >= 30_000 && clock() < 60_000, `gave up after ${String(clock())} ms`);
  assert.ok(!calls.includes('uci.confirm'));
});

test('a router returning only after the check deadline cannot confirm an unchecked firewall', async (t) => {
  skipWaits(t);
  const calls = fakeRpcd({ checks: [undefined, 'invalid rule'], lost: 46 });
  await assert.rejects(applyChanges([firewall]), UnreachableError);
  assert.ok(!calls.includes('uci.confirm'));
});

test('a firewall check that hangs is cancelled in time to try again and undo a bad save', async (t) => {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout'], now: 0 });
  t.mock.method(performance, 'now', () => Date.now());
  t.mock.method(AbortSignal, 'timeout', (ms: number) => {
    const controller = new AbortController();
    setTimeout(() => {
      controller.abort();
    }, ms);
    return controller.signal;
  });
  const calls = fakeRpcd({ checks: [undefined, 'invalid rule'], hanging: 1 });
  const result = assert.rejects(applyChanges([firewall]), FirewallRejectedError);
  await new Promise(setImmediate);
  assert.equal(calls.at(-1), 'hang');
  t.mock.timers.tick(10_000);
  await new Promise(setImmediate);
  t.mock.timers.tick(1000);
  await result;
  assert.equal(calls.filter((c) => c === 'hang').length, 1);
  assert.equal(performance.now(), 11_000);
  assert.deepEqual(calls.slice(-2), ['uci.rollback', 'uci.revert']);
  assert.ok(!calls.includes('uci.confirm'));
});

test('a failed RPC after a successful preflight never confirms the unchecked change', async () => {
  const calls = fakeRpcd({ checks: [undefined, null] });
  await assert.rejects(applyChanges([firewall]), UbusError);
  assert.deepEqual(calls.slice(-2), ['uci.rollback', 'uci.revert']);
  assert.ok(!calls.includes('uci.confirm'));
});
