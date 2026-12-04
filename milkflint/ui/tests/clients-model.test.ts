// The All devices page's editor: a name is one thing, a reserved address another.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { addIpv6, type Device } from '../src/features/clients/api.ts';
import {
  connectionText,
  deviceCounts,
  deviceLabel,
  deviceName,
  editChanges,
  fullIpv6,
  matches,
  nameError,
  ofKind,
  reservedIp,
  reserveError,
  searchMatch,
  UNNAMED_DEVICE,
} from '../src/features/clients/model.ts';
import { applied, section } from './uci-fixture.ts';

const MAC = 'aa:bb:cc:dd:ee:ff';
const IP = '192.168.1.50';

test('naming a device twice never reserves its address', () => {
  // first save: a name and no reservation
  let dhcp = applied({ dhcp: [] }, editChanges(undefined, MAC, 'tv', false, IP));
  const first = dhcp['dhcp']?.[0];
  assert.ok(first !== undefined);
  assert.equal(first['name'], 'tv');
  assert.equal(reservedIp(first), undefined);
  // the dialog opens again with the switch off, as what the section says
  dhcp = applied(dhcp, editChanges(first['.name'], MAC, 'living-room-tv', reservedIp(first) !== undefined, IP));
  const second = dhcp['dhcp']?.[0];
  assert.equal(second?.['name'], 'living-room-tv');
  assert.equal(reservedIp(second), undefined);
});

test('ticked, the address is reserved; unticked, the name stays', () => {
  const named = section('host', 'h1', { mac: MAC, name: 'tv', dns: '1' });
  let dhcp = applied({ dhcp: [named] }, editChanges('h1', MAC, 'tv', true, IP));
  assert.equal(reservedIp(dhcp['dhcp']?.[0]), IP);
  dhcp = applied(dhcp, editChanges('h1', MAC, 'tv', false, IP));
  assert.equal(reservedIp(dhcp['dhcp']?.[0]), undefined);
  assert.equal(dhcp['dhcp']?.[0]?.['name'], 'tv');
});

test('no name and no reservation: the section goes, or none is made', () => {
  assert.deepEqual(editChanges('h1', MAC, '', false, IP), [{ op: 'delete', config: 'dhcp', section: 'h1' }]);
  assert.deepEqual(editChanges(undefined, MAC, '', false, IP), []);
});

// ---- the All devices page's answer, search and checks ----

const device = (over: Partial<Device>): Device => ({
  mac: 'aa:bb:cc:dd:ee:01',
  name: undefined,
  ip: undefined,
  ipv6: [],
  duids: [],
  wifi: undefined,
  online: false,
  leaseExpires: undefined,
  reservation: undefined,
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

test('how a device is connected, in words', () => {
  assert.equal(connectionText(device({ online: true, wifi: wifi('5 GHz', 'home') })), '5 GHz · home');
  assert.equal(connectionText(device({ online: true, wifi: wifi(undefined, '') })), 'Wi-Fi');
  assert.equal(connectionText(device({ online: true })), 'Wired');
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

test('a name and a reserved address are checked before saving', () => {
  assert.equal(nameError(''), undefined);
  assert.equal(nameError('living-room-tv'), undefined);
  assert.ok(nameError('living room') !== undefined);
  const data = {
    devices: [device({ mac: 'aa:bb:cc:dd:ee:02', name: 'nas', reservation: section('host', 'cfg01', { ip: '192.168.1.20' }) })],
    routerIp: '192.168.1.1',
    prefix: 24,
  };
  assert.equal(reserveError('192.168.1.50', 'aa:bb:cc:dd:ee:01', data), undefined);
  assert.match(reserveError('10.0.0.5', 'aa:bb:cc:dd:ee:01', data) ?? '', /in your network/);
  assert.match(reserveError('192.168.1.1', 'aa:bb:cc:dd:ee:01', data) ?? '', /router’s own/);
  assert.match(reserveError('192.168.1.20', 'aa:bb:cc:dd:ee:01', data) ?? '', /reserved for nas/);
  // its own reservation isn't taken by someone else
  assert.equal(reserveError('192.168.1.20', 'aa:bb:cc:dd:ee:02', data), undefined);
});

test('a device has one name on every page: yours, else the one it sent, else the router’s hint', () => {
  assert.equal(deviceName('nas', 'diskstation', 'ds.lan'), 'nas');
  assert.equal(deviceName(undefined, 'diskstation', 'ds.lan'), 'diskstation');
  assert.equal(deviceName(undefined, undefined, 'ds.lan'), 'ds', 'the hint’s first label');
  assert.equal(deviceName(undefined, '', ''), undefined, 'an empty name is none');
  assert.equal(deviceName(undefined, undefined, undefined), undefined);
  // without a name it's called the same everywhere, never by its bare address
  assert.equal(UNNAMED_DEVICE, 'Unnamed device');
  assert.equal(deviceLabel(undefined), 'Unnamed device');
  assert.equal(deviceLabel('nas'), 'nas');
});
