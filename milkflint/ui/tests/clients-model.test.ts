// The All devices page: its answer, the list's kinds and search, the
// networks a fixed address can be on, and removing devices (the fixed
// addresses themselves: clients-reservations.test.ts).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  addIpv6,
  currentAddress,
  type Device,
  networkOf,
  routerNetworks,
  servedNetworks,
  shownAddress,
} from '../src/features/clients/api.ts';
import {
  connectionText,
  deviceCounts,
  deviceLabel,
  deviceName,
  forgetChanges,
  forgetWhat,
  fullIpv6,
  leftDevices,
  linkRate,
  matches,
  nameError,
  ofKind,
  removable,
  searchMatch,
  unnamedDeviceText,
} from '../src/features/clients/model.ts';
import { section } from './uci-fixture.ts';

// ---- the All devices page's answer, search and checks ----

const device = (over: Partial<Device>): Device => ({
  mac: 'aa:bb:cc:dd:ee:01',
  name: undefined,
  ip: undefined,
  now: undefined,
  leases: [],
  ipv6: [],
  duids: [],
  wifi: undefined,
  wired: undefined,
  online: false,
  leaseExpires: undefined,
  hosts: [],
  fixed: [],
  ...over,
});
const wifi = (band: string | undefined, ssid = 'home'): Device['wifi'] => ({
  band,
  ssid,
  signal: -50,
  snr: 40,
  rate: 1e8,
  connected: 60,
});

test('the answer counts online devices, on Wi-Fi by band (lowest first) and wired', () => {
  const counts = deviceCounts([
    device({ online: true, wifi: wifi('5 GHz') }),
    device({ online: true, wifi: wifi('2.4 GHz') }),
    device({ online: true, wifi: wifi('5 GHz') }),
    device({ online: true }),
    device({ online: false }),
  ]);
  assert.deepEqual(counts, {
    known: 5,
    online: 4,
    wifi: 3,
    wired: 1,
    bands: [
      { band: '2.4 GHz', count: 1 },
      { band: '5 GHz', count: 2 },
    ],
  });
  assert.deepEqual(deviceCounts([]), { known: 0, online: 0, wifi: 0, wired: 0, bands: [] });
});

const lan2 = { port: 'lan2', speed: 2500, shared: false };
const behind = { mac: '02:aa:00:00:00:01', name: 'hall-repeater', band: '5 GHz' };

test('a device behind a repeater counts as Wi-Fi while it is online, and says what it goes through', () => {
  const here = device({ online: true, behind });
  const quiet = device({ unknown: true, behind });
  assert.deepEqual(deviceCounts([here, quiet]), {
    known: 2,
    online: 1,
    wifi: 1,
    wired: 0,
    bands: [{ band: '5 GHz', count: 1 }],
  });
  assert.equal(connectionText(here), 'Through hall-repeater');
  assert.equal(connectionText(device({ online: true, behind: { ...behind, name: undefined } })), 'Through 02:aa:00:00:00:01');
  assert.equal(connectionText(quiet), 'Status unavailable');
  assert.deepEqual([ofKind(here, 'wifi'), ofKind(here, 'wired')], [true, false]);
  assert.deepEqual([ofKind(quiet, 'wifi'), ofKind(quiet, 'wired')], [false, false]);
});

test('a link’s speed: the Wi-Fi rate, or the port’s', () => {
  assert.equal(linkRate(device({ online: true, wifi: wifi('5 GHz') })), 1e8);
  assert.equal(linkRate(device({ online: true, wired: lan2 })), 2.5e9);
  assert.equal(linkRate(device({ online: true })), undefined);
});

test('how a device is connected, in words', () => {
  assert.equal(connectionText(device({ online: true, wifi: wifi('5 GHz', 'home') })), '5 GHz · home');
  assert.equal(connectionText(device({ online: true, wifi: wifi(undefined, '') })), 'Wi-Fi');
  assert.equal(connectionText(device({ online: true })), 'Wired');
  assert.equal(connectionText(device({ online: true, wired: lan2 })), 'Wired · LAN 2');
  // on an extra password: the subnet it's on
  const on = wifi('5 GHz', 'home');
  assert.ok(on);
  assert.equal(connectionText(device({ online: true, wifi: { ...on, subnet: 'Cameras' } })), '5 GHz · home · Cameras');
  // as an access point
  for (const port of ['eth1', 'wan'])
    assert.equal(connectionText(device({ online: true, wired: { ...lan2, port } })), 'Wired · WAN');
  assert.equal(connectionText(device({})), 'Offline');
});

