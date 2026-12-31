// The shared names module: MAC -> name, and address -> device, plus the one DHCP lease call's mapping.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  addressNamesFrom,
  frameAddressNamesFrom,
  givenNames,
  leasedNames,
  namesFrom,
  namesFromRouter,
} from '../src/lib/api/names.ts';
import { priorityDevices } from '../src/features/priorities/priority-devices.ts';
import { leasesFrom, type Lease, type Lease6, type Neighbor } from '../src/lib/api/network.ts';
import type { Section } from '../src/lib/api/uci.ts';

test('namesFrom: a dhcp host name wins over a lease, which wins over a hint (domain cut)', () => {
  const names = namesFrom(
    new Map([['aa:bb:cc:00:00:01', 'Given']]),
    new Map([
      ['aa:bb:cc:00:00:01', 'Leased'],
      ['aa:bb:cc:00:00:02', 'Leased2'],
    ]),
    new Map([
      ['aa:bb:cc:00:00:02', 'Hinted.lan'],
      ['aa:bb:cc:00:00:03', 'Hinted3.lan'],
    ]),
  );
  assert.equal(names.get('aa:bb:cc:00:00:01'), 'Given');
  assert.equal(names.get('aa:bb:cc:00:00:02'), 'Leased2');
  assert.equal(names.get('aa:bb:cc:00:00:03'), 'Hinted3');
});

test('givenNames: a device with a section on each network keeps its name; one without a name never erases it', () => {
  const host = (name: string, values: Record<string, string | string[]>): Section => ({
    '.type': 'host',
    '.name': name,
    ...values,
  });
  const given = givenNames([
    host('h1', { mac: '02:00:00:00:00:01', name: 'nas', ip: '192.168.1.20' }),
    // its address on a guest network, made in LuCI without a name
    host('h2', { mac: '02:00:00:00:00:01', ip: '192.168.9.20' }),
    host('h3', { mac: ['02:00:00:00:00:02', '02:00:00:00:00:03'], name: 'laptop' }),
    host('h4', { mac: '02:00:00:00:00:02', name: 'other-name' }),
    { '.type': 'domain', '.name': 'd1', name: 'printer', ip: '192.168.1.9' },
  ]);
  assert.deepEqual(
    [...given],
    [
      ['02:00:00:00:00:01', 'nas'],
      ['02:00:00:00:00:02', 'laptop'],
      ['02:00:00:00:00:03', 'laptop'],
    ],
  );
  const names = namesFromRouter({ v4: [], v6: [] }, {}, [
    host('h2', { mac: '02:00:00:00:00:01', ip: '192.168.9.20' }),
    host('h1', { mac: '02:00:00:00:00:01', name: 'nas' }),
  ]);
  assert.equal(names.get('02:00:00:00:00:01'), 'nas');
});

test('namesFrom: MACs match case-insensitively', () => {
  const names = namesFrom(new Map([['AA:BB:CC:00:00:01', 'Given']]), new Map([['aa:bb:cc:00:00:01', 'Leased']]), new Map());
  assert.equal(names.size, 1);
  assert.equal(names.get('aa:bb:cc:00:00:01'), 'Given');
});

const mac = 'aa:bb:cc:00:00:09';
const none: Neighbor[] = [];

test('an imported hyphenated MAC, a Wi-Fi lease and an Ethernet neighbour resolve to one saved name', () => {
  const v4 = [{ macaddr: mac, hostname: 'old-name', ipaddr: '192.168.1.10' }];
  const hosts = [{ '.type': 'host', '.name': 'work', mac: 'AA-BB-CC-00-00-09', name: 'desktop' }];
  const names = namesFromRouter({ v4, v6: [] }, {}, hosts);
  assert.deepEqual([...names], [[mac, 'desktop']]);
  const neighbors = [{ mac: 'AA-BB-CC-00-00-09', dev: 'br-lan', ip: '192.168.1.35', state: 2 }];
  for (const resolve of [addressNamesFrom, frameAddressNamesFrom]) {
    const map = resolve({}, v4, [], neighbors, names);
    assert.deepEqual(map.get('192.168.1.35'), { mac, name: 'desktop' });
    assert.deepEqual(map.get('192.168.1.10'), map.get('192.168.1.35'));
  }
});

test('addressNamesFrom: a hint maps its IPv4 and IPv6 addresses to one device', () => {
  const m = addressNamesFrom(
    { [mac.toUpperCase()]: { name: 'Phone.lan', ipaddrs: ['192.168.1.37'], ip6addrs: ['fd12::1a2b', '2001:db8::5'] } },
    [],
    [],
    none,
    new Map([[mac, 'Phone']]),
  );
  for (const a of ['192.168.1.37', 'fd12::1a2b', '2001:db8::5']) assert.deepEqual(m.get(a), { mac, name: 'Phone' });
});

