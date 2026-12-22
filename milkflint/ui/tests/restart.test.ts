// Following the router through a restart (backup-reset/api.ts): when the page
// reloads, and when it doesn't.
import assert from 'node:assert/strict';
import { mock, test } from 'node:test';

const UP = { jsonrpc: '2.0', id: 0, result: [0, {}] };
const NEW = { jsonrpc: '2.0', id: 0, error: { code: -32002, message: 'Access denied' } };

/** Follows a router that answers `answers`, one a look (the last one from then on); undefined: it's off. */
async function follow(answers: unknown[], { here = true, looks = 6 } = {}) {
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
      (phase) => phases.push(phase),
      9000,
      undefined,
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
