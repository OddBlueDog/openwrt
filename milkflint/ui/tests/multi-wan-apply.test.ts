// Use the same JSON-RPC batches and validation as the page. Only the
// router's replies and the delay between health polls are simulated.
import assert from 'node:assert/strict';
import { test, type TestContext } from 'node:test';
import { applyPlan, loadConfig } from '@/features/multi-wan/api';
import { changes, newLine, targets, type Plan } from '@/features/multi-wan/model';
import { UbusStatus } from '@/lib/ubus';
import { fakeRouter } from './fake-router.ts';
import { section } from './uci-fixture.ts';

const plan: Plan = {
  enabled: true,
  strategy: 'backup',
  links: [newLine('wan', 'ipv4'), newLine('mfwan_lan2', 'ipv4', 'lan2')],
  rules: [],
};

async function setup(t: TestContext, fail?: string) {
  const calls: string[] = [];
  const state = { enabled: true, installed: 1, firewall: 0, readyAfter: 0, polls: 0, ddnsRefused: false };
  const interfaces = Object.fromEntries(
    plan.links.map((l) => [
      l.name,
      {
        status: 'online',
        up: true,
        running: true,
        tracking: 'active',
        track_ip: targets(l).map((ip) => ({ ip, status: 'up' })),
      },
    ]),
  );
  const router = fakeRouter(
    {
      network: [
        section('interface', 'lan', { device: 'br-lan' }),
        section('device', 'br', { type: 'bridge', name: 'br-lan', ports: ['lan1', 'lan2'] }),
        section('interface', 'wan', { device: 'eth1', proto: 'dhcp' }),
      ],
      firewall: [section('zone', 'outside', { name: 'wan', network: ['wan'], masq: '1' })],
      mwan3: [section('globals', 'globals', { enabled: '0', mf_strategy: 'backup' })],
    },
    (method, args) => {
      if (method === 'uci.get' && args['config'] === 'ddns' && state.ddnsRefused) return [UbusStatus.permissionDenied];
      if (method === 'uci.get' || method === 'luci.getBuiltinEthernetPorts') return undefined;
      calls.push(method === 'uci.revert' ? method + ' ' + String(args['config']) : method);
      if (method === fail) return [UbusStatus.unknownError];
      switch (method) {
        case 'uci.changes':
          return [0, { changes: {} }];
        case 'uci.apply':
          assert.deepEqual(args, { rollback: true, timeout: 60, discard: true });
          return [0];
        case 'file.exec':
          assert.deepEqual(args, { command: '/sbin/fw4', params: ['check'] });
          return [0, { code: state.firewall, stderr: 'Error: invalid firewall' }];
        case 'rc.list':
          state.polls++;
          return [0, { mwan3: { enabled: state.enabled, running: state.enabled && state.polls > state.readyAfter } }];
        case 'mwan3.status':
          if (args['section'] === 'interfaces') return [0, { interfaces }];
          return [0, { installed: { ipv4: state.installed }, policies: { ipv4: {}, ipv6: {} } }];
        case 'uci.add':
        case 'uci.set':
        case 'uci.delete':
        case 'uci.order':
        case 'uci.confirm':
        case 'uci.rollback':
        case 'uci.revert':
          return [0];
        default:
          return undefined;
      }
    },
  );
  t.after(router.restore);
  t.mock.method(globalThis, 'setTimeout', (callback: () => void) => setImmediate(callback));
  const before = await loadConfig();
  assert.ok(before);
  return { state, calls, router, before, save: () => applyPlan(plan, before) };
}

const reverts = ['uci.revert firewall', 'uci.revert mwan3', 'uci.revert network'];
function assertRolledBack(calls: string[]) {
  assert.ok(calls.includes('uci.apply'));
  assert.equal(calls.filter((c) => c === 'uci.rollback').length, 1);
  // rpcd stages the rejected settings again on rollback. Clear them so
  // the next save (possibly from a different page) cannot reapply them.
  assert.deepEqual(calls.slice(calls.indexOf('uci.rollback') + 1).sort(), reverts);
}

test('an unchanged plan or a stale page sends no writes', async (t) => {
  const { router, before, calls, save } = await setup(t);
  await applyPlan({ ...plan, enabled: false, links: [] }, before);
  router.apply([{ op: 'set', config: 'firewall', section: 'outside', values: { network: ['wan', 'extra'] } }]);
  await assert.rejects(save, /changed/);
  assert.deepEqual(calls, []);
});

test('a missing package is detected on load and cannot be overwritten by an old draft', async (t) => {
  const { router, calls, save } = await setup(t);
  Reflect.deleteProperty(router.configs, 'mwan3');
  assert.equal(await loadConfig(), null);
  await assert.rejects(save, /changed/);
  assert.deepEqual(calls, []);
});

