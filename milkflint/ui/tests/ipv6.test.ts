import assert from 'node:assert/strict';
import { test } from 'node:test';
import { loadIpv6 } from '@/features/ipv6/api';
import { ipv6FormSchema, type Ipv6Form, toChanges } from '@/features/ipv6/model';
import { list, str } from '@/lib/api/uci';
import { fakeRouter } from './fake-router.ts';
import { section } from './uci-fixture.ts';

test('a local prefix must be a complete ULA network, or empty to remove it', () => {
  for (const ula of ['', 'fc00::/48', 'FD23:42:aa:1::/64', 'fd88:0:0:0:0:0:0:0/56']) {
    assert.ok(ipv6FormSchema.safeParse({ mode: 'native', addressing: 'both', ula }).success, ula);
  }
  for (const ula of [
    'fd12:::/48',
    'fd12::1::/56',
    'fd00:12345::/48',
    'fd00:abcd:/64',
    'fe80::/48',
    '2001:db8::/56',
    'fd00::/47',
    'fd00::/65',
  ]) {
    assert.ok(!ipv6FormSchema.safeParse({ mode: 'native', addressing: 'both', ula }).success, ula);
  }
});

test('IPv6 on a PPPoE session needs negotiation on the link as well as DHCPv6 on @wan', async (t) => {
  const r = fakeRouter({
    network: [
      section('interface', 'wan', { proto: 'pppoe', ipv6: '0', device: 'eth1.35' }),
      section('interface', 'wan6', { proto: 'dhcpv6', device: '@wan', disabled: '1', reqprefix: '56' }),
    ],
    dhcp: [],
    firewall: [],
  });
  t.after(r.restore);
  for (const mode of ['native', 'off', 'relay'] as const) {
    const data = await loadIpv6();
    r.apply(toChanges({ ...data.form, mode }, data));
    assert.equal(str(r.configs['network']?.[0], 'ipv6'), mode === 'off' ? '0' : '1');
    const read = await loadIpv6();
    assert.equal(read.form.mode, mode);
    assert.equal(str(read.wan6, 'reqprefix'), '56');
    assert.deepEqual(toChanges(read.form, read), []);
  }
});

test('first enable creates the WAN companion, zone membership and LAN prefix assignment. All address modes settle', async (t) => {
  const r = fakeRouter({
    network: [section('interface', 'lan', { proto: 'static' }), section('interface', 'wan', { proto: 'dhcp' })],
    firewall: [section('zone', 'outside', { name: 'wan', network: ['wan', 'wan2'] })],
    dhcp: [section('dhcp', 'pool', { interface: 'lan', start: '51' })],
  });
  t.after(r.restore);
  const find = (key: string, name: string) => r.configs[key]?.find((s) => s['.name'] === name);
  async function save(patch: Partial<Ipv6Form>) {
    const data = await loadIpv6();
    r.apply(toChanges({ ...data.form, ...patch }, data));
    const read = await loadIpv6();
    assert.deepEqual(toChanges(read.form, read), []);
    return read.form;
  }
  assert.equal((await loadIpv6()).form.mode, 'off');
  const ula = 'fd01:2345:6789::/48';
  for (const addressing of ['both', 'dhcpv6', 'slaac'] as const) {
    assert.deepEqual(await save({ mode: 'native', addressing, ula }), { mode: 'native', addressing, ula });
    const pool = find('dhcp', 'pool');
    assert.equal(str(pool, 'start'), '51');
    assert.equal(str(pool, 'ra'), 'server');
    assert.equal(str(pool, 'ra_slaac'), addressing === 'dhcpv6' ? '0' : '1');
    assert.equal(str(pool, 'dhcpv6'), addressing === 'slaac' ? 'disabled' : 'server');
    assert.deepEqual(list(pool, 'ra_flags'), addressing === 'slaac' ? ['none'] : ['managed-config', 'other-config']);
  }
  assert.equal(str(find('network', 'lan'), 'ip6assign'), '64');
  assert.equal(str(find('network', 'wan6'), 'device'), '@wan');
  assert.equal(str(find('network', 'wan6'), 'proto'), 'dhcpv6');
  assert.deepEqual(list(find('firewall', 'outside'), 'network'), ['wan', 'wan2', 'wan6']);
  assert.equal((await save({ mode: 'relay' })).mode, 'relay');
  assert.equal(str(find('dhcp', 'wan6'), 'master'), '1');
  for (const key of ['ra', 'ndp', 'dhcpv6']) for (const s of ['wan6', 'pool']) assert.equal(str(find('dhcp', s), key), 'relay');
  assert.equal((await save({ mode: 'off', ula: 'hidden edit' })).mode, 'off');
  assert.equal(str(find('network', 'wan6'), 'disabled'), '1');
  assert.equal(str(find('network', 'globals'), 'ula_prefix'), ula);
  assert.equal(str(find('dhcp', 'wan6'), 'master'), undefined);
  for (const key of ['ra', 'ndp', 'dhcpv6']) assert.equal(str(find('dhcp', 'pool'), key), 'disabled');
  assert.equal((await save({ mode: 'native', ula: '' })).ula, '');
  assert.equal(str(find('network', 'globals'), 'ula_prefix'), undefined);
});
