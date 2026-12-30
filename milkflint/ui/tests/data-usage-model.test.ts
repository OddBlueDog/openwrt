// The Data usage page: which rows it shows, one device's when All devices links to it, and their totals.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { fakeRouter } from './fake-router.ts';
import { section } from './uci-fixture.ts';
import { UbusReplyError } from '@/lib/ubus';
import { getUsage, loadRouterIps, loadSettings, type UsageRow } from '../src/features/data-statistics/api.ts';
import { macFromPath, shownRows, toChanges, toForm, totals } from '../src/features/data-statistics/model.ts';

const row = (key: string, ip: string | undefined, rx: number, tx: number): UsageRow => ({ key, ip, conns: 1, rx, tx });
const rows = [
  row('aa:bb:cc:dd:ee:01', '192.168.1.10', 100, 10),
  row('AA:BB:CC:DD:EE:02', '192.168.1.11', 50, 5),
  row('aa:bb:cc:dd:ee:03', '192.168.1.1', 7, 7),
];
const router = new Set(['192.168.1.1']);

test('a MAC address in the path picks one device; anything else picks none', () => {
  assert.equal(macFromPath('AA:BB:CC:DD:EE:02'), 'aa:bb:cc:dd:ee:02');
  assert.equal(macFromPath('aa%3Abb%3Acc%3Add%3Aee%3A02'), 'aa:bb:cc:dd:ee:02');
  assert.equal(macFromPath(''), undefined);
  assert.equal(macFromPath('zones'), undefined);
  assert.equal(macFromPath('aa:bb:cc'), undefined);
});

test('by device: the router’s own traffic is left out, and one device when asked', () => {
  assert.deepEqual(
    shownRows(rows, 'devices', router, undefined).map((r) => r.key),
    ['aa:bb:cc:dd:ee:01', 'AA:BB:CC:DD:EE:02'],
  );
  assert.deepEqual(
    shownRows(rows, 'devices', router, 'aa:bb:cc:dd:ee:02').map((r) => r.key),
    ['AA:BB:CC:DD:EE:02'],
  );
  // before the router's addresses are known, nothing is left out
  assert.equal(shownRows(rows, 'devices', undefined, undefined).length, 3);
});

test('by application: every row, whatever device was asked for', () => {
  assert.equal(shownRows(rows, 'apps', router, 'aa:bb:cc:dd:ee:02').length, 3);
});

test('totals add up what is shown', () => {
  assert.deepEqual(totals(shownRows(rows, 'devices', router, undefined)), { rx: 150, tx: 15 });
  assert.deepEqual(totals([]), { rx: 0, tx: 0 });
});

test('the router’s own MACs, to hide from the history the way shownRows hides its rows', async () => {
  const { routerMacs } = await import('../src/features/data-statistics/model.ts');
  assert.deepEqual([...routerMacs(rows, router)], ['aa:bb:cc:dd:ee:03']);
  assert.deepEqual([...routerMacs(rows, undefined)], []);
});

test('counting preserves a custom LuCI interval until a day offered by the page is chosen', async (t) => {
  const r = fakeRouter({});
  t.after(r.restore);
  const missing = await loadSettings();
  assert.deepEqual(toForm(missing), { enabled: true, history: false, day: '1' });
  assert.equal(missing.toggle, false);
  assert.deepEqual(toChanges({ ...toForm(missing), day: '15' }, missing), []);
  for (const interval of ['0', '29', '01', '2026-01-01/30']) {
    r.configs['milkflint'] = [section('datastats', 'datastats', { enabled: '1', history: '0' })];
    r.configs['nlbwmon'] = [section('nlbwmon', 'cfg001', { database_interval: interval })];
    const data = await loadSettings();
    assert.equal(data.day, 'custom', interval);
    assert.deepEqual(toChanges(toForm(data), data), []);
    assert.deepEqual(toChanges({ ...toForm(data), history: true }, data), [
      { op: 'set', config: 'milkflint', section: 'datastats', values: { history: '1' } },
    ]);
    r.apply(toChanges({ ...toForm(data), day: '28', enabled: false }, data));
    const changed = await loadSettings();
    assert.deepEqual(toForm(changed), { enabled: false, history: false, day: '28' });
    assert.deepEqual(toChanges({ ...toForm(changed), day: 'custom' }, changed), []);
  }
});

test('broken percent escapes in a device link do not take down the page', () => {
  assert.equal(macFromPath('bad%'), undefined);
  assert.equal(macFromPath('%E0%A4'), undefined);
});

test('nlbwmon aggregates both families and MAC spellings and sorts by bytes in both directions', async (t) => {
  const mac = 'aa:bb:cc:dd:ee:ff';
  const r = fakeRouter({}, (method, params) => {
    if (method === 'network.interface.dump')
      return [
        0,
        { interface: [{ interface: 'wan6', proto: 'dhcpv6', up: true, 'ipv6-address': [{ address: '2001:db8::2', mask: 64 }] }] },
      ];
    assert.equal(method, 'milkflint.traffic.usage');
    assert.deepEqual(params, { period: '2026-10-01', group: 'mac' });
    return [
      0,
      {
        columns: ['ip', 'tx_bytes', 'mac', 'conns', 'rx_bytes'],
        data: [
          ['2001:db8::2', 0, 'aa:00:00:00:00:02', 2, 200],
          ['192.168.1.20', 100, mac.toUpperCase(), 4, 10],
          ['2001:db8::9', 100, mac, 3, 20],
          ['invalid', -1, mac, 'bad', null],
          [null, 50, 'bad', 3, 8000],
          [],
        ],
      },
    ];
  });
  t.after(r.restore);
  const actual = await getUsage('2026-10-01', 'mac');
  assert.deepEqual(actual, [
    { key: mac, ip: '192.168.1.20', conns: 7, rx: 30, tx: 200 },
    { key: 'aa:00:00:00:00:02', ip: '2001:db8::2', conns: 2, rx: 200, tx: 0 },
  ]);
  assert.deepEqual(totals(shownRows(actual, 'devices', await loadRouterIps(), undefined)), { rx: 30, tx: 200 });
});

test('nlbwmon groups unnamed applications, tolerates a missing counter, and rejects malformed tables', async (t) => {
  let table: unknown = {
    columns: ['layer7', 'rx_bytes'],
    data: [
      [null, 45],
      ['SSH', 70],
      ['', 50],
    ],
  };
  const r = fakeRouter({}, () => [0, table]);
  t.after(r.restore);
  assert.deepEqual(await getUsage('', 'layer7'), [
    { key: 'other', ip: undefined, conns: 0, rx: 95, tx: 0 },
    { key: 'SSH', ip: undefined, conns: 0, rx: 70, tx: 0 },
  ]);
  for (table of [
    { columns: [], data: [] },
    { columns: ['bad'], data: [['oops']] },
    { columns: ['mac'], data: [['aa:00:11:22:33:44']] },
  ]) {
    assert.deepEqual(await getUsage('', 'mac'), []);
  }
  table = { columns: ['mac'], data: [{}] };
  await assert.rejects(getUsage('', 'mac'), UbusReplyError);
});
