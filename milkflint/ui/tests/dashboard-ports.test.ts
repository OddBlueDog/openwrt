// Home's Ethernet ports (src/features/dashboard/ports.ts): netifd's speed and
// the port's own, the board's list or a guess at it, and the networks each
// port carries, through a bridge or a VLAN.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { NetworkDevice, NetworkInterface } from '@/lib/api/network';
import { fastest, linkSpeed, portLabel, portList, portNetworks, portsOf, speedNote, speedText } from '@/features/dashboard/ports';

const iface = (name: string, device: string, over: Partial<NetworkInterface> = {}): NetworkInterface => ({
  interface: name,
  up: true,
  proto: 'static',
  device,
  ...over,
});

// the Flint 2 as netifd sees it: lan1-lan5 in br-lan, the WAN port eth1
const devices: Record<string, NetworkDevice> = {
  eth0: { type: 'Network device', up: true, carrier: true, speed: '10000F' },
  eth1: { type: 'Network device', up: true, carrier: true, speed: '1000F', 'link-supported': ['1000baseT-F', '2500baseT-F'] },
  lan1: { devtype: 'dsa', carrier: true, speed: '1000F', 'link-supported': ['10baseT-H', '1000baseT-F'] },
  lan2: { devtype: 'dsa', carrier: false, speed: '-1F' },
  lan3: { devtype: 'dsa', carrier: true, speed: '100H' },
  lan5: { devtype: 'dsa', carrier: true, speed: '2500F' },
  'br-lan': { type: 'bridge', 'bridge-members': ['lan1', 'lan2', 'lan3', 'lan5'] },
};
const interfaces = [iface('loopback', 'lo'), iface('lan', 'br-lan'), iface('wan', 'eth1'), iface('wan6', 'eth1')];

test('netifd’s speed as Mbit/s and duplex; no speed without a real one', () => {
  assert.deepEqual(linkSpeed('1000F'), { mbit: 1000, half: false });
  assert.deepEqual(linkSpeed('100H'), { mbit: 100, half: true });
  for (const s of [undefined, '', '-1F', '0F', 'F', '1000', 'fast']) assert.equal(linkSpeed(s), undefined, String(s));
});

test('the fastest a port goes, and speeds in words', () => {
  assert.equal(fastest(['10baseT-H', '2500baseT-F', '1000baseT-F']), 2500);
  assert.equal(fastest(['autoneg']), undefined);
  assert.equal(fastest(undefined), undefined);
  assert.equal(speedText(2500), '2.5 Gbit/s');
  assert.equal(speedText(1000), '1 Gbit/s');
  assert.equal(speedText(10_000), '10 Gbit/s');
  assert.equal(speedText(100), '100 Mbit/s');
});

test('labels: WAN for the internet port, LAN n for lann, else the device', () => {
  assert.equal(portLabel({ role: 'wan', device: 'eth1' }), 'WAN');
  assert.equal(portLabel({ role: 'lan', device: 'lan3' }), 'LAN 3');
  assert.equal(portLabel({ role: 'lan', device: 'eth0' }), 'eth0');
});

test('the board’s list, the WAN port first; without it, the switch’s ports and the WAN interface’s', () => {
  const board = [
    { role: 'lan', device: 'lan1' },
    { role: 'lan', device: 'lan2' },
    { role: 'wan', device: 'eth1' },
  ];
  assert.deepEqual(
    portList(board, devices, undefined).map((p) => p.device),
    ['eth1', 'lan1', 'lan2'],
  );
  const wan = iface('wan', 'eth1.911');
  assert.deepEqual(portList(undefined, devices, wan), [
    { role: 'wan', device: 'eth1' },
    { role: 'lan', device: 'lan1' },
    { role: 'lan', device: 'lan2' },
    { role: 'lan', device: 'lan3' },
    { role: 'lan', device: 'lan5' },
  ]);
  assert.deepEqual(portList([], devices, undefined).length, 4);
});

