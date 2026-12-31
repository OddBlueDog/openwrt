// Following the router through a restart (backup-reset/api.ts): when the page
// reloads, and when it doesn't.
import assert from 'node:assert/strict';
import { mock, test } from 'node:test';
import { askToRestart, backupName, downloadBackup, factoryReset } from '@/features/backup-reset/api';
import { getSessionId, setSessionId, UbusError, UbusStatus } from '@/lib/ubus';
import { fakeRouter } from './fake-router.ts';

const UP = { jsonrpc: '2.0', id: 0, result: [0, {}] };
const NEW = { jsonrpc: '2.0', id: 0, error: { code: -32002, message: 'Access denied' } };

/** Follows a router that answers `answers`, one a look (the last one from then on); undefined: it's off. */
async function follow(answers: unknown[], { here = true, looks = 6, cancelOnBack = false } = {}) {
  const controller = new AbortController();
  const phases: string[] = [];
  let reloads = 0;
  mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const at = globalThis as unknown as { window: unknown };
  at.window = { setTimeout, location: { reload: () => (reloads += 1) } };
  mock.method(globalThis, 'fetch', () => {
    const answer = answers.length > 1 ? answers.shift() : answers[0];
    return answer === undefined ? Promise.reject(new TypeError('Failed to fetch')) : Promise.resolve(Response.json(answer));
  });
  let ended = false;
  try {
    const { waitForRouterAndReload } = await import('../src/features/backup-reset/api.ts');
    waitForRouterAndReload(
      (phase) => {
        phases.push(phase);
        if (phase === 'back' && cancelOnBack) controller.abort();
      },
      9000,
      controller.signal,
      () => here,
    ).catch(() => {
      ended = true;
    });
    for (let i = 0; i < looks; i++) {
      mock.timers.tick(2000);
      // the look itself: fetch, then its answer read
      for (let turn = 0; turn < 20; turn++) await new Promise((r) => setImmediate(r));
    }
  } finally {
    mock.timers.reset();
    mock.restoreAll();
  }
  return { phases, reloads, ended };
}

test('a router that restarted: offline, back, reloaded', async () => {
  assert.deepEqual(await follow([UP, undefined, undefined, NEW]), {
    phases: ['offline', 'back'],
    reloads: 1,
    ended: false,
  });
});

test('one missed answer isn’t a restart: the page is told it’s there after all', async () => {
  assert.deepEqual(await follow([undefined, UP], { looks: 3 }), { phases: ['offline', 'starting'], reloads: 0, ended: false });
});

test('a router that never went down: the page reloads to say so, unless the user has gone on to another', async () => {
  assert.deepEqual(await follow([UP]), { phases: ['back'], reloads: 1, ended: false });
  assert.deepEqual(await follow([UP], { here: false }), { phases: [], reloads: 0, ended: true });
});

test('a cancelled restart cannot reload after the last health check', async () => {
  assert.deepEqual(await follow([undefined, NEW], { cancelOnBack: true }), {
    phases: ['offline', 'back'],
    reloads: 0,
    ended: true,
  });
});

test('the backup posts the current login to cgi-io and keeps the exact archive bytes', async (t) => {
  const session = getSessionId();
  t.after(() => {
    setSessionId(session);
  });
  setSessionId('a+b&c');
  const file = new Uint8Array([0x1f, 0x8b, 8, 0, 255]);
  t.mock.method(globalThis, 'fetch', (url: string, init: RequestInit) => {
    assert.equal(url, '/cgi-bin/cgi-backup');
    assert.equal(init.method, 'POST');
    assert.ok(init.body instanceof URLSearchParams);
    assert.equal(init.body.toString(), 'sessionid=a%2Bb%26c');
    return Promise.resolve(new Response(file));
  });
  assert.deepEqual(new Uint8Array(await (await downloadBackup()).arrayBuffer()), file);
});

