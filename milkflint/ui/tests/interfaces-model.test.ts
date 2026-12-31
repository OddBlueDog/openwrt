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
  losesLink,
  servesPage,
  speedChoices,
  stopUplinkWarning,
} from '../src/features/interfaces/model.ts';
import type { BuiltinPort, NetworkDevice, NetworkInterface } from '../src/lib/api/network.ts';
import { formErrors } from '../src/lib/form/errors.ts';
import { applied, section } from './uci-fixture.ts';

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
  assert.deepEqual(deviceChanges(lan1, { macaddr: '02:1A:2B:3C:4D:5E', mtu: '', speed: '' }, network), [
    { op: 'add', config: 'network', type: 'device', values: { name: 'lan1', macaddr: '02:1A:2B:3C:4D:5E' } },
  ]);
  // nothing set: nothing to add
  assert.deepEqual(deviceChanges(lan1, deviceForm(lan1), network), []);
});

test('a device section shared with the other pages keeps their options; one left with only its name goes', () => {
  const rows = deviceRows(network, ports, {});
  const bridge = rows.find((r) => r.name === 'br-lan');
  assert.ok(bridge);
  assert.deepEqual(deviceChanges(bridge, { macaddr: '', mtu: '1492', speed: '' }, network), [
    { op: 'set', config: 'network', section: 'cfg01', values: { mtu: '1492' } },
  ]);
  const lan2 = rows.find((r) => r.name === 'lan2');
  assert.ok(lan2);
  assert.deepEqual(deviceChanges(lan2, { macaddr: '', mtu: '', speed: '' }, network), [
    { op: 'delete', config: 'network', section: 'cfg02' },
  ]);
  // unchanged: left as it is, not deleted
  assert.deepEqual(deviceChanges(lan2, deviceForm(lan2), network), []);
});

// the Flint 2's 2.5G ports, as netifd reports them
const modes = ['10baseT-H', '10baseT-F', '100baseT-H', '100baseT-F', '1000baseT-F', '2500baseT-F'];
const port = (over: Partial<NetworkDevice> = {}): NetworkDevice => ({ devtype: 'dsa', 'link-supported': modes, ...over });

test('a port can be set to its slower speeds; what isn’t a port, and one with a single speed, to none', () => {
  // with a section of their own, as LuCI makes one
  const made = ['mac0', 'usb0', 'later'].map((name) => section('device', name, { name }));
  const rows = deviceRows([...network, ...made], ports, {
    lan1: port(),
    lan2: port({ 'link-supported': modes.slice(0, 5) }),
    eth1: { devtype: 'ethernet', 'link-supported': ['2500baseT-F'] },
    'br-lan': { devtype: 'bridge', 'link-supported': [] },
    'eth1.20': port({ devtype: 'vlan' }),
    mac0: port({ devtype: 'macvlan' }),
    usb0: port({ devtype: 'ethernet' }),
  });
  assert.deepEqual(
    rows.map((r) => [r.name, r.speeds]),
    [
      ['lan1', [1000, 100]],
      ['lan2', [100]],
      ['eth1', []],
      ['br-lan', []],
      ['mac0', []],
      ['usb0', [1000, 100]],
      ['later', []],
      ['eth1.20', []],
    ],
  );
});

test('a port’s speed goes in its section, and out of it again', () => {
  const lan1 = deviceRows(network, ports, { lan1: port() }).find((r) => r.name === 'lan1');
  assert.ok(lan1);
  assert.deepEqual(deviceChanges(lan1, { ...deviceForm(lan1), speed: '1000' }, network), [
    { op: 'add', config: 'network', type: 'device', values: { name: 'lan1', speed: '1000' } },
  ]);
  const set = [...network, section('device', 'cfg03', { name: 'lan1', speed: '1000' })];
  const now = deviceRows(set, ports, { lan1: port() }).find((r) => r.name === 'lan1');
  assert.ok(now);
  assert.equal(now.speed, '1000');
  assert.deepEqual(deviceChanges(now, { ...deviceForm(now), speed: '' }, set), [
    { op: 'delete', config: 'network', section: 'cfg03' },
  ]);
  assert.deepEqual(deviceChanges(now, { ...deviceForm(now), speed: '100' }, set), [
    { op: 'set', config: 'network', section: 'cfg03', values: { speed: '100' } },
  ]);
});

