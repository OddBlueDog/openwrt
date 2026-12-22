import assert from 'node:assert/strict';
import { test } from 'node:test';
import { maxBytes, planReservations, readReservations } from '@/features/clients/import';
import type { ReserveContext } from '@/features/clients/reservations';
import { lanFormSchema, toChanges, type LanForm } from '@/features/lan/model';
import { loadLan, loadTaken } from '@/features/lan/api';
import { fakeRouter } from './fake-router.ts';
import { applied, section } from './uci-fixture.ts';
import { list, str } from '@/lib/api/uci';
const mac = '02:01:02:03:04:05';
const entry = { mac, ip: '192.168.1.26', name: 'printer' };
const ctx: ReserveContext = {
  devices: [],
  hosts: [],
  unserved: [],
  networks: [
    { name: 'lan', ip: '192.168.1.1', prefix: 24, label: 'Home' },
    { name: 'guest', ip: '192.168.9.1', prefix: 24, label: 'Guest' },
  ],
};
test('Read host entries only, ignoring comments and unrelated UCI, or CSV and JSON', () => {
  const text = `config dhcp 'lan'
 option start '100'
config host 'old'
 list mac '${mac}'
 option ip "192.168.1.26" # comment
 option name printer
config dnsmasq
 option name 'ignored'`;
  assert.deepEqual(readReservations(text), [entry]);
  assert.deepEqual(readReservations('Name,IP,MAC\nprinter,192.168.1.26,' + mac), [entry]);
  assert.deepEqual(readReservations(JSON.stringify([entry])), [entry]);
  // a name some lists write for none
  const [none] = planReservations(readReservations(mac + ',192.168.1.26,-'), ctx, false).preview;
  assert.deepEqual([none?.action, none?.name], ['Add', '']);
  assert.throws(() => readReservations('[{'), /JSON/);
  assert.throws(() => readReservations('config dnsmasq'), /No reservations/);
});
test('One entry per network, exact repeats, malformed and conflicting addresses are skipped', () => {
  const other = { ...entry, mac: '02:11:22:33:44:55' };
  const input = [
    entry,
    entry,
    { ...entry, ip: '192.168.1.30' },
    other,
    { ...entry, ip: '192.168.9.18' },
    ...['192.168.1.1', '192.168.1.255', '10.0.0.1', '192.168.1.001'].map((ip) => ({ ...other, ip })),
    { ...other, mac: 'ff:ff:ff:ff:ff:ff' },
  ];
  const result = planReservations(input, ctx, false);
  assert.equal(result.count, 2);
  const selected = planReservations(input, ctx, false, new Set([0]));
  assert.equal(selected.count, 1);
  assert.equal(str(applied({ dhcp: [] }, selected.changes)['dhcp']?.[0], 'ip'), '192.168.9.18');
  const hosts = applied({ dhcp: [] }, result.changes)['dhcp'] ?? [];
  assert.deepEqual(
    hosts.map((h) => str(h, 'ip')),
    ['192.168.1.26', '192.168.9.18'],
  );
  assert.equal(planReservations(input, { ...ctx, hosts }, false).changes.length, 0);
});
test('Replace requires opt-in and retains LuCI metadata, shared devices and occupied addresses are left alone', () => {
  const hosts = [
    section('host', 'first', { mac, ip: '192.168.1.10', name: 'old', tag: 'camera', duid: 'abc' }),
    section('host', 'other', { mac: '02:01:02:03:04:12', ip: '192.168.1.44' }),
  ];
  assert.equal(planReservations([entry], { ...ctx, hosts }, false).count, 0);
  const plan = planReservations([entry], { ...ctx, hosts }, true);
  assert.deepEqual(applied({ dhcp: hosts }, plan.changes)['dhcp']?.[0], { ...hosts[0], ...entry });
  assert.equal(planReservations([{ ...entry, ip: '192.168.1.44' }], { ...ctx, hosts }, true).count, 0);
  assert.equal(
    planReservations([entry], { ...ctx, hosts: [section('host', 'many', { mac: [mac, '02:01:02:03:04:06'] })] }, true).count,
    0,
  );
});
test('Relay leaves the interface listening, disables the pool, and is reversible', () => {
  const f: LanForm = {
    ipaddr: '192.168.1.1',
    prefix: '24',
    start: '100',
    limit: '150',
    leasetime: '12h',
    dhcp: true,
    pool: 'pool',
    cidrStyle: true,
  };
  const relay = { ...f, dhcp: false, relay: true, target: '172.22.3.2' };
  assert.ok(!lanFormSchema.safeParse({ ...relay, target: f.ipaddr }).success);
  assert.ok(lanFormSchema.safeParse({ ...relay, start: 'invalid while off' }).success);
  const on = applied({ dhcp: [section('dhcp', 'pool', { interface: 'lan' })] }, toChanges(relay, f));
  assert.equal(str(on['dhcp']?.[0], 'ignore'), '0');
  assert.equal(str(on['dhcp']?.[0], 'dhcpv4'), 'disabled');
  assert.equal(str(on['dhcp']?.[1], 'local_addr'), f.ipaddr);
  const off = applied(on, toChanges(f, relay));
  assert.equal(str(off['dhcp']?.[0], 'dhcpv4'), 'server');
  assert.equal(off['dhcp']?.length, 1);
});