test('search matches the name, address, MAC or Wi-Fi network, in any case', () => {
  const d = device({ name: 'Pixel-8', ip: '192.168.1.110', wifi: wifi('5 GHz', 'Home') });
  assert.ok(matches(d, ''));
  assert.ok(matches(d, 'pixel'));
  assert.ok(matches(d, '1.110'));
  assert.ok(matches(d, 'EE:01'));
  assert.ok(matches(d, 'home'));
  assert.ok(!matches(d, 'tv'));
});

test('search finds what is behind a repeater by the repeater its row names', () => {
  const here = device({ online: true, behind });
  assert.equal(searchMatch(here, 'hall-rep'), 'shown');
  // its row shows the name, not the MAC, and an offline one's neither
  assert.equal(searchMatch(here, '02:aa:00'), undefined);
  assert.equal(searchMatch(device({ unknown: true, behind }), 'hall-rep'), undefined);
  const unnamed = device({ online: true, behind: { ...behind, name: undefined } });
  for (const mac of ['02:AA:00', '02-aa-00-00-00-01', '02aa00000001']) assert.equal(searchMatch(unnamed, mac), 'shown', mac);
});

test('search finds a device by its IPv6 address, full or shortened, and by its DUID however it is written', () => {
  const d = device({
    ip: '192.168.1.110',
    ipv6: ['2001:db8:1:1::6e', 'fd00:1::6e'],
    duids: ['000100012a3b4c5daabbccddee01'],
  });
  // what the row doesn't show is said
  assert.deepEqual(searchMatch(d, '2001:db8:1:1::6e'), { label: 'IPv6', value: '2001:db8:1:1::6e' });
  assert.deepEqual(searchMatch(d, '2001:0DB8:0001:0001:0000:0000:0000:006E'), { label: 'IPv6', value: '2001:db8:1:1::6e' });
  assert.deepEqual(searchMatch(d, 'fd00:1:'), { label: 'IPv6', value: 'fd00:1::6e' });
  assert.deepEqual(searchMatch(d, '00-01-00-01-2A-3B-4C-5D'), { label: 'DUID', value: '000100012a3b4c5daabbccddee01' });
  assert.deepEqual(searchMatch(d, '2a3b4c5d'), { label: 'DUID', value: '000100012a3b4c5daabbccddee01' });
  // what it does show is enough: the MAC written with dashes or none is the MAC
  assert.equal(searchMatch(d, '192.168.1.110'), 'shown');
  assert.equal(searchMatch(d, 'AA-BB-CC-DD-EE-01'), 'shown');
  assert.equal(searchMatch(d, 'aabbccddee01'), 'shown');
  assert.equal(searchMatch(d, ''), 'shown');
  // a few digits towards an IPv4 address don't find it by its IPv6 address or DUID
  assert.equal(searchMatch(device({ ipv6: ['2001:db8::20'], duids: ['0003000120'] }), '20'), undefined);
  assert.equal(searchMatch(d, '2001:db8:2::'), undefined);
  assert.equal(searchMatch(d, 'pixel'), undefined);
});

test('an IPv6 address written out in full, or not one', () => {
  assert.equal(fullIpv6('2001:db8::1'), '2001:0db8:0000:0000:0000:0000:0000:0001');
  assert.equal(fullIpv6('::1'), '0000:0000:0000:0000:0000:0000:0000:0001');
  assert.equal(fullIpv6('FD00:1:2:3:4:5:6:7'), 'fd00:0001:0002:0003:0004:0005:0006:0007');
  for (const bad of ['2001:db8', '1::2::3', '1:2:3:4:5:6:7:8::', '12345::', '192.168.1.1', 'fd00:1:'])
    assert.equal(fullIpv6(bad), undefined, bad);
});

test('the list shows all, those on Wi-Fi now, or those online on a cable, as the answer counts them', () => {
  const onWifi = device({ online: true, wifi: wifi('5 GHz') });
  const onCable = device({ online: true });
  const offline = device({});
  assert.deepEqual(
    [onWifi, onCable, offline].map((d) => [ofKind(d, 'all'), ofKind(d, 'wifi'), ofKind(d, 'wired')]),
    [
      [true, true, false],
      [true, false, true],
      [true, false, false],
    ],
  );
});