test('addressNamesFrom: a v6 lease maps its addresses to its MAC', () => {
  const v6: Lease6[] = [{ macaddr: mac.toUpperCase(), ip6addrs: ['fd12::7'] }];
  const m = addressNamesFrom({}, [], v6, none, new Map([[mac, 'Phone']]));
  assert.deepEqual(m.get('fd12::7'), { mac, name: 'Phone' });
});

test('addressNamesFrom: a v4 lease and a neighbour fill addresses no hint has', () => {
  const v4: Lease[] = [{ macaddr: mac, ipaddr: '192.168.1.50' }];
  const n: Neighbor[] = [{ ip: '192.168.1.60', mac: 'AA:BB:CC:00:00:0A', dev: 'br-lan', state: 2 }];
  const m = addressNamesFrom({}, v4, [], n, new Map());
  assert.deepEqual(m.get('192.168.1.50'), { mac });
  assert.equal(m.get('192.168.1.60')?.mac, 'aa:bb:cc:00:00:0a');
});

test('addressNamesFrom: an address with no MAC is absent', () => {
  const m = addressNamesFrom({}, [{ macaddr: '', ipaddr: '192.168.1.9' }], [{ ip6addrs: ['fd12::9'] }], none, new Map());
  assert.equal(m.has('192.168.1.9'), false);
  assert.equal(m.has('fd12::9'), false);
});

test('leasesFrom: strips /128, keeps false (never ends) and -1 (expired), folds ip6addr', () => {
  const r = leasesFrom({
    dhcp_leases: [
      { expires: false, macaddr: 'AA:BB:CC:00:00:01', ipaddr: '192.168.1.5' },
      { expires: -1, macaddr: 'AA:BB:CC:00:00:02' },
    ],
    dhcp6_leases: [
      { expires: false, macaddr: 'aa', duid: 'd', iaid: 1, ip6addr: 'fd12::1/128', ip6addrs: ['fd12::1/128', 'fd12::2/128'] },
      { expires: 100, ip6addr: 'fd12::3/128', hostname: 'x' },
    ],
  });
  assert.equal(r.v4[0]?.expires, false);
  assert.equal(r.v4[1]?.expires, -1);
  assert.deepEqual(r.v6[0]?.ip6addrs, ['fd12::1', 'fd12::2']);
  assert.deepEqual(r.v6[1]?.ip6addrs, ['fd12::3']);
  assert.equal(r.v6[1].expires, 100);
});

test('leasesFrom: a missing dhcp6_leases gives an empty v6', () => {
  assert.deepEqual(leasesFrom({ dhcp_leases: [] }), { v4: [], v6: [] });
  assert.deepEqual(leasesFrom({}), { v4: [], v6: [] });
});

test('leasedNames: a nameless IPv6 lease does not erase the IPv4 lease name of the same MAC', () => {
  const v4: Lease[] = [{ macaddr: 'aa:bb:cc:00:00:01', hostname: 'laptop', ipaddr: '192.168.1.5' }];
  const v6: Lease6[] = [
    { macaddr: 'aa:bb:cc:00:00:01', ip6addrs: ['fd12::1'] },
    { macaddr: 'aa:bb:cc:00:00:02', hostname: '', ip6addrs: ['fd12::2'] },
  ];
  const leased = leasedNames(v4, v6);
  assert.equal(leased.get('aa:bb:cc:00:00:01'), 'laptop');
  assert.equal(leased.has('aa:bb:cc:00:00:02'), false);
});