test('AP DHCP defaults are reversible, preserve manual DNS and cannot reserve the upstream router', () => {
  const off: LanForm = {
    ipaddr: '192.168.1.2',
    gateway: '192.168.1.1',
    prefix: '24',
    start: '100',
    limit: '100',
    leasetime: '12h',
    cidrStyle: false,
    pool: 'lan',
    dhcp: false,
    dhcpOptions: ['6,192.168.1.53'],
  };
  const on = { ...off, dhcp: true };
  const before = { dhcp: [section('dhcp', 'lan', { interface: 'lan', dhcp_option: ['6,192.168.1.53'] })] };
  const started = applied(before, toChanges(on, off));
  assert.deepEqual(started['dhcp']?.[0]?.['dhcp_option'], ['6,192.168.1.53', '3,192.168.1.1']);
  const stopped = applied(
    started,
    toChanges(off, { ...on, apServer: true, dhcpOptions: ['6,192.168.1.53', '3,192.168.1.1'], addedOptions: ['3,192.168.1.1'] }),
  );
  assert.deepEqual(stopped['dhcp']?.[0]?.['dhcp_option'], ['6,192.168.1.53']);
  assert.equal(str(stopped['dhcp'][0], 'mf_ap_options'), undefined);
  assert.equal(
    planReservations(
      [{ ...entry, ip: '192.168.1.1' }],
      { ...ctx, networks: [{ name: 'lan', label: 'Home', ip: '192.168.1.2', prefix: 24, gateway: '192.168.1.1' }] },
      false,
    ).count,
    0,
  );
  for (const target of ['192.168.1.0', '192.168.1.255', '192.168.1.2'])
    assert.equal(lanFormSchema.safeParse({ ...off, relay: true, target }).success, false);
});

test('import refuses binary backups, oversized files and too many rows before any changes', () => {
  assert.throws(() => readReservations('backup\0archive'), /extract/i);
  assert.throws(() => readReservations('a'.repeat(maxBytes + 1)), /1 MB/);
  assert.throws(() => readReservations(JSON.stringify(entry)), /array/);
  const csv = Array<string>(1000).fill('02:01:02:03:04:05,192.168.1.26,printer').join('\n');
  assert.equal(readReservations(csv).length, 1000);
  assert.throws(() => readReservations(csv + '\n' + mac), /1,000/);
});