test('a device gets its DHCPv6 leases and the IPv6 addresses seen, global first, never link-local', () => {
  const mac = 'aa:bb:cc:dd:ee:01';
  const other = 'aa:bb:cc:dd:ee:02';
  const devices = new Map([
    [mac, device({ mac })],
    [other, device({ mac: other })],
  ]);
  addIpv6(
    devices,
    [
      // named by its DUID's MAC
      { macaddr: mac.toUpperCase(), duid: '00030001AABBCCDDEE01', ip6addrs: ['fd00:1::10'] },
      // no MAC from luci-rpc (a DUID-EN): the neighbour table saw its address on `other`
      { duid: '0002000000090123', ip6addrs: ['fd00:1::20'] },
      // a lease for no device on the list adds none
      { macaddr: 'aa:bb:cc:dd:ee:99', duid: '00030001aabbccddee99', ip6addrs: ['fd00:1::99'] },
    ],
    {
      [mac]: { ip6addrs: ['fe80::1', '2001:db8::10', 'fd00:1::10'] },
      [other]: { ip6addrs: ['fd00:1::20'] },
    },
  );
  assert.deepEqual(devices.get(mac)?.ipv6, ['2001:db8::10', 'fd00:1::10']);
  assert.deepEqual(devices.get(mac)?.duids, ['00030001aabbccddee01']);
  assert.deepEqual(devices.get(other)?.ipv6, ['fd00:1::20']);
  assert.deepEqual(devices.get(other)?.duids, ['0002000000090123']);
  assert.equal(devices.size, 2);
});

test('a name is checked before saving', () => {
  assert.equal(nameError(''), undefined);
  assert.equal(nameError('living-room-tv'), undefined);
  assert.ok(nameError('living room') !== undefined);
  // dnsmasq won't start with the first two, and reads the rest as settings
  for (const name of ['-', '-tv', 'ignore', 'infinite', '42', '2h', '30M']) assert.ok(nameError(name) !== undefined, name);
  for (const name of ['tv-', '4k-tv', '2hours', 'ignored', '3d-printer']) assert.equal(nameError(name), undefined, name);
});

test('search finds a device by a fixed address on another network than the one its row shows', () => {
  const d = device({ ip: '192.168.1.20', fixed: ['192.168.1.20', '192.168.9.48'] });
  assert.equal(searchMatch(d, '192.168.1.20'), 'shown');
  assert.deepEqual(searchMatch(d, '192.168.9.48'), { label: 'Fixed', value: '192.168.9.48' });
  assert.deepEqual(searchMatch(d, '9.48'), { label: 'Fixed', value: '192.168.9.48' });
  // a few digits don't find every device with a fixed address
  assert.equal(searchMatch(d, '.48'), undefined);
});

// ---- networks besides the main one: guest networks, subnets and VLANs ----

const NETWORK = [
  section('interface', 'lan', { device: 'br-lan', proto: 'static', ipaddr: '192.168.9.1/24' }),
  section('interface', 'net1', { device: 'br-net1', proto: 'static', ipaddr: '192.168.99.1', netmask: '255.255.255.0' }),
  section('interface', 'guest', { device: 'br-guest', proto: 'static', ipaddr: ['10.10.0.1/16'] }),
  // DHCP off, and one that isn't the router's own network
  section('interface', 'cams', { device: 'br-lan.40', proto: 'static', ipaddr: '192.168.40.1/24' }),
  // one made in LuCI, with no DHCP section at all
  section('interface', 'lab', { device: 'eth3', proto: 'static', ipaddr: '172.16.5.1/24' }),
  section('interface', 'wan', { device: 'eth1', proto: 'dhcp' }),
];
const POOLS = [
  section('dnsmasq', 'cfg01', {}),
  section('dhcp', 'lan', { interface: 'lan', start: '100', limit: '150' }),
  section('dhcp', 'guest', { interface: 'guest', start: '100', limit: '150' }),
  section('dhcp', 'net1', { interface: 'net1', start: '100', limit: '150' }),
  section('dhcp', 'cams', { interface: 'cams', ignore: '1' }),
  section('dhcp', 'wan', { interface: 'wan', ignore: '1' }),
  section('host', 'tv', { mac: 'aa:bb:cc:dd:ee:03', ip: '192.168.9.50' }),
];
const MILKFLINT = [
  section('guest_network', 'guest', { label: 'Visitors' }),
  section('vlan_network', 'net1', { label: 'Cameras' }),
];