test('frameAddressNamesFrom: a computer whose DHCPv6 lease is under another adapter’s MAC is one device, by the MAC on the wire', () => {
  // on Wi-Fi as …:aa, with a DHCPv6 lease whose identifier was made from its Ethernet port, …:ee
  const wifi = '02:00:00:00:00:aa';
  const fromDuid = '02:00:00:00:00:EE';
  const hints = {
    [fromDuid]: { name: 'DESKTOP', ip6addrs: ['2001:db8:1::3fe', 'fd00::3fe'] },
    '02:00:00:00:00:AA': { name: 'DESKTOP.lan', ipaddrs: ['192.168.1.50'], ip6addrs: ['2001:db8:1::abcd'] },
  };
  const v4 = [{ macaddr: wifi, ipaddr: '192.168.1.50', hostname: 'DESKTOP' }];
  const v6 = [{ macaddr: fromDuid, ip6addrs: ['2001:db8:1::3fe', 'fd00::3fe'], hostname: 'DESKTOP' }];
  const names = new Map([
    [wifi, 'DESKTOP'],
    [fromDuid.toLowerCase(), 'DESKTOP'],
  ]);
  // shown, either MAC will do: the lease's addresses stay under the lease's MAC, two devices
  assert.equal(priorityDevices(addressNamesFrom(hints, v4, v6, [], names)).length, 2);
  // matched against frames: asleep, the leased addresses are in nobody's neighbour table and are left out
  const asleep = priorityDevices(frameAddressNamesFrom(hints, v4, v6, [], names));
  assert.deepEqual(
    asleep.map((d) => [d.mac, d.name, d.ips]),
    [[wifi, 'DESKTOP', ['192.168.1.50', '2001:db8:1::abcd']]],
  );
  // awake and using a leased address: the neighbour table says whose it is on the wire
  const awake = priorityDevices(
    frameAddressNamesFrom(hints, v4, v6, [{ ip: '2001:db8:1::3fe', mac: wifi, dev: 'br-lan', state: 2 }], names),
  );
  assert.deepEqual(
    awake.map((d) => [d.mac, d.ips]),
    [[wifi, ['192.168.1.50', '2001:db8:1::3fe', '2001:db8:1::abcd']]],
  );
  // plugged in by that Ethernet port as well: its MAC is on the wire too, and is a device of its own
  const both = frameAddressNamesFrom(hints, v4, v6, [{ ip: '192.168.1.51', mac: fromDuid, dev: 'br-lan', state: 2 }], names);
  assert.equal(both.get('fd00::3fe')?.mac, fromDuid.toLowerCase());
  assert.equal(priorityDevices(both).length, 2);
  // a device known by IPv6 alone, from the neighbour table, is still listed
  const v6only = frameAddressNamesFrom(
    {},
    [],
    [],
    [{ ip: 'fd00::77', mac: '02:00:00:00:00:77', dev: 'br-lan', state: 4 }],
    new Map(),
  );
  assert.deepEqual([...v6only], [['fd00::77', { mac: '02:00:00:00:00:77' }]]);
});

test('frameAddressNamesFrom: behind a repeater, an address is the repeater’s on the wire and says whose lease it is', () => {
  const repeater = '02:aa:00:00:00:01';
  const server = '02:bb:00:00:00:02';
  const at = (over: Partial<Neighbor> = {}): Neighbor[] => [
    { ip: '192.168.1.50', mac: repeater, dev: 'br-lan', state: 2, active: true, via_wifi: true },
    { ip: '192.168.1.60', mac: repeater, dev: 'br-lan', state: 2, active: true, via_wifi: true, ...over },
  ];
  const v4: Lease[] = [
    { macaddr: repeater, ipaddr: '192.168.1.50' },
    { macaddr: server, ipaddr: '192.168.1.60', hostname: 'server' },
  ];
  // luci's hints have its leased IPv6 address under the MAC that answers for it, and another one under its own
  const v6: Lease6[] = [{ macaddr: server, ip6addrs: ['fd00::60', 'fd00::61'], hostname: 'server' }];
  const hints = {
    [repeater]: { name: 'server.lan', ipaddrs: ['192.168.1.50', '192.168.1.60'], ip6addrs: ['fd00::60'] },
    [server]: { name: 'server', ip6addrs: ['fd00::61'] },
  };
  const names = new Map([
    [repeater, 'server'],
    [server, 'server'],
  ]);
  const behind = frameAddressNamesFrom(hints, v4, v6, at(), names);
  const leasedTo = { mac: server, name: 'server' };
  assert.deepEqual(
    [...behind],
    [
      // not by the name of what's behind it
      ['192.168.1.50', { mac: repeater }],
      ['192.168.1.60', { mac: repeater, leasedTo }],
      ['fd00::60', { mac: repeater, leasedTo }],
      // and fd00::61 is nobody's: the lease alone doesn't put its MAC on the wire
    ],
  );
  assert.deepEqual(
    priorityDevices(behind).map((d) => [d.mac, d.leasedTo]),
    [
      [
        repeater,
        new Map([
          ['192.168.1.60', leasedTo],
          ['fd00::60', leasedTo],
        ]),
      ],
    ],
  );

  // joined to this router again: itself, with all its addresses
  const direct = frameAddressNamesFrom({}, v4, v6, at({ mac: server }), names);
  for (const ip of ['192.168.1.60', 'fd00::60', 'fd00::61'])
    assert.deepEqual(direct.get(ip), { mac: server, name: 'server' }, ip);
  // gone quiet, known by its lease alone: its own
  const quiet = frameAddressNamesFrom({}, v4, v6, at().slice(0, 1), names);
  for (const ip of ['192.168.1.60', 'fd00::60']) assert.deepEqual(quiet.get(ip), { mac: server, name: 'server' }, ip);
  // taken by a wired device, or its own elsewhere at the same moment: a conflict, with nobody behind anybody
  const elsewhere: Neighbor = { ip: '192.168.1.70', mac: server, dev: 'br-lan', state: 2, active: true };
  for (const neighbors of [at({ via_wifi: false }), [...at(), elsewhere]])
    assert.equal(frameAddressNamesFrom({}, v4, v6, neighbors, names).get('192.168.1.60')?.leasedTo, undefined);
});