test('removing a port stops before any writes if its Dynamic DNS references cannot be checked', async (t) => {
  const { state, router, before, calls } = await setup(t);
  router.apply(changes(plan, before));
  const on = await loadConfig();
  assert.ok(on);
  state.ddnsRefused = true;
  const remove = { ...plan, enabled: false, links: plan.links.filter((link) => link.name === 'wan') };
  await assert.rejects(applyPlan(remove, on), /permissionDenied/);
  assert.deepEqual(calls, []);
});

test('a partial staging error clears all affected configs without rolling back another transaction', async (t) => {
  const { calls, save } = await setup(t, 'uci.add');
  await assert.rejects(save, /uci.add/);
  assert.equal(calls.includes('uci.apply'), false);
  assert.equal(calls.includes('uci.rollback'), false);
  assert.deepEqual(calls.slice(calls.indexOf('uci.add') + 1).sort(), reverts);
});

test('a port change waits for fw4, a running service and live rules before confirming once', async (t) => {
  const { state, calls, save } = await setup(t);
  state.readyAfter = 1;
  await save();
  assert.deepEqual(calls.slice(calls.indexOf('uci.apply')), [
    'uci.apply',
    'file.exec',
    'rc.list',
    'rc.list',
    'mwan3.status',
    'mwan3.status',
    'uci.confirm',
  ]);
});

test('firewall rejection rolls back the modem port, zone and routing plan immediately', async (t) => {
  const { state, calls, save } = await setup(t);
  state.firewall = 1;
  await assert.rejects(save, /invalid firewall/);
  assert.equal(state.polls, 0);
  assert.equal(calls.includes('uci.confirm'), false);
  assertRolledBack(calls);
});

test('a brief outage during each verification step retries the reads and confirmation, never the apply', async (t) => {
  const { save, calls } = await setup(t);
  const answer = globalThis.fetch;
  const drop = new Set(['file.exec', 'rc.list', 'mwan3.status', 'uci.confirm']);
  globalThis.fetch = (url, init) => {
    const body = JSON.parse(typeof init?.body === 'string' ? init.body : '[]') as { params: string[] }[];
    for (const { params } of body) {
      const method = params.slice(1, 3).join('.');
      if (drop.delete(method)) return Promise.reject(new TypeError('moving the modem port'));
    }
    return answer(url, init);
  };
  await save();
  assert.equal(drop.size, 0);
  assert.equal(calls.filter((c) => c === 'uci.apply').length, 1);
  assert.equal(calls.at(-1), 'uci.confirm');
  assert.ok(!calls.includes('uci.rollback'));
});

test('a health check returning after the rollback deadline cannot confirm the plan', async (t) => {
  const { save, calls } = await setup(t);
  let now = 0;
  t.mock.method(performance, 'now', () => now);
  const answer = globalThis.fetch;
  globalThis.fetch = (url, init) => {
    if (typeof init?.body === 'string' && init.body.includes('"mwan3","status"')) now = 61_000;
    return answer(url, init);
  };
  await assert.rejects(save);
  assert.ok(calls.includes('mwan3.status'));
  assert.ok(!calls.includes('uci.confirm'));
});

test('healthy trackers cannot confirm a missing firewall hook or default rule', async (t) => {
  const { state, calls, save } = await setup(t);
  state.installed = 0;
  await assert.rejects(save, /did not reach/);
  assert.ok(state.polls > 1);
  assert.equal(calls.includes('uci.confirm'), false);
  assertRolledBack(calls);
});

test('a failed confirmation rolls back even after a successful health check', async (t) => {
  const { calls, save } = await setup(t, 'uci.confirm');
  await assert.rejects(save, /uci.confirm/);
  assertRolledBack(calls);
});

test('disabling confirms a stopped service without requesting health from it', async (t) => {
  const { state, router, calls, before } = await setup(t);
  router.apply(changes(plan, before));
  const on = await loadConfig();
  assert.ok(on);
  state.enabled = false;
  await applyPlan({ ...plan, enabled: false }, on);
  assert.deepEqual(calls.slice(calls.indexOf('uci.apply')), ['uci.apply', 'file.exec', 'rc.list', 'uci.confirm']);
});

test('a failed UCI read is reported, so a permissions problem cannot look like an absent package', async (t) => {
  const r = fakeRouter({}, (method) => (method === 'uci.get' ? [UbusStatus.permissionDenied] : undefined));
  t.after(r.restore);
  await assert.rejects(loadConfig, /permissionDenied/);
});

test('a health RPC error after applying reverts the plan and does not confirm it', async (t) => {
  const { save, calls } = await setup(t, 'mwan3.status');
  await assert.rejects(save, /mwan3.status/);
  assert.ok(!calls.includes('uci.confirm'));
  assertRolledBack(calls);
});
