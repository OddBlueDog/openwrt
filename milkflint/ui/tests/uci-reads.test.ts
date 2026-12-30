import assert from 'node:assert/strict';
import { test } from 'node:test';
import { loadLimits } from '@/features/clients/api';
import { loadDdns } from '@/features/ddns/api';
import { loadDeviceControl } from '@/features/device-control/api';
import { loadDns } from '@/features/dns/api';
import { loadFirewall } from '@/features/firewall/api';
import { loadInternetData } from '@/features/internet/api';
import { loadServer } from '@/features/remote-access/api';
import { sqmSources } from '@/features/sqm/api';
import { loadTuning, loadWed } from '@/features/tuning/api';
import { loadVlans } from '@/features/vlans/api';
import { loadClient } from '@/features/vpn-client/api';
import { UbusError, UbusReplyError, UbusStatus } from '@/lib/ubus';
import { fakeRouter } from './fake-router.ts';
import { section } from './uci-fixture.ts';

const base = {
  network: [section('interface', 'wan', { proto: 'dhcp', device: 'eth1' })],
  wireless: [],
  dhcp: [section('dnsmasq', 'resolver')],
  firewall: [section('zone', 'outside', { name: 'wan', network: ['wan'] })],
};

test('absent optional packages still allow the installed settings pages to open', async (t) => {
  const router = fakeRouter(base);
  t.after(router.restore);
  assert.equal((await loadTuning()).extraPasswords, false);
  assert.deepEqual((await loadWed()).sqm, []);
  assert.equal((await sqmSources()).sqm, undefined);
  assert.equal((await loadInternetData()).connections[0]?.iface, 'wan');
  assert.equal((await loadDns()).proxyInstalled, false);
  assert.equal((await loadVlans()).present.openvpn, undefined);
  assert.equal((await loadClient()).present.sqm, undefined);
  assert.equal((await loadLimits()).limits.size, 0);
  assert.deepEqual((await loadDeviceControl()).people, []);
  assert.deepEqual((await loadDdns()).entries, []);
  await loadServer();
});

test('Device control uses the same people and schedules as the firewall in one read', async (t) => {
  let reads = 0;
  const router = fakeRouter({ ...base, milkflint: [] }, (method, params) => {
    if (method === 'uci.get' && params['config'] === 'milkflint') reads++;
    return undefined;
  });
  t.after(router.restore);
  const data = await loadDeviceControl();
  assert.equal(reads, 1);
  assert.equal(data.milkflint, data.fw.milkflint);
});

test('Dynamic DNS and the uplink selector use a single copy of the service list', async (t) => {
  let reads = 0;
  const router = fakeRouter({ ...base, mwan3: [section('globals', 'globals')], ddns: [] }, (method, params) => {
    if (method === 'uci.get' && params['config'] === 'ddns') reads++;
    return undefined;
  });
  t.after(router.restore);
  await loadDdns();
  assert.equal(reads, 1);
});

test('a refused or malformed read cannot hide settings a change would affect', async (t) => {
  let unreadable = '';
  let malformed = false;
  const router = fakeRouter(base, (method, params) => {
    if (method !== 'uci.get' || params['config'] !== unreadable) return undefined;
    return malformed ? [0, { values: { broken: {} } }] : [UbusStatus.permissionDenied];
  });
  t.after(router.restore);
  for (const [load, configs] of [
    [loadTuning, ['milkflint', 'wireless', 'sqm', 'firewall']],
    [loadWed, ['milkflint', 'sqm', 'firewall']],
    [sqmSources, ['milkflint', 'mwan3', 'sqm']],
    [loadInternetData, ['firewall', 'sqm', 'mwan3']],
    [loadDns, ['milkflint', 'dnsproxy']],
    [loadVlans, ['milkflint', 'sqm', 'openvpn']],
    [loadClient, ['milkflint', 'dhcp', 'sqm', 'openvpn']],
    [loadServer, ['milkflint', 'ddns', 'openvpn']],
    [loadLimits, ['milkflint', 'sqm']],
    [loadFirewall, ['milkflint', 'dhcp', 'upnpd']],
    [loadDeviceControl, ['milkflint']],
    [loadDdns, ['ddns']],
  ] as const) {
    for (const config of configs) {
      unreadable = config;
      malformed = false;
      await assert.rejects(load(), UbusError, config);
      malformed = true;
      await assert.rejects(load(), UbusReplyError, config);
    }
  }
});