test('a conflicting device name on two networks skips both rows until one is deselected', () => {
  const rows = [entry, { ...entry, ip: '192.168.9.42', name: 'other' }];
  const conflict = planReservations(rows, ctx, true);
  assert.equal(conflict.count, 0);
  assert.deepEqual(conflict.changes, []);
  assert.ok(conflict.preview.every((r) => r.action === 'Skip' && r.reason.includes('names')));
  const selected = planReservations(rows, ctx, true, new Set([1]));
  assert.equal(selected.count, 1);
  const added = applied({ dhcp: [] }, selected.changes)['dhcp']?.[0];
  assert.equal(str(added, 'name'), 'printer');
  assert.equal(str(added, 'ip'), entry.ip);
});

test('replace never overrides DHCP exclusions, live leases, or another device using an address', () => {
  const device = { mac: '02:11:22:33:44:55', name: 'laptop', online: true, now: entry.ip, leases: ['192.168.1.35'] };
  const hosts = [section('host', 'excluded', { mac: '02:01:02:03:04:09', ip: 'ignore' })];
  const result = planReservations(
    [entry, { ...entry, ip: device.leases[0] ?? '' }, { ...entry, mac: '02:01:02:03:04:09', ip: '192.168.1.99' }],
    { ...ctx, devices: [device], hosts },
    true,
  );
  assert.deepEqual(result.changes, []);
  assert.match(result.preview[0]?.reason ?? '', /laptop/);
  assert.match(result.preview[1]?.reason ?? '', /laptop/);
  assert.match(result.preview[2]?.reason ?? '', /excluded/);
});

test('with a LAN relay, import can still reserve addresses on a locally served guest network', () => {
  const rows = readReservations(
    'MAC;IP;Name\r\n02-01-02-03-04-05;192.168.1.26;printer\r\n02-01-02-03-04-05;192.168.9.11;printer',
  );
  const result = planReservations(rows, { ...ctx, lanDhcp: false }, true);
  assert.deepEqual(
    result.preview.map((r) => r.action),
    ['Skip', 'Add'],
  );
  const hosts = applied({ dhcp: [] }, result.changes)['dhcp'] ?? [];
  assert.equal(hosts.length, 1);
  assert.equal(str(hosts[0], 'ip'), '192.168.9.11');
  assert.deepEqual(list(hosts[0], 'mac'), [mac]);
});

test('AP server, relay and off round-trip through UCI while preserving edits made in LuCI', async (t) => {
  const network = [section('interface', 'lan', { proto: 'static', ipaddr: '192.168.1.2/24', gateway: '192.168.1.1' })];
  const r = fakeRouter({ network, dhcp: [] });
  t.after(r.restore);
  const off = await loadLan();
  assert.equal(off.pool, '');
  r.apply(toChanges({ ...off, dhcp: true }, off));
  const server = await loadLan();
  assert.equal(server.dhcp, true);
  assert.deepEqual(server.dhcpOptions, ['3,192.168.1.1', '6,192.168.1.1']);
  r.apply([
    { op: 'set', config: 'dhcp', section: 'lan', values: { dhcp_option: ['3,192.168.1.1', '6,192.168.1.53'], ra: 'disabled' } },
  ]);
  const edited = await loadLan();
  const relay = { ...edited, dhcp: false, relay: true, target: '10.1.1.1' };
  r.apply(toChanges(relay, edited));
  const loaded = await loadLan();
  assert.equal(loaded.relay, true);
  assert.equal(loaded.dhcp, false);
  assert.deepEqual(loaded.dhcpOptions, ['6,192.168.1.53']);
  assert.equal(loaded.apServer, false);
  r.apply(toChanges({ ...loaded, relay: false }, loaded));
  const stopped = await loadLan();
  assert.equal(stopped.relay, false);
  assert.equal(stopped.dhcp, false);
  assert.equal(r.configs['dhcp']?.length, 1);
  assert.equal(str(r.configs['dhcp'][0], 'ra'), 'disabled');
  assert.deepEqual(r.configs['network'], network);
});

