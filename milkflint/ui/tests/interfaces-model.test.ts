// Interfaces & devices: interfaces with netifd's state and the page that
// keeps each, the devices a MAC address or MTU can go on, and a device's
// settings saved in the device section LuCI and the other pages share.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  deviceChanges,
  deviceForm,
  deviceFormSchema,
  deviceRows,
  type InterfaceRow,
  interfaceRows,
  servesPage,
  stopUplinkWarning,
} from '../src/features/interfaces/model.ts';
import type { BuiltinPort, NetworkDevice, NetworkInterface } from '../src/lib/api/network.ts';
import { formErrors } from '../src/lib/form/errors.ts';
import { section } from './uci-fixture.ts';

const network = [
  section('interface', 'loopback', { device: 'lo', proto: 'static' }),
  section('device', 'cfg01', { name: 'br-lan', type: 'bridge', ports: ['lan1', 'lan2'] }),
  section('interface', 'lan', { device: 'br-lan', proto: 'static' }),
  section('interface', 'wan', { device: 'eth1', proto: 'dhcp' }),
  section('interface', 'guest', { device: 'br-guest', proto: 'static' }),
  section('interface', 'iot', { device: 'eth1.20', proto: 'dhcp', disabled: '1' }),
  section('interface', 'wg_out', { proto: 'wireguard' }),
  section('interface', 'dsl', { proto: 'pppoe' }),
  // set up in LuCI: lan2's MTU
  section('device', 'cfg02', { name: 'lan2', mtu: '9000' }),
];
const ports: BuiltinPort[] = [
  { role: 'lan', device: 'lan1' },
  { role: 'lan', device: 'lan2' },
  { role: 'wan', device: 'eth1' },
];
const live: NetworkInterface[] = [
  {
    interface: 'lan',
    up: true,
    uptime: 600,
    proto: 'static',
    l3_device: 'br-lan',
    'ipv4-address': [{ address: '192.168.1.1', mask: 24 }],
  },
  { interface: 'wan', up: false, pending: true, proto: 'dhcp' },
  { interface: 'guest', up: false, proto: 'static', errors: [{ code: 'NO_DEVICE' }] },
  { interface: 'wg_out', up: true, proto: 'wireguard' },
  // stopped by hand: pppd leaves USER_REQUEST behind
  { interface: 'dsl', up: false, proto: 'pppoe', errors: [{ code: 'USER_REQUEST' }] },
];
const milkflint = [section('vpn_tunnel', 'wg_out', { label: 'Mullvad' })];

test('interfaces in file order, each with its state, keeper and what the pages call it', () => {
  const rows = interfaceRows(network, milkflint, live);
  assert.deepEqual(
    rows.map((r) => [r.name, r.state, r.keeper?.page, r.label]),
    [
      ['loopback', 'down', undefined, 'The router itself'],
      ['lan', 'up', 'lan', 'Home network'],
      ['wan', 'starting', 'internet', 'Internet'],
      ['guest', 'down', 'wifi-guest', 'Guests'],
      ['iot', 'disabled', undefined, undefined],
      ['wg_out', 'up', 'vpn-client', 'Mullvad'],
      ['dsl', 'down', undefined, undefined],
    ],
  );
  const row = (name: string): InterfaceRow | undefined => rows.find((r) => r.name === name);
  assert.deepEqual(row('lan')?.addresses, ['192.168.1.1/24']);
  assert.deepEqual(row('guest')?.errors, ['NO_DEVICE']);
  // a stop isn't something gone wrong
  assert.deepEqual(row('dsl')?.errors, []);
  // no state at all until netifd's status has come
  assert.equal(interfaceRows(network, [], undefined)[1]?.state, undefined);
});

test('stopping an interface loses this page when the page came in at one of its addresses', () => {
  const lan = interfaceRows(network, [], live).find((r) => r.name === 'lan');
  assert.ok(lan);
  assert.equal(servesPage(lan, '192.168.1.1'), true);
  assert.equal(servesPage(lan, '192.168.8.1'), false);
  // opened by name (router.lan) or at an IPv6 address: it can't be told
  assert.equal(servesPage(lan, undefined), undefined);
});