test('the networks a port carries: on it, on a VLAN of it, or through a bridge', () => {
  assert.deepEqual(portNetworks('eth1', interfaces, devices), ['Internet']);
  assert.deepEqual(portNetworks('lan1', interfaces, devices), ['LAN']);
  assert.deepEqual(portNetworks('lan4', interfaces, devices), []);
  // a provider's VLAN on the WAN port, a guest network on a port of its own
  const more = [iface('wan', 'eth1.911'), iface('guest', 'lan4')];
  assert.deepEqual(portNetworks('eth1', more, devices), ['Internet']);
  assert.deepEqual(portNetworks('lan4', more, devices), ['guest']);
  // access point mode: the WAN port in the LAN's bridge; "eth10" isn't eth1
  const ap = { ...devices, 'br-lan': { 'bridge-members': ['eth1', 'lan1'] }, eth10: {} };
  assert.deepEqual(portNetworks('eth1', [iface('lan', 'br-lan')], ap), ['LAN']);
  assert.deepEqual(portNetworks('eth10', [iface('lan', 'br-lan')], ap), []);
  // the VLANs page: the LAN on VLAN 1, a cameras network on its own bridge with VLAN 30, lan5 a trunk
  const vlans: Record<string, NetworkDevice> = {
    ...devices,
    'br-lan': {
      type: 'bridge',
      'bridge-members': ['lan1', 'lan2', 'lan3', 'lan5'],
      'bridge-vlans': [
        { id: 1, local: true, ports: ['lan1:*', 'lan2:*', 'lan5:*'] },
        { id: 30, local: true, ports: ['lan3:*', 'lan5:t'] },
      ],
    },
    'br-net1': { type: 'bridge', 'bridge-members': ['br-lan.30', 'phy0-ap1'] },
  };
  const onVlans = [iface('lan', 'br-lan.1'), iface('net1', 'br-net1'), iface('wan', 'eth1')];
  assert.deepEqual(portNetworks('lan1', onVlans, vlans), ['LAN']);
  assert.deepEqual(portNetworks('lan3', onVlans, vlans), ['net1']);
  assert.deepEqual(portNetworks('lan5', onVlans, vlans), ['LAN', 'net1']);
  assert.deepEqual(portNetworks('lan4', onVlans, vlans), []);
});

test('each port’s state: a link and its speed, and traffic as the household sees it', () => {
  const rates: Record<string, { rx: number; tx: number }> = { eth1: { rx: 300, tx: 20 }, lan1: { rx: 5, tx: 90 } };
  const list = portList(
    [
      { role: 'lan', device: 'lan1' },
      { role: 'lan', device: 'lan2' },
      { role: 'lan', device: 'lan3' },
      { role: 'wan', device: 'eth1' },
    ],
    devices,
    undefined,
  );
  const ports = portsOf(list, devices, interfaces, (dev, dir) => rates[dev]?.[dir]);
  assert.deepEqual(
    ports.map((p) => [p.label, p.link, p.mbit, p.half, p.maxMbit, p.down, p.up]),
    [
      // the WAN port receives what's downloaded; a LAN port sends it on
      ['WAN', true, 1000, false, 2500, 300, 20],
      ['LAN 1', true, 1000, false, 1000, 90, 5],
      ['LAN 2', false, undefined, false, undefined, undefined, undefined],
      ['LAN 3', true, 100, true, undefined, undefined, undefined],
    ],
  );
});

test('a LAN port with an internet connection on it, or on a VLAN of it, counts as the internet’s', () => {
  const rates: Record<string, { rx: number; tx: number }> = { lan1: { rx: 300, tx: 20 }, lan10: { rx: 5, tx: 90 } };
  const list = ['lan1', 'lan10'].map((device) => ({ role: 'lan', device }));
  for (const link of [
    iface('mfwan_lan1', 'lan1'),
    iface('mfwan_lan1', 'lan1.35'),
    iface('mfwan_lan1', 'lan1.35', { proto: 'pppoe', l3_device: 'pppoe-mf_lan1' }),
  ]) {
    const ports = portsOf(list, devices, [link], (dev, dir) => rates[dev]?.[dir]);
    assert.deepEqual(
      ports.map((p) => [p.wan, p.down, p.up, p.networks]),
      [
        [true, 300, 20, ['Internet']],
        [false, 90, 5, []],
      ],
    );
  }
});