test('a port fixed by hand to a speed or half duplex agrees on one again, once its speed is changed here', () => {
  const set = [...network, section('device', 'cfg03', { name: 'lan1', speed: '100', duplex: '0', autoneg: '0' })];
  const lan1 = deviceRows(set, ports, { lan1: port() }).find((r) => r.name === 'lan1');
  assert.ok(lan1);
  assert.deepEqual(deviceChanges(lan1, { ...deviceForm(lan1), speed: '' }, set), [
    { op: 'set', config: 'network', section: 'cfg03', values: { autoneg: '1' } },
    { op: 'unset', config: 'network', section: 'cfg03', options: ['speed', 'duplex'] },
  ]);
  // another setting leaves them be
  assert.deepEqual(deviceChanges(lan1, { ...deviceForm(lan1), mtu: '1492' }, set), [
    { op: 'set', config: 'network', section: 'cfg03', values: { mtu: '1492' } },
  ]);
});

test('a speed the plugged-in device can’t do would lose its link; one that said nothing isn’t judged', () => {
  const at = (over: Partial<NetworkDevice>) => {
    const row = deviceRows(network, ports, { lan1: port(over) }).find((r) => r.name === 'lan1');
    assert.ok(row);
    return row;
  };
  const slow = at({ carrier: true, 'link-partner-advertising': ['10baseT-F', '100baseT-H', '100baseT-F'] });
  assert.equal(losesLink(slow, '1000'), true);
  assert.equal(losesLink(slow, '100'), false);
  assert.equal(losesLink(slow, ''), false);
  assert.equal(losesLink(at({ carrier: true, 'link-partner-advertising': [] }), '1000'), false);
  assert.equal(losesLink(at({ carrier: false, 'link-partner-advertising': ['100baseT-F'] }), '1000'), false);
});

test('at a speed the port keeps half duplex: the link is lost only when neither duplex is in common', () => {
  const both = ['100baseT-H', '100baseT-F', '1000baseT-F'];
  const loses = (
    ours: string[] | undefined,
    theirs: string[] | undefined,
    speed = '100',
    over: Partial<NetworkDevice> = { carrier: true },
  ) => {
    const live = { ...over, devtype: 'dsa', 'link-supported': ours, 'link-partner-advertising': theirs };
    const row = deviceRows(network, ports, { lan1: live }).find((r) => r.name === 'lan1');
    assert.ok(row);
    return losesLink(row, speed);
  };
  assert.equal(loses(both, ['100baseT-H', '1000baseT-F']), false);
  assert.equal(loses(both, ['100baseT-F']), false);
  // the same speed, but each end has only the other duplex
  assert.equal(loses(['100baseT-F', '1000baseT-F'], ['100baseT-H', '1000baseT-F']), true);
  assert.equal(loses(['100baseT-H', '1000baseT-F'], ['100baseT-F']), true);
  // another speed's modes aren't this one's: 1000 isn't 100, nor 10
  assert.equal(loses(both, ['1000baseT-F'], '100'), true);
  assert.equal(loses(['10baseT-F', ...both], ['100baseT-F'], '10'), true);
  // not known, no link to lose, or nothing fixed
  assert.equal(loses(undefined, ['100baseT-H']), false);
  assert.equal(loses([], ['100baseT-H']), false);
  assert.equal(loses(both, undefined, '1000'), false);
  assert.equal(loses(both, ['10baseT-H'], '100', { carrier: false }), false);
  assert.equal(loses(both, ['10baseT-H'], '100', {}), false);
  assert.equal(loses(both, ['10baseT-H'], ''), false);
});