test('a backup is named after its router and the day it was made', () => {
  const day = new Date(2026, 0, 5, 0, 30);
  for (const [router, name] of [
    ['Upstairs', 'mf-Upstairs-backup-2026-01-05.tar.gz'],
    ['flint-2.home', 'mf-flint-2.home-backup-2026-01-05.tar.gz'],
    ['Büro', 'mf-Büro-backup-2026-01-05.tar.gz'],
    ['../my router: "1"', 'mf-my-router-1-backup-2026-01-05.tar.gz'],
    ['', 'mf-backup-2026-01-05.tar.gz'],
    ['..', 'mf-backup-2026-01-05.tar.gz'],
    [undefined, 'mf-backup-2026-01-05.tar.gz'],
    // a long one is cut by letters, and the end stays: a name has 255 bytes on most computers
    ['ü'.repeat(80), `mf-${'ü'.repeat(50)}-backup-2026-01-05.tar.gz`],
    ['𠮷'.repeat(80), `mf-${'𠮷'.repeat(50)}-backup-2026-01-05.tar.gz`],
    [`${'a'.repeat(49)}.b`, `mf-${'a'.repeat(49)}-backup-2026-01-05.tar.gz`],
  ] as const) {
    assert.equal(backupName(router, day), name);
    assert.ok(new TextEncoder().encode(name).length <= 255, name);
  }
});

test('a CGI error is never downloaded as a backup', async (t) => {
  t.mock.method(globalThis, 'fetch', () => Promise.resolve(new Response('denied', { status: 403 })));
  await assert.rejects(downloadBackup(), /403/);
});

test('an empty response or a login page with HTTP 200 is not a settings backup', async (t) => {
  const replies = [new Response(null), new Response('<html>Sign in</html>')];
  t.mock.method(globalThis, 'fetch', () => Promise.resolve(replies.shift()));
  await assert.rejects(downloadBackup(), /backup archive/);
  await assert.rejects(downloadBackup(), /backup archive/);
});

test('a refused factory reset propagates the ubus error and can be retried', async (t) => {
  let attempts = 0;
  const r = fakeRouter({}, (method, args) => {
    assert.equal(method, 'milkflint.maintenance.factory_reset');
    assert.deepEqual(args, {});
    return ++attempts === 1 ? [6] : [0, { scheduled: true }];
  });
  t.after(r.restore);
  await assert.rejects(factoryReset(), UbusError);
  await factoryReset();
  assert.equal(attempts, 2);
});

test('a router already going down is followed however its answer ends; only a refusal fails', async (t) => {
  let answer: (calls: { id: number }[]) => Promise<Response>;
  t.mock.method(globalThis, 'fetch', (_url: string, init: { body: string }) => answer(JSON.parse(init.body) as { id: number }[]));
  const status =
    (code: number) =>
    (calls: { id: number }[]): Promise<Response> =>
      Promise.resolve(Response.json(calls.map(({ id }) => ({ jsonrpc: '2.0', id, result: [code] }))));
  for (const what of ['restart', 'reset'] as const) {
    for (const [name, reply] of [
      ['no connection', () => Promise.reject(new TypeError('Failed to fetch'))],
      ['half a page', () => Promise.resolve(new Response('<html>'))],
      ['no reply to the call', () => Promise.resolve(Response.json([]))],
      ['timeout', status(UbusStatus.timeout)],
      ['unknown error', status(UbusStatus.unknownError)],
      ['connection failed', status(UbusStatus.connectionFailed)],
    ] as const) {
      answer = reply;
      await assert.doesNotReject(askToRestart(what), `${what}: ${name}`);
    }
    for (const code of ['permissionDenied', 'methodNotFound', 'notFound', 'invalidArgument', 'notSupported'] as const) {
      answer = status(UbusStatus[code]);
      await assert.rejects(askToRestart(what), UbusError, `${what}: ${code}`);
    }
  }
});