test('moving a relay updates its local address and keeps secondary IPs and unrelated relays', async (t) => {
  const guest = section('relay', 'custom', { local_addr: '192.168.9.1', server_addr: '10.1.1.1' });
  const r = fakeRouter({
    network: [section('interface', 'lan', { proto: 'static', ipaddr: ['192.168.1.1/24', '10.0.0.1/24'] })],
    dhcp: [
      section('dhcp', 'pool', { interface: 'lan', dhcpv4: 'disabled' }),
      guest,
      section('relay', 'mf_lan_relay', { local_addr: '192.168.1.1', server_addr: '10.1.1.1' }),
    ],
  });
  t.after(r.restore);
  const f = await loadLan();
  assert.equal(f.customRelay, false);
  for (const target of ['10.0.0.1', '127.0.0.1', '224.0.0.1', '0.0.0.0'])
    assert.equal(lanFormSchema.safeParse({ ...f, target }).success, false);
  assert.equal(lanFormSchema.safeParse({ ...f, dhcp: true }).success, false);
  r.apply(toChanges({ ...f, ipaddr: '192.168.1.9', target: '10.1.1.2' }, f));
  assert.deepEqual(list(r.configs['network']?.[0], 'ipaddr'), ['192.168.1.9/24', '10.0.0.1/24']);
  assert.deepEqual(r.configs['dhcp']?.[1], guest);
  assert.equal(str(r.configs['dhcp'][2], 'local_addr'), '192.168.1.9');
  assert.equal((await loadLan()).target, '10.1.1.2');
});

test('custom LAN relays and ambiguous pools are read-only', async (t) => {
  const r = fakeRouter({ network: [section('interface', 'lan', { ipaddr: '192.168.1.1/24' })] });
  t.after(r.restore);
  for (const dhcp of [
    [section('relay', 'existing', { local_addr: '192.168.1.1' })],
    [section('dhcp', 'pool1', { interface: 'lan' }), section('dhcp', 'pool2', { interface: 'lan' })],
    [section('host', 'mf_lan_relay', { mac })],
    [section('dhcp', 'lan', { interface: 'guest' })],
  ]) {
    r.configs['dhcp'] = dhcp;
    const saved = await loadLan();
    assert.equal(saved.customRelay, true);
    assert.throws(() => toChanges({ ...saved, dhcp: true }, saved), /LuCI/);
  }
});

test('a pool can end before or begin after the main gateway, but cannot contain it', () => {
  const f = {
    ipaddr: '192.168.1.2',
    prefix: '24',
    gateway: '192.168.1.50',
    dhcp: true,
    start: '40',
    limit: '10',
    leasetime: '12h',
    cidrStyle: true,
  };
  assert.ok(lanFormSchema.safeParse(f).success);
  assert.equal(lanFormSchema.safeParse({ ...f, limit: '11' }).success, false);
  assert.equal(lanFormSchema.safeParse({ ...f, start: '50' }).success, false);
  assert.ok(lanFormSchema.safeParse({ ...f, start: '51' }).success);
});

test('automatic AP addressing shows the live lease and reserves neither a stale address nor its subnet', async (t) => {
  const interfaces = [
    { interface: 'lan', proto: 'dhcp', up: true, 'ipv4-address': [{ address: '192.168.16.9', mask: 23 }] },
    { interface: 'wan', proto: 'dhcp', up: true, 'ipv4-address': [{ address: '172.19.2.9', mask: 24 }] },
  ];
  const r = fakeRouter(
    { network: [section('interface', 'lan', { proto: 'dhcp', ipaddr: '10.0.0.1/24' })], dhcp: [] },
    (method) => (method === 'network.interface.dump' ? [0, { interface: interfaces }] : undefined),
  );
  t.after(r.restore);
  const lan = await loadLan();
  assert.equal(lan.automatic, true);
  assert.equal(lan.ipaddr, '192.168.16.9');
  assert.equal(lan.prefix, '23');
  assert.equal(lan.dhcp, false);
  assert.deepEqual(
    (await loadTaken()).map((x) => x.name),
    ['wan'],
  );
  interfaces.shift();
  assert.equal((await loadLan()).ipaddr, '');
});