test('a speed set elsewhere is a choice of its own, labelled for what it is, and an unrelated save keeps it', () => {
  const odd = 'not a speed of this port';
  for (const [speed, label] of [
    ['0100', `0100 (${odd})`],
    ['0', `0 (${odd})`],
    ['1000F', `1000F (${odd})`],
    ['5000', `5 Gbit/s (${odd})`],
    // the port's own, though the drop-down doesn't offer them
    ['2500', '2.5 Gbit/s'],
    ['10', '10 Mbit/s'],
  ] as const) {
    const set = [...network, section('device', 'cfg03', { name: 'lan1', speed })];
    const live = port({ 'link-supported': ['10baseT-F', '100baseT-F', '1000baseT-F', '2500baseT-F'] });
    const row = deviceRows(set, ports, { lan1: live }).find((r) => r.name === 'lan1');
    assert.ok(row);
    const choices = speedChoices(row);
    assert.deepEqual(
      choices.filter((c) => c.value === speed),
      [{ value: speed, label }],
    );
    assert.deepEqual(
      choices.map((c) => c.value).filter((v) => v !== speed),
      ['1000', '100'],
      speed,
    );
    assert.equal(deviceForm(row).speed, speed);
    assert.equal(losesLink(row, speed), false, speed);

    for (const over of [{ mtu: '1492' }, { macaddr: '02:1a:2b:3c:4d:5e' }]) {
      const after = applied({ network: set }, deviceChanges(row, { ...deviceForm(row), ...over }, set));
      assert.deepEqual(
        after['network']?.find((s) => s['.name'] === 'cfg03'),
        section('device', 'cfg03', { name: 'lan1', speed, ...over }),
      );
    }
    // and Automatic takes it out
    assert.deepEqual(deviceChanges(row, { ...deviceForm(row), speed: '' }, set), [
      { op: 'delete', config: 'network', section: 'cfg03' },
    ]);
  }
});

test('a stored speed is offered, not doubted, while the port’s modes aren’t known; one it has isn’t listed twice', () => {
  const at = (speed: string, over: Partial<NetworkDevice>) => {
    const set = [...network, section('device', 'cfg03', { name: 'lan1', speed })];
    const row = deviceRows(set, ports, { lan1: port(over) }).find((r) => r.name === 'lan1');
    assert.ok(row);
    return speedChoices(row);
  };
  assert.deepEqual(at('5000', { 'link-supported': [] }), [{ value: '5000', label: '5 Gbit/s' }]);
  const modes = ['100baseT-F', '1000baseT-F', '2500baseT-F'];
  assert.deepEqual(
    at('100', { 'link-supported': modes }).map((c) => c.value),
    ['1000', '100'],
  );
  assert.deepEqual(
    at('2500', { 'link-supported': modes }).map((c) => c.value),
    ['2500', '1000', '100'],
  );
});

test('a speed beside another setting: Automatic takes out the speed alone', () => {
  const set = [...network, section('device', 'cfg03', { name: 'lan1', speed: '1000', mtu: '1492' })];
  const row = deviceRows(set, ports, { lan1: port() }).find((r) => r.name === 'lan1');
  assert.ok(row);
  const after = applied({ network: set }, deviceChanges(row, { ...deviceForm(row), speed: '' }, set));
  assert.deepEqual(
    after['network']?.find((s) => s['.name'] === 'cfg03'),
    section('device', 'cfg03', { name: 'lan1', mtu: '1492' }),
  );
});

test('a device’s MAC address must be one it can have, its MTU in LuCI’s range', () => {
  assert.deepEqual(formErrors(deviceFormSchema, { macaddr: '02:1a:2b:3c:4d:5e', mtu: '1500', speed: '1000' }), {});
  assert.deepEqual(formErrors(deviceFormSchema, { macaddr: '', mtu: '', speed: '' }), {});
  for (const macaddr of ['01:00:5e:00:00:01', '00:00:00:00:00:00', '02-1a-2b-3c-4d-5e', '02:1a:2b:3c:4d']) {
    assert.deepEqual(Object.keys(formErrors(deviceFormSchema, { macaddr, mtu: '', speed: '' })), ['macaddr'], macaddr);
  }
  for (const mtu of ['575', '9201', '1500.5', '01500', '0576']) {
    assert.deepEqual(Object.keys(formErrors(deviceFormSchema, { macaddr: '', mtu, speed: '' })), ['mtu'], mtu);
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