test('what the hover says: the MAC, totals and faults as the household sees them, and the other end’s fastest', () => {
  const more: Record<string, NetworkDevice> = {
    ...devices,
    eth1: {
      ...devices['eth1'],
      macaddr: '94:83:c4:00:00:01',
      statistics: { rx_bytes: 9_000, tx_bytes: 1_000, rx_errors: 2, tx_errors: 1, rx_dropped: 0, tx_dropped: 4 },
    },
    lan1: {
      ...devices['lan1'],
      speed: '100F',
      'link-partner-advertising': ['10baseT-F', '100baseT-F'],
      statistics: { rx_bytes: 50, tx_bytes: 700 },
    },
  };
  const [wan, lan1] = portsOf(
    [
      { role: 'wan', device: 'eth1' },
      { role: 'lan', device: 'lan1' },
    ],
    more,
    interfaces,
    () => undefined,
  );
  assert.deepEqual(
    [wan?.mac, wan?.totalDown, wan?.totalUp, wan?.errors, wan?.dropped],
    ['94:83:c4:00:00:01', 9_000, 1_000, 3, 4],
  );
  // a LAN port sends what the devices download
  assert.deepEqual([lan1?.totalDown, lan1?.totalUp, lan1?.errors, lan1?.partnerMbit], [700, 50, 0, 100]);
});

test('why a link is slower than the port: the other end, or the cable', () => {
  const port = { link: true, mbit: 100, maxMbit: 1000, offersMbit: 1000, partnerMbit: 100 };
  assert.match(speedNote(port) ?? '', /other end goes up to 100 Mbit\/s/);
  assert.match(speedNote({ ...port, partnerMbit: 1000 }) ?? '', /cable/);
  assert.match(speedNote({ ...port, partnerMbit: undefined }) ?? '', /cable|other end/);
  assert.equal(speedNote({ ...port, mbit: 1000 }), undefined);
  assert.equal(speedNote({ ...port, link: false }), undefined);
});

test('a port set to a slower speed says that, not that the cable is at fault', () => {
  const set = {
    ...devices['eth1'],
    'link-advertising': ['1000baseT-F'],
    'link-partner-advertising': ['1000baseT-F', '2500baseT-F'],
  };
  const [wan] = portsOf([{ role: 'wan', device: 'eth1' }], { ...devices, eth1: set }, interfaces, () => undefined);
  assert.ok(wan);
  assert.equal(wan.offersMbit, 1000);
  assert.match(speedNote(wan) ?? '', /set to 1 Gbit\/s/);
  // slower than what it's set to: that's the cable or the other end again
  assert.match(speedNote({ ...wan, mbit: 100 }) ?? '', /cable/);
});

test('A socket reassigned to Multi-WAN keeps its label but receives downloads', () => {
  const [port] = portsOf([{ device: 'lan3', role: 'lan' }], devices, [iface('mfwan_lan3', 'lan3')], (_, dir) =>
    dir === 'rx' ? 42 : 7,
  );
  assert.equal(port?.label, 'LAN 3');
  assert.equal(port.down, 42);
  assert.equal(port.up, 7);
  assert.deepEqual(port.networks, ['Internet']);
});

test('lan3 and lan4 carrying VLAN-tagged mfwan_lan3 or LuCI wan2 are recognised as WAN ports', () => {
  const [lan3, lan4] = portsOf(
    [
      { device: 'lan3', role: 'lan' },
      { device: 'lan4', role: 'lan' },
    ],
    devices,
    [iface('mfwan_lan3', 'lan3.35'), iface('wan2', 'lan4.40')],
    (_, dir) => (dir === 'rx' ? 100 : 25),
    ['wan', 'mfwan_lan3', 'wan2'],
  );
  assert.equal(lan3?.wan, true);
  assert.equal(lan3.down, 100);
  assert.equal(lan3.up, 25);
  assert.deepEqual(lan3.networks, ['Internet']);
  assert.equal(lan4?.wan, true);
  assert.equal(lan4.down, 100);
  assert.equal(lan4.up, 25);
  assert.deepEqual(lan4.networks, ['Internet']);
});
