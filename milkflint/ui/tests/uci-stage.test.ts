// Saving: what a page's save sends rpcd, against a fake /ubus. rpcd applies
// every change a session has staged, and a rollback stages again what it
// undid, so a save starts by dropping all of them.
import assert from 'node:assert/strict';
import { afterEach, test } from 'node:test';
import { z } from 'zod';
import { applyChanges, applyMove, stage } from '../src/lib/api/uci.ts';
import { UbusError, UbusStatus } from '../src/lib/ubus.ts';

const request = z.object({
  id: z.number(),
  params: z.tuple([z.string(), z.string(), z.string(), z.record(z.string(), z.unknown())]),
});
const realFetch = globalThis.fetch;

// rpcd as far as stage() sees it: `staged` is what this session has staged
function fakeRpcd(staged: Record<string, unknown[]>, fail?: string): string[] {
  const calls: string[] = [];
  globalThis.fetch = (_input, init) => {
    const body: unknown = JSON.parse(typeof init?.body === 'string' ? init.body : 'null');
    const replies = (Array.isArray(body) ? body : [body]).map((item) => {
      const { id, params } = request.parse(item);
      const [, object, method, args] = params;
      const name = `${object}.${method} ${JSON.stringify(args)}`;
      calls.push(name);
      if (name === fail) return { jsonrpc: '2.0', id, result: [UbusStatus.permissionDenied] };
      const result = object === 'uci' && method === 'changes' ? [0, { changes: staged }] : [0];
      return { jsonrpc: '2.0', id, result };
    });
    return Promise.resolve(Response.json(replies));
  };
  return calls;
}

afterEach(() => {
  globalThis.fetch = realFetch;
});

test('when the previous rollback cannot be found or cleared, no fresh settings are staged alongside it', async () => {
  for (const fail of ['uci.changes {}', 'uci.revert {"config":"firewall"}']) {
    const calls = fakeRpcd({ firewall: [['delete', 'old']] }, fail);
    await assert.rejects(stage([{ op: 'set', config: 'network', section: 'lan', values: { x: '1' } }]), UbusError);
    assert.ok(calls.includes(fail));
    assert.ok(!calls.some((c) => c.startsWith('uci.set')));
  }
});

test('a failure partway through a save clears the partial changes before the page can read them back', async () => {
  const calls = fakeRpcd({}, 'uci.delete {"config":"firewall","section":"old"}');
  await assert.rejects(
    stage([
      { op: 'set', config: 'network', section: 'lan', values: { x: '1' } },
      { op: 'delete', config: 'firewall', section: 'old' },
      { op: 'set', config: 'network', section: 'lan', values: { y: '2' } },
    ]),
    /uci.delete: permissionDenied/,
  );
  assert.equal(calls.filter((c) => c.startsWith('uci.set')).length, 1);
  assert.deepEqual(calls.slice(-2).sort(), ['uci.revert {"config":"firewall"}', 'uci.revert {"config":"network"}']);
});

test('when rpcd refuses the apply, ordinary saves and LAN moves clear their pending edits too', async () => {
  for (const save of [applyChanges, applyMove]) {
    const calls = fakeRpcd({}, 'uci.apply {"rollback":false}');
    await assert.rejects(
      save([
        { op: 'set', config: 'network', section: 'lan', values: { ipaddr: '192.168.2.1' } },
        { op: 'set', config: 'dhcp', section: 'lan', values: { start: '40' } },
      ]),
      /uci.apply: permissionDenied/,
    );
    assert.deepEqual(calls.slice(-2).sort(), ['uci.revert {"config":"dhcp"}', 'uci.revert {"config":"network"}']);
  }
});

test('a save drops what this session has staged for other configs too (a rolled-back change)', async () => {
  const calls = fakeRpcd({ firewall: [['set', 'r', 'log_prefix', 'x'.repeat(40)]] });
  await stage([{ op: 'set', config: 'network', section: 'lan', values: { ipaddr: '192.168.2.1' } }]);
  assert.deepEqual(calls.filter((c) => c.startsWith('uci.revert')).sort(), [
    'uci.revert {"config":"firewall"}',
    'uci.revert {"config":"network"}',
  ]);
  assert.equal(calls.at(-1), 'uci.set {"config":"network","section":"lan","values":{"ipaddr":"192.168.2.1"}}');
});

test('with nothing staged, it reverts only the configs it changes', async () => {
  const calls = fakeRpcd({});
  await stage([
    { op: 'set', config: 'dhcp', section: 'lan', values: { start: '100' } },
    { op: 'delete', config: 'firewall', section: 'old' },
  ]);
  assert.deepEqual(calls.filter((c) => c.startsWith('uci.revert')).sort(), [
    'uci.revert {"config":"dhcp"}',
    'uci.revert {"config":"firewall"}',
  ]);
  assert.deepEqual(calls.slice(-2), [
    'uci.set {"config":"dhcp","section":"lan","values":{"start":"100"}}',
    'uci.delete {"config":"firewall","section":"old"}',
  ]);
});

test('the reverts come before the first change', async () => {
  const calls = fakeRpcd({ wireless: [] });
  await stage([{ op: 'set', config: 'system', section: 'ntp', values: { enabled: '1' } }]);
  const firstChange = calls.findIndex((c) => !c.startsWith('uci.revert') && !c.startsWith('uci.changes'));
  const lastRevert = calls.findLastIndex((c) => c.startsWith('uci.revert'));
  assert.ok(lastRevert < firstChange, calls.join('\n'));
});