test('the router hands addresses out on the main network and every subnet with DHCP on, named as the pages name them', () => {
  const { served, unserved } = routerNetworks(NETWORK, POOLS, MILKFLINT);
  assert.deepEqual(served, [
    { name: 'lan', ip: '192.168.9.1', prefix: 24, label: 'Main network' },
    // in their DHCP pools' order
    { name: 'guest', ip: '10.10.0.1', prefix: 16, label: 'Visitors' },
    { name: 'net1', ip: '192.168.99.1', prefix: 24, label: 'Cameras' },
  ]);
  // DHCP off there, or none: a fixed address on one does nothing
  assert.deepEqual(unserved, [
    { name: 'cams', ip: '192.168.40.1', prefix: 24, label: 'cams' },
    { name: 'lab', ip: '172.16.5.1', prefix: 24, label: 'lab' },
  ]);
  // labels left unset: the defaults the pages use
  assert.deepEqual(
    servedNetworks(NETWORK, POOLS).map((n) => n.label),
    ['Main network', 'Guests', 'Network 1'],
  );
  // with no LAN address set, the main network is the default one, as before
  assert.deepEqual(servedNetworks([], []), [{ name: 'lan', ip: '192.168.1.1', prefix: 24, label: 'Main network' }]);
  assert.equal(networkOf('192.168.99.77', served)?.name, 'net1');
  assert.equal(networkOf('10.10.200.3', served)?.name, 'guest');
  assert.equal(networkOf('192.168.99.1', served), undefined, 'the router’s own address');
  assert.equal(networkOf('192.168.40.5', served), undefined, 'no DHCP there');
  assert.equal(networkOf('192.168.99.255', served), undefined, 'a broadcast address');
  assert.equal(networkOf(undefined, served), undefined);
});

test('the address a device has now: where it answers, over an old lease on the network it left', () => {
  const nets = servedNetworks(NETWORK, POOLS);
  // it moved from the main network to Visitors: the old lease runs a while longer
  assert.equal(currentAddress(['192.168.9.120', '10.10.0.140'], ['10.10.0.140'], undefined, nets), '10.10.0.140');
  // answering at an address of its own on the network of a lease: the lease's
  assert.equal(currentAddress(['192.168.9.120'], ['192.168.9.121'], undefined, nets), '192.168.9.120');
  // offline: its newest lease, else where it was seen
  assert.equal(currentAddress(['192.168.9.120', '10.10.0.140'], [], '10.10.0.140', nets), '192.168.9.120');
  assert.equal(currentAddress([], [], '192.168.9.7', nets), '192.168.9.7');
  assert.equal(currentAddress([], [], undefined, nets), undefined);
});

test('the address a device shows: the one it has while online; offline, its fixed one on the network it was last on', () => {
  const nets = servedNetworks(NETWORK, POOLS);
  const fixed = ['192.168.9.20', '10.10.0.20'];
  assert.equal(shownAddress({ online: true, now: '10.10.0.140', fixed }, nets), '10.10.0.140');
  assert.equal(shownAddress({ online: false, now: '10.10.0.140', fixed }, nets), '10.10.0.20');
  assert.equal(shownAddress({ online: false, now: '192.168.99.5', fixed }, nets), '192.168.9.20', 'none there: its first');
  assert.equal(shownAddress({ online: false, now: '192.168.9.7', fixed: [] }, nets), '192.168.9.7');
  assert.equal(shownAddress({ online: true, now: undefined, fixed }, nets), '192.168.9.20');
});

// ---- removing devices that have left ----