test('devices: the board’s ports, bridges and VLANs, not the switch’s own port or Wi-Fi', () => {
  const devices: Record<string, NetworkDevice> = {
    eth0: { devtype: 'ethernet', up: true, mtu: 1504 },
    eth1: { devtype: 'ethernet', up: true, carrier: true, speed: '1000F', macaddr: '02:00:00:00:00:02' },
    lan1: { devtype: 'dsa', up: true },
    lan2: { devtype: 'dsa', up: true },
    'br-lan': { devtype: 'bridge', up: true },
    'br-guest': { devtype: 'bridge', up: true, 'bridge-members': ['phy1-ap1'] },
    'eth1.20': { devtype: 'vlan', up: true },
    'phy1-ap1': { up: true },
  };
  const rows = deviceRows(network, ports, devices);
  assert.deepEqual(
    rows.map((r) => [r.name, r.kind, r.internet]),
    [
      ['lan1', 'LAN 1', false],
      ['lan2', 'LAN 2', false],
      ['eth1', 'WAN', true],
      ['br-lan', 'Bridge', false],
      ['br-guest', 'Bridge', false],
      ['eth1.20', 'VLAN', false],
    ],
  );
  assert.equal(rows.find((r) => r.name === 'lan2')?.mtu, '9000');
  assert.deepEqual(rows.find((r) => r.name === 'br-guest')?.ports, ['phy1-ap1']);
  // a board that names no ports: every Ethernet device
  assert.ok(deviceRows([], [], devices).some((r) => r.name === 'eth0'));
});

test('the internet comes in on a port whose VLAN it runs on, too', () => {
  const vlan = [...network, section('interface', 'mfwan_lan1', { device: 'lan1.35', proto: 'dhcp' })];
  const rows = deviceRows(vlan, ports, { 'lan1.35': { devtype: 'vlan' }, 'eth1.20': { devtype: 'vlan' } });
  assert.deepEqual(
    rows.filter((r) => r.internet).map((r) => r.name),
    ['lan1', 'eth1', 'lan1.35'],
  );
});

test('a device’s MAC address goes in a section of its own, as LuCI adds one', () => {
  const lan1 = deviceRows(network, ports, {}).find((r) => r.name === 'lan1');
  assert.ok(lan1);
  assert.deepEqual(deviceChanges(lan1, { macaddr: '02:1A:2B:3C:4D:5E', mtu: '' }, network), [
    { op: 'add', config: 'network', type: 'device', values: { name: 'lan1', macaddr: '02:1A:2B:3C:4D:5E' } },
  ]);
  // nothing set: nothing to add
  assert.deepEqual(deviceChanges(lan1, deviceForm(lan1), network), []);
});

test('a device section shared with the other pages keeps their options; one left with only its name goes', () => {
  const rows = deviceRows(network, ports, {});
  const bridge = rows.find((r) => r.name === 'br-lan');
  assert.ok(bridge);
  assert.deepEqual(deviceChanges(bridge, { macaddr: '', mtu: '1492' }, network), [
    { op: 'set', config: 'network', section: 'cfg01', values: { mtu: '1492' } },
  ]);
  const lan2 = rows.find((r) => r.name === 'lan2');
  assert.ok(lan2);
  assert.deepEqual(deviceChanges(lan2, { macaddr: '', mtu: '' }, network), [
    { op: 'delete', config: 'network', section: 'cfg02' },
  ]);
  // unchanged: left as it is, not deleted
  assert.deepEqual(deviceChanges(lan2, deviceForm(lan2), network), []);
});

test('a device’s MAC address must be one it can have, its MTU in LuCI’s range', () => {
  assert.deepEqual(formErrors(deviceFormSchema, { macaddr: '02:1a:2b:3c:4d:5e', mtu: '1500' }), {});
  assert.deepEqual(formErrors(deviceFormSchema, { macaddr: '', mtu: '' }), {});
  for (const macaddr of ['01:00:5e:00:00:01', '00:00:00:00:00:00', '02-1a-2b-3c-4d-5e', '02:1a:2b:3c:4d']) {
    assert.deepEqual(Object.keys(formErrors(deviceFormSchema, { macaddr, mtu: '' })), ['macaddr'], macaddr);
  }
  for (const mtu of ['575', '9201', '1500.5', '01500', '0576']) {
    assert.deepEqual(Object.keys(formErrors(deviceFormSchema, { macaddr: '', mtu })), ['mtu'], mtu);
  }
});

test('deviceRows marks parent port as internet for custom-named 802.1q VLANs and LuCI wan2', () => {
  const customNet = [
    ...network,
    section('device', 'isp2_vlan', { type: '8021q', ifname: 'lan2', vid: '35', name: 'isp2_v35' }),
    section('interface', 'wan2', { device: 'isp2_v35', proto: 'dhcp' }),
  ];
  const firewall = [section('zone', 'wan_z', { name: 'wan', network: ['wan', 'wan2'] })];
  const rows = deviceRows(customNet, ports, { isp2_v35: { devtype: 'vlan' } }, firewall);
  assert.deepEqual(
    rows.filter((r) => r.internet).map((r) => r.name),
    ['lan2', 'eth1', 'isp2_v35'],
  );
});

test('stopUplinkWarning distinguishes last online uplink from Multi-WAN failover', () => {
  const firewall = [section('zone', 'wan_z', { name: 'wan', network: ['wan', 'wan6', 'mfwan_lan1'] })];
  const bothUp = [
    { name: 'wan', state: 'up' as const, proto: 'dhcp' },
    { name: 'mfwan_lan1', state: 'up' as const, proto: 'dhcp' },
    { name: 'wan6', state: 'up' as const, proto: 'dhcpv6' },
    { name: 'lan', state: 'up' as const, proto: 'static' },
  ];
  assert.equal(stopUplinkWarning('wan', bothUp, firewall), 'failover-v4');
  assert.equal(stopUplinkWarning('mfwan_lan1', bothUp, firewall), 'failover-v4');
  assert.equal(stopUplinkWarning('wan6', bothUp, firewall), 'no-ipv6');
  assert.equal(stopUplinkWarning('lan', bothUp, firewall), 'none');

  const onlyLan1Up = [
    { name: 'wan', state: 'down' as const, proto: 'dhcp' },
    { name: 'mfwan_lan1', state: 'up' as const, proto: 'dhcp' },
  ];
  assert.equal(stopUplinkWarning('mfwan_lan1', onlyLan1Up, firewall), 'no-internet');
});

test('stopUplinkWarning: a modem’s own address or a VPN client left up is not other internet', () => {
  const firewall = [section('zone', 'wan_z', { name: 'wan', network: ['wan', 'wan6', 'modem', 'wg0', 'wan2'] })];
  const up = (name: string, proto: string, route?: NetworkInterface['route']): NetworkInterface => ({
    interface: name,
    up: true,
    proto,
    route,
  });
  const v4 = [{ target: '0.0.0.0', mask: 0, nexthop: '203.0.113.1' }];
  const wan = up('wan', 'dhcp', v4);
  const modem = up('modem', 'static', []);
  const wg0 = up('wg0', 'wireguard', v4);
  const stop = (name: string, ifaces: NetworkInterface[]) => {
    const net = ifaces.map((i) => section('interface', i.interface, { proto: i.proto }));
    return stopUplinkWarning(name, interfaceRows(net, [], ifaces), firewall, [], ifaces);
  };
  assert.equal(stop('wan', [wan, modem, wg0]), 'no-internet');
  assert.equal(stop('modem', [wan, modem, wg0]), 'none');
  assert.equal(stop('wg0', [wan, modem, wg0]), 'none');
  // a second line of any kind still is
  assert.equal(stop('wan', [wan, modem, up('wan2', 'pppoe', v4)]), 'failover-v4');
  assert.equal(stop('wan2', [wan, up('wan2', 'dhcp', v4)]), 'failover-v4');
  const v6 = [{ target: '::', mask: 0, nexthop: 'fe80::1' }];
  assert.equal(stop('wan6', [wan, up('wan6', 'dhcpv6', v6), up('wan2', 'dhcpv6', v6)]), 'failover-v6');
  assert.equal(stop('wan6', [wan, up('wan6', 'dhcpv6', v6), up('wan2', 'dhcp', v4)]), 'no-ipv6');
});