test('offline devices nobody set up are the ones "Remove offline devices" takes', () => {
  const host = section('host', 'h1', { mac: 'aa:bb:cc:dd:ee:02', name: 'tv' });
  const devices = [
    device({ mac: 'aa:bb:cc:dd:ee:01', online: true }),
    device({ mac: 'aa:bb:cc:dd:ee:02', hosts: [host] }),
    device({ mac: 'aa:bb:cc:dd:ee:03' }),
    device({ mac: 'aa:bb:cc:dd:ee:04' }),
    // one with only a fixed address on a guest network is one you set up too
    device({ mac: 'aa:bb:cc:dd:ee:05', hosts: [section('host', 'h5', { mac: 'aa:bb:cc:dd:ee:05', ip: '10.10.0.5' })] }),
  ];
  assert.deepEqual(
    leftDevices(devices, (mac) => mac === 'aa:bb:cc:dd:ee:04'),
    ['aa:bb:cc:dd:ee:03'],
    'online, named, fixed and limited ones stay',
  );
  assert.equal(removable({ online: true }), false);
  assert.equal(removable({ online: false }), true, 'a named one can go from its own sheet too');
});

test('removing one device deletes its name, every fixed address and its limit; a shared host section only loses its MAC', () => {
  const MAC2 = 'aa:bb:cc:dd:ee:02';
  const own = section('host', 'h1', { mac: [MAC2], name: 'tv', ip: '192.168.1.20' });
  const guest = section('host', 'h4', { mac: MAC2, name: 'tv', ip: '192.168.9.20' });
  assert.deepEqual(forgetChanges(MAC2, [own], 'limit_aabbccddee02'), [
    { op: 'delete', config: 'dhcp', section: 'h1' },
    { op: 'delete', config: 'milkflint', section: 'limit_aabbccddee02' },
  ]);
  const shared = section('host', 'h2', { mac: ['AA:BB:CC:DD:EE:02', 'aa:bb:cc:dd:ee:09'], name: 'laptop' });
  assert.deepEqual(forgetChanges(MAC2, [shared], undefined), [
    { op: 'set', config: 'dhcp', section: 'h2', values: { mac: ['aa:bb:cc:dd:ee:09'] } },
  ]);
  // one on each network, and one shared: each goes, the shared one only loses this MAC
  assert.deepEqual(forgetChanges(MAC2, [own, guest, shared], undefined), [
    { op: 'delete', config: 'dhcp', section: 'h1' },
    { op: 'delete', config: 'dhcp', section: 'h4' },
    { op: 'set', config: 'dhcp', section: 'h2', values: { mac: ['aa:bb:cc:dd:ee:09'] } },
  ]);
  assert.deepEqual(forgetChanges(MAC2, [], undefined), []);
  // what the confirm says goes with it
  assert.equal(forgetWhat(device({ hosts: [own], fixed: ['192.168.1.20'] }), true), 'its name, fixed address and speed limit');
  assert.equal(
    forgetWhat(device({ hosts: [own, guest], fixed: ['192.168.1.20', '192.168.9.20'] }), false),
    'its name and 2 fixed addresses',
  );
  assert.equal(
    forgetWhat(device({ hosts: [section('host', 'h3', { ip: '192.168.1.9' })], fixed: ['192.168.1.9'] }), false),
    'its fixed address',
  );
  assert.equal(forgetWhat(device({}), false), undefined);
  // LuCI's "ignore" goes too, and the confirm says so: the device can get an address again
  const blocked = section('host', 'h5', { mac: MAC2, name: 'tv', ip: 'ignore' });
  assert.deepEqual(forgetChanges(MAC2, [blocked], undefined), [{ op: 'delete', config: 'dhcp', section: 'h5' }]);
  assert.equal(forgetWhat(device({ hosts: [blocked] }), false), 'its name and LuCI’s block on giving it an address');
});

test('a device has one name on every page: yours, else the one it sent, else the router’s hint', () => {
  assert.equal(deviceName('nas', 'diskstation', 'ds.lan'), 'nas');
  assert.equal(deviceName(undefined, 'diskstation', 'ds.lan'), 'diskstation');
  assert.equal(deviceName(undefined, undefined, 'ds.lan'), 'ds', 'the hint’s first label');
  assert.equal(deviceName(undefined, '', ''), undefined, 'an empty name is none');
  assert.equal(deviceName(undefined, undefined, undefined), undefined);
  // without a name it's called the same everywhere, never by its bare address
  assert.equal(unnamedDeviceText(), 'Unnamed device');
  assert.equal(deviceLabel(undefined), 'Unnamed device');
  assert.equal(deviceLabel('nas'), 'nas');
});
