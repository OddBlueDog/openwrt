// A device's fixed addresses, one on each network: its host sections read as
// lines, what each edit writes (as uci would leave dhcp after it, read back
// as lines), sections LuCI made (several MACs, a name only, "ignore", a
// DHCPv6 host ID, a tag) left whole, and what each line says.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { Network } from '../src/features/clients/api.ts';
import {
  type AddressLine,
  addressLines,
  derivedHostid,
  editChanges,
  fixedAddresses,
  givenName,
  hostsOf,
  keepAddressChanges,
  lineNetwork,
  lineStates,
  moveReservation,
  rangeText,
  type ReserveContext,
  reservedIp,
  suggestAddress,
} from '../src/features/clients/reservations.ts';
import type { Section } from '../src/lib/api/uci.ts';
import { applied, section } from './uci-fixture.ts';

const MAC = '02:00:00:00:00:01';
const OTHER = '02:00:00:00:00:02';
const DOCK = '02:00:00:00:00:03';

const MAIN: Network = { name: 'lan', ip: '192.168.1.1', prefix: 24, label: 'Main network' };
const GUEST: Network = { name: 'guest', ip: '192.168.9.1', prefix: 24, label: 'Visitors' };
const CAMS: Network = { name: 'net1', ip: '10.20.0.1', prefix: 16, label: 'Cameras' };
const NETS = [MAIN, GUEST, CAMS];
const OFF: Network = { name: 'net2', ip: '192.168.40.1', prefix: 24, label: 'Workshop' };

/** The device's host sections after the changes, as uci leaves them. */
function after(before: Section[], changes: ReturnType<typeof editChanges>, mac = MAC): Section[] {
  return hostsOf(mac, applied({ dhcp: before }, changes)['dhcp'] ?? []);
}

/** A device's lines, as the sheet opens with them. */
const linesOf = (hosts: readonly Section[], mac = MAC): AddressLine[] => addressLines(hostsOf(mac, hosts), NETS);

/** A new line, as the sheet adds one. */
const added = (network: Network, ip: string): AddressLine => ({
  key: `new-${ip}`,
  section: undefined,
  network: network.name,
  ip,
});

// ---- reading ----

test('a device’s sections are those that list its MAC, in any case, one LuCI shared with another device too', () => {
  const hosts = [
    section('host', 'h1', { mac: MAC.toUpperCase(), ip: '192.168.1.20', name: 'tv' }),
    section('host', 'h2', { mac: [OTHER, MAC], ip: '192.168.9.20' }),
    // several MACs in one value, as older LuCI wrote them
    section('host', 'h3', { mac: `${DOCK} ${MAC}`, name: 'laptop' }),
    section('host', 'h4', { mac: OTHER, ip: '192.168.1.30' }),
    // a name-based one: no MAC
    section('host', 'h5', { name: 'printer', ip: '192.168.1.40' }),
    section('domain', 'd1', { name: 'nas', ip: '192.168.1.50' }),
  ];
  assert.deepEqual(
    hostsOf(MAC, hosts).map((h) => h['.name']),
    ['h1', 'h2', 'h3'],
  );
  assert.equal(givenName(hostsOf(MAC, hosts)), 'tv', 'the first section’s name');
  assert.equal(givenName([]), undefined);
});

test('lines come in the networks’ order, one on no network now last; a name only, or LuCI’s "ignore", isn’t one', () => {
  const hosts = [
    section('host', 'h1', { mac: MAC, ip: '10.20.5.5' }),
    section('host', 'h2', { mac: MAC, ip: '172.16.0.9' }),
    section('host', 'h3', { mac: MAC, ip: '192.168.9.20' }),
    section('host', 'h4', { mac: MAC, ip: '192.168.1.20', name: 'tv' }),
    section('host', 'h5', { mac: MAC, name: 'tv' }),
    section('host', 'h6', { mac: MAC, ip: 'ignore' }),
  ];
  assert.deepEqual(linesOf(hosts), [
    { key: 'h4', section: 'h4', network: 'lan', ip: '192.168.1.20' },
    { key: 'h3', section: 'h3', network: 'guest', ip: '192.168.9.20' },
    { key: 'h1', section: 'h1', network: 'net1', ip: '10.20.5.5' },
    { key: 'h2', section: 'h2', network: '', ip: '172.16.0.9' },
  ]);
  assert.deepEqual(fixedAddresses(hostsOf(MAC, hosts), NETS), ['192.168.1.20', '192.168.9.20', '10.20.5.5', '172.16.0.9']);
  assert.equal(reservedIp(hosts[5]), undefined);
  assert.equal(rangeText(CAMS), '10.20.0.0/16');
});

// ---- what an edit writes ----

test('a name alone: a section with no address, and saved again it never gets one', () => {
  let dhcp = applied({ dhcp: [] }, editChanges(MAC, [], { name: 'tv', reserve: false, lines: [added(MAIN, '192.168.1.50')] }));
  assert.deepEqual(dhcp['dhcp'], [section('host', 'cfg0', { mac: MAC, name: 'tv', dns: '1' })]);
  const hosts = hostsOf(MAC, dhcp['dhcp'] ?? []);
  dhcp = applied(dhcp, editChanges(MAC, hosts, { name: 'living-room-tv', reserve: false, lines: linesOf(hosts) }));
  assert.deepEqual(dhcp['dhcp'], [section('host', 'cfg0', { mac: MAC, name: 'living-room-tv', dns: '1' })]);
});

test('the first fixed address goes on the section that names it, as the page always did; switched off, the name stays', () => {
  const named = [section('host', 'h1', { mac: MAC, name: 'tv', dns: '1' })];
  const on = editChanges(MAC, named, { name: 'tv', reserve: true, lines: [added(MAIN, '192.168.1.50')] });
  assert.deepEqual(on, [{ op: 'set', config: 'dhcp', section: 'h1', values: { ip: '192.168.1.50' } }]);
  const hosts = after(named, on);
  const off = editChanges(MAC, hosts, { name: 'tv', reserve: false, lines: linesOf(hosts) });
  assert.deepEqual(after(hosts, off), [section('host', 'h1', { mac: MAC, name: 'tv', dns: '1' })]);
});

test('no name and no fixed address: the section goes, or none is made', () => {
  const hosts = [section('host', 'h1', { mac: MAC, name: 'tv', ip: '192.168.1.20' })];
  assert.deepEqual(editChanges(MAC, hosts, { name: '', reserve: false, lines: linesOf(hosts) }), [
    { op: 'delete', config: 'dhcp', section: 'h1' },
  ]);
  assert.deepEqual(editChanges(MAC, [], { name: '', reserve: false, lines: [] }), []);
});

test('a new device with an address on two networks: a section each, its name in DNS on each, one DHCPv6 host ID', () => {
  const changes = editChanges(MAC, [], {
    name: 'nas',
    reserve: true,
    lines: [added(MAIN, '192.168.1.20'), added(GUEST, '192.168.9.48')],
  });
  // the host ID odhcpd would take from the main network's address (…1.20 → 0x20), on both
  assert.deepEqual(changes, [
    {
      op: 'add',
      config: 'dhcp',
      type: 'host',
      values: { mac: MAC, name: 'nas', dns: '1', ip: '192.168.1.20', hostid: '20' },
    },
    {
      op: 'add',
      config: 'dhcp',
      type: 'host',
      values: { mac: MAC, name: 'nas', dns: '1', ip: '192.168.9.48', hostid: '20' },
    },
  ]);
  assert.deepEqual(
    linesOf(after([], changes)).map((l) => [l.network, l.ip]),
    [
      ['lan', '192.168.1.20'],
      ['guest', '192.168.9.48'],
    ],
  );
});

test('an address on another network: a new section copies what describes the device, not what LuCI set for one network', () => {
  const first = section('host', 'h1', {
    mac: MAC,
    name: 'tv',
    ip: '192.168.1.20',
    dns: '1',
    hostid: '20',
    duid: '000100012a3b4c5d020000000001',
    broadcast: '1',
    leasetime: 'infinite',
    tag: 'nodns',
    match_tag: 'known',
    networkid: 'tvs',
    instance: 'main',
  });
  const changes = editChanges(MAC, [first], {
    name: 'tv',
    reserve: true,
    lines: [...linesOf([first]), added(GUEST, '192.168.9.20')],
  });
  assert.deepEqual(changes, [
    {
      op: 'add',
      config: 'dhcp',
      type: 'host',
      values: {
        mac: MAC,
        name: 'tv',
        dns: '1',
        hostid: '20',
        duid: '000100012a3b4c5d020000000001',
        broadcast: '1',
        leasetime: 'infinite',
        ip: '192.168.9.20',
      },
    },
  ]);
  // a first section without dns: none on the new one either (and the host ID written on both)
  const plain = section('host', 'h1', { mac: MAC, ip: '192.168.1.20' });
  assert.deepEqual(
    editChanges(MAC, [plain], { name: '', reserve: true, lines: [...linesOf([plain]), added(GUEST, '192.168.9.20')] }),
    [
      { op: 'add', config: 'dhcp', type: 'host', values: { mac: MAC, ip: '192.168.9.20', hostid: '20' } },
      { op: 'set', config: 'dhcp', section: 'h1', values: { hostid: '20' } },
    ],
  );
});

test('odhcpd folds one MAC’s sections into one: they get one DHCPv6 host ID, the main network’s', () => {
  // as LuCI or an earlier version left them: odhcpd would take 0x20 from one and 0x48 from the other
  const luci = [
    section('host', 'h1', { mac: MAC, name: 'tv', ip: '192.168.1.20' }),
    section('host', 'h2', { mac: MAC, name: 'tv', ip: '192.168.9.48' }),
  ];
  assert.deepEqual(editChanges(MAC, luci, { name: 'tv', reserve: true, lines: linesOf(luci) }), [
    { op: 'set', config: 'dhcp', section: 'h1', values: { hostid: '20' } },
    { op: 'set', config: 'dhcp', section: 'h2', values: { hostid: '20' } },
  ]);
  // one LuCI gave one of them: that one, on the others too (0x30 written 30 or 0x30 is one host ID)
  const given = [
    luci[0] ?? section('host', 'x'),
    section('host', 'h2', { mac: MAC, name: 'tv', ip: '192.168.9.48', hostid: '0x30' }),
  ];
  assert.deepEqual(editChanges(MAC, given, { name: 'tv', reserve: true, lines: linesOf(given) }), [
    { op: 'set', config: 'dhcp', section: 'h1', values: { hostid: '0x30' } },
  ]);
  // one section: odhcpd has nothing to fold, nothing written
  assert.deepEqual(
    editChanges(MAC, [luci[0] ?? section('host', 'x')], { name: 'tv', reserve: true, lines: linesOf(luci.slice(0, 1)) }),
    [],
  );
  // a section shared with another MAC is another entry for odhcpd: left alone
  const dock = section('host', 'h3', { mac: [DOCK, MAC], name: 'tv', ip: '10.20.0.30' });
  assert.deepEqual(
    editChanges(MAC, [luci[0] ?? section('host', 'x'), dock], {
      name: 'tv',
      reserve: true,
      lines: linesOf([luci[0] ?? section('host', 'x'), dock]),
    }),
    [],
  );
  assert.equal(derivedHostid('192.168.1.148'), '148');
  assert.equal(derivedHostid('192.168.1.5'), '5');
  assert.equal(derivedHostid(undefined), '0');
});

test('a name-only section is never left after an address section: dnsmasq would try it first', () => {
  // two of its own with just a name, one new address: the last takes it (the first, before it, is tried after it),
  // and both get the host ID, as odhcpd folds them into one
  const named = [section('host', 'a', { mac: MAC, name: 'tv' }), section('host', 'b', { mac: MAC, name: 'tv' })];
  assert.deepEqual(editChanges(MAC, named, { name: 'tv', reserve: true, lines: [added(MAIN, '192.168.1.20')] }), [
    { op: 'set', config: 'dhcp', section: 'b', values: { ip: '192.168.1.20', hostid: '20' } },
    { op: 'set', config: 'dhcp', section: 'a', values: { hostid: '20' } },
  ]);
  // as LuCI may leave them: an address, then a name only: that one goes, its name on the address's section
  const after1 = [
    section('host', 'a', { mac: MAC, ip: '192.168.1.20' }),
    section('host', 'b', { mac: MAC, name: 'tv', dns: '1' }),
  ];
  assert.deepEqual(editChanges(MAC, after1, { name: 'tv', reserve: true, lines: linesOf(after1) }), [
    { op: 'set', config: 'dhcp', section: 'a', values: { name: 'tv' } },
    { op: 'delete', config: 'dhcp', section: 'b' },
  ]);
  // one holding more than a name (a tag) is LuCI's to sort out: left (with the host ID odhcpd needs the same on both)
  const tagged = [
    section('host', 'a', { mac: MAC, name: 'tv', ip: '192.168.1.20' }),
    section('host', 'b', { mac: MAC, name: 'tv', tag: 'x' }),
  ];
  assert.deepEqual(editChanges(MAC, tagged, { name: 'tv', reserve: true, lines: linesOf(tagged) }), [
    { op: 'set', config: 'dhcp', section: 'a', values: { hostid: '20' } },
    { op: 'set', config: 'dhcp', section: 'b', values: { hostid: '20' } },
  ]);
});

const TWO = [
  section('host', 'h1', { mac: MAC, name: 'tv', dns: '1', ip: '192.168.1.20', hostid: '20' }),
  section('host', 'h2', { mac: MAC, name: 'tv', dns: '1', ip: '192.168.9.48', hostid: '20' }),
];

test('nothing changed: nothing written', () => {
  assert.deepEqual(editChanges(MAC, TWO, { name: 'tv', reserve: true, lines: linesOf(TWO) }), []);
});

test('one line’s address changed: only its section', () => {
  const lines = linesOf(TWO).map((l) => (l.network === 'guest' ? { ...l, ip: '192.168.9.49' } : l));
  assert.deepEqual(editChanges(MAC, TWO, { name: 'tv', reserve: true, lines }), [
    { op: 'set', config: 'dhcp', section: 'h2', values: { ip: '192.168.9.49' } },
  ]);
});

test('one line removed: only its section goes', () => {
  const lines = linesOf(TWO).filter((l) => l.network !== 'guest');
  assert.deepEqual(editChanges(MAC, TWO, { name: 'tv', reserve: true, lines }), [
    { op: 'delete', config: 'dhcp', section: 'h2' },
  ]);
});

test('renamed: every one of its sections', () => {
  assert.deepEqual(editChanges(MAC, TWO, { name: 'lounge-tv', reserve: true, lines: linesOf(TWO) }), [
    { op: 'set', config: 'dhcp', section: 'h1', values: { name: 'lounge-tv' } },
    { op: 'set', config: 'dhcp', section: 'h2', values: { name: 'lounge-tv' } },
  ]);
  // emptied: off them all
  assert.deepEqual(editChanges(MAC, TWO, { name: '', reserve: true, lines: linesOf(TWO) }), [
    { op: 'unset', config: 'dhcp', section: 'h1', options: ['name'] },
    { op: 'unset', config: 'dhcp', section: 'h2', options: ['name'] },
  ]);
});

test('switched off: every address goes, the name stays on the first section', () => {
  const changes = editChanges(MAC, TWO, { name: 'tv', reserve: false, lines: linesOf(TWO) });
  // the host ID the page wrote for the addresses goes with them
  assert.deepEqual(changes, [
    { op: 'unset', config: 'dhcp', section: 'h1', options: ['ip', 'hostid'] },
    { op: 'delete', config: 'dhcp', section: 'h2' },
  ]);
  assert.deepEqual(after(TWO, changes), [section('host', 'h1', { mac: MAC, name: 'tv', dns: '1' })]);
  // with no name, both go
  assert.deepEqual(editChanges(MAC, TWO, { name: '', reserve: false, lines: linesOf(TWO) }), [
    { op: 'delete', config: 'dhcp', section: 'h1' },
    { op: 'delete', config: 'dhcp', section: 'h2' },
  ]);
});

test('switched off with a DHCPv6 host ID LuCI gave it: that section stays, without its address', () => {
  const hosts = [
    section('host', 'h1', { mac: MAC, ip: '192.168.1.20' }),
    section('host', 'h2', { mac: MAC, ip: '192.168.9.48', hostid: 'beef' }),
  ];
  assert.deepEqual(after(hosts, editChanges(MAC, hosts, { name: '', reserve: false, lines: linesOf(hosts) })), [
    section('host', 'h2', { mac: MAC, hostid: 'beef' }),
  ]);
  // one that's only what odhcpd would take from its address (as this page writes them) goes with the addresses
  const written = [
    section('host', 'h1', { mac: MAC, name: 'tv', ip: '192.168.1.20', hostid: '20' }),
    section('host', 'h2', { mac: MAC, name: 'tv', ip: '192.168.9.48', hostid: '20' }),
  ];
  assert.deepEqual(after(written, editChanges(MAC, written, { name: 'tv', reserve: false, lines: linesOf(written) })), [
    section('host', 'h1', { mac: MAC, name: 'tv' }),
  ]);
  assert.deepEqual(after(written, editChanges(MAC, written, { name: '', reserve: false, lines: linesOf(written) })), []);
});

test('a section shared with another MAC (one laptop on and off its dock) stays theirs', () => {
  const shared = [section('host', 'h1', { mac: [DOCK, MAC], name: 'laptop', ip: '192.168.1.20' })];
  const lines = linesOf(shared);
  // its address changed: the dock keeps the shared one, this device gets its own
  const moved = editChanges(MAC, shared, {
    name: 'laptop',
    reserve: true,
    lines: lines.map((l) => ({ ...l, ip: '192.168.1.21' })),
  });
  const dhcp = applied({ dhcp: shared }, moved)['dhcp'] ?? [];
  assert.deepEqual(dhcp, [
    section('host', 'h1', { mac: [DOCK], name: 'laptop', ip: '192.168.1.20' }),
    section('host', 'cfg1', { mac: MAC, name: 'laptop', ip: '192.168.1.21' }),
  ]);
  // switched off: the dock keeps the address and the name; this device keeps the name on a section of its own
  const off = applied({ dhcp: shared }, editChanges(MAC, shared, { name: 'laptop', reserve: false, lines }))['dhcp'] ?? [];
  assert.deepEqual(off, [
    section('host', 'h1', { mac: [DOCK], name: 'laptop', ip: '192.168.1.20' }),
    section('host', 'cfg1', { mac: MAC, name: 'laptop', dns: '1' }),
  ]);
  // renamed: the entry is one, so the dock's name too
  assert.deepEqual(editChanges(MAC, shared, { name: 'work-laptop', reserve: true, lines }), [
    { op: 'set', config: 'dhcp', section: 'h1', values: { name: 'work-laptop' } },
  ]);
  // a shared name and nothing else, emptied: this device leaves it, the dock keeps it
  const named = [section('host', 'h1', { mac: [DOCK, MAC], name: 'laptop' })];
  assert.deepEqual(editChanges(MAC, named, { name: '', reserve: false, lines: [] }), [
    { op: 'set', config: 'dhcp', section: 'h1', values: { mac: [DOCK] } },
  ]);
});

test('a line on a shared section removed, another kept: the dock keeps its address, this device its own', () => {
  const hosts = [
    section('host', 'h1', { mac: [DOCK, MAC], name: 'laptop', ip: '192.168.1.20' }),
    section('host', 'h2', { mac: MAC, name: 'laptop', ip: '192.168.9.20' }),
  ];
  const lines = linesOf(hosts).filter((l) => l.network !== 'lan');
  assert.deepEqual(editChanges(MAC, hosts, { name: 'laptop', reserve: true, lines }), [
    { op: 'set', config: 'dhcp', section: 'h1', values: { mac: [DOCK] } },
  ]);
});

test('LuCI’s "ignore" is left as it is, its name kept up to date', () => {
  const hosts = [section('host', 'h1', { mac: MAC, name: 'tv', ip: 'ignore' })];
  assert.deepEqual(editChanges(MAC, hosts, { name: 'tv2', reserve: false, lines: [] }), [
    { op: 'set', config: 'dhcp', section: 'h1', values: { name: 'tv2' } },
  ]);
  assert.deepEqual(editChanges(MAC, hosts, { name: '', reserve: false, lines: [] }), [
    { op: 'unset', config: 'dhcp', section: 'h1', options: ['name'] },
  ]);
});

test('a line whose network went, changed to an address on a network: the same section', () => {
  const hosts = [section('host', 'h1', { mac: MAC, ip: '172.16.0.9' })];
  const lines = linesOf(hosts).map((l) => ({ ...l, ip: '192.168.9.9' }));
  assert.deepEqual(editChanges(MAC, hosts, { name: '', reserve: true, lines }), [
    { op: 'set', config: 'dhcp', section: 'h1', values: { ip: '192.168.9.9' } },
  ]);
});

// ---- what each line says ----

const DEVICES: ReserveContext['devices'] = [
  { mac: MAC, name: 'tv', leases: ['192.168.1.120'], now: '192.168.1.120', online: true },
  { mac: OTHER, name: 'nas', leases: [], now: undefined, online: false },
  { mac: DOCK, name: 'laptop', leases: ['192.168.9.140'], now: '192.168.9.140', online: false },
  { mac: '02:00:00:00:00:04', name: undefined, leases: [], now: '10.20.0.77', online: true },
];
const HOSTS = [
  section('host', 'h1', { mac: MAC, name: 'tv', ip: '192.168.1.20' }),
  section('host', 'h2', { mac: MAC, name: 'tv', ip: '172.16.0.9' }),
  section('host', 'h3', { mac: OTHER, name: 'nas', ip: '192.168.1.30' }),
  section('host', 'h4', { name: 'printer', ip: '192.168.9.30' }),
  section('host', 'h5', { mac: [DOCK, MAC], ip: '10.20.0.30' }),
];
const CTX: ReserveContext = { networks: NETS, unserved: [OFF], hosts: HOSTS, devices: DEVICES };
const ON_MAIN = { now: '192.168.1.120', online: true };

/** The states of these lines for the device MAC. */
const said = (lines: AddressLine[], ctx = CTX): ReturnType<typeof lineStates> => lineStates(MAC, lines, ctx, ON_MAIN);
const one = (l: AddressLine, ctx = CTX): ReturnType<typeof lineStates>[number] => said([l], ctx)[0] ?? {};

test('a line’s address must be on its network: not the router’s, not the network’s own or broadcast address', () => {
  assert.deepEqual(one(added(GUEST, '192.168.9.50')), {
    note: 'It’s on Main network now: it gets this address once it joins Visitors.',
  });
  assert.deepEqual(one(added(GUEST, '')), { error: 'Type an address on Visitors.' });
  assert.deepEqual(one(added(GUEST, '192.168.9')), { error: 'Type an address on Visitors (192.168.9.0/24).' });
  assert.deepEqual(one(added(GUEST, '192.168.9.1')), { error: 'That’s the router’s own address.' });
  assert.deepEqual(
    one(added(GUEST, '192.168.40.1')),
    { error: 'That’s the router’s own address.' },
    'on a network with DHCP off too',
  );
  assert.deepEqual(one(added(GUEST, '192.168.9.0')), {
    error: 'That’s the network’s own address (192.168.9.0/24): no device can have it.',
  });
  assert.deepEqual(one(added(GUEST, '192.168.9.255')), {
    error: 'That’s the network’s broadcast address: no device can have it.',
  });
  assert.deepEqual(one(added(GUEST, '192.168.1.50')), {
    error: 'That’s an address on Main network: this one is for Visitors (192.168.9.0/24).',
  });
  assert.deepEqual(one(added(GUEST, '172.16.0.5')), { error: 'Use an address on Visitors (192.168.9.0/24).' });
});

test('an address with a leading zero is refused: the router can’t read it, and dnsmasq wouldn’t start', () => {
  assert.deepEqual(one(added(GUEST, '192.168.9.020')), { error: 'Write it without leading zeros: 192.168.9.20.' });
  assert.deepEqual(one(added(MAIN, '192.168.1.01')), { error: 'Write it without leading zeros: 192.168.1.1.' });
  assert.deepEqual(one(added(MAIN, '192.168.01.20')), { error: 'Write it without leading zeros: 192.168.1.20.' });
  // one LuCI saved that way too: it's a line, and it says so
  const luci = [section('host', 'h9', { mac: MAC, ip: '192.168.1.050' })];
  assert.deepEqual(linesOf(luci), [{ key: 'h9', section: 'h9', network: 'lan', ip: '192.168.1.050' }]);
  assert.deepEqual(one({ key: 'h9', section: 'h9', network: 'lan', ip: '192.168.1.050' }, { ...CTX, hosts: luci }), {
    error: 'Write it without leading zeros: 192.168.1.50.',
  });
  // 0 itself is a number
  assert.deepEqual(one(added(CAMS, '10.20.0.40')), {
    note: 'It’s on Main network now: it gets this address once it joins Cameras.',
  });
});

test('one address per network, and none another device’s, a name-based section’s or a shared one’s', () => {
  const lines = [added(MAIN, '192.168.1.21'), added(MAIN, '192.168.1.22')];
  assert.deepEqual(said(lines), [{}, { error: 'One address per network: it has 192.168.1.21 on Main network already.' }]);
  assert.deepEqual(one(added(MAIN, '192.168.1.30')), { error: 'Already reserved for nas.' });
  assert.deepEqual(one(added(GUEST, '192.168.9.30')), { error: 'Already reserved for printer.' });
  // its own section, taken off and typed again on a new line: it goes, so it's free
  assert.deepEqual(one(added(MAIN, '192.168.1.20')), {});
  // shared with the dock: the dock keeps it, so it's not free
  assert.deepEqual(one(added(CAMS, '10.20.0.30')), { error: 'Already reserved for laptop.' });
  // its own line on the shared section, unchanged: fine
  assert.deepEqual(one({ key: 'h5', section: 'h5', network: 'net1', ip: '10.20.0.30' }), {
    note: 'It’s on Main network now: it gets this address once it joins Cameras.',
  });
});

test('another device using the address now: a warning, not an error', () => {
  assert.deepEqual(one(added(GUEST, '192.168.9.140')), {
    warning: 'laptop is using this address now: this device gets it once laptop lets it go.',
  });
  assert.deepEqual(one(added(CAMS, '10.20.0.77')), {
    warning: '02:00:00:00:00:04 is using this address now: this device gets it once 02:00:00:00:00:04 lets it go.',
  });
  // its own lease isn't another's
  assert.deepEqual(one(added(MAIN, '192.168.1.120')), {});
});

test('a line whose network went: a warning as the router has it, an error once changed to no network', () => {
  const stale = { key: 'h2', section: 'h2', network: '', ip: '172.16.0.9' };
  assert.deepEqual(one(stale), {
    warning: 'None of your networks has this address any more, so this does nothing: change it, or remove it.',
  });
  const off = [...HOSTS, section('host', 'h6', { mac: MAC, ip: '192.168.40.9' })];
  assert.deepEqual(one({ key: 'h6', section: 'h6', network: '', ip: '192.168.40.9' }, { ...CTX, hosts: off }), {
    warning: 'Workshop doesn’t hand out addresses (its DHCP is off), so this does nothing for now.',
  });
  assert.deepEqual(one({ ...stale, ip: '172.16.0.10' }), {
    error: 'Use an address on one of your networks (192.168.1.0/24, 192.168.9.0/24 or 10.20.0.0/16).',
  });
  // onto a network with no line yet: fine; onto one that has one: one per network
  assert.deepEqual(said([added(MAIN, '192.168.1.21'), { ...stale, ip: '192.168.9.9' }]), [
    {},
    { note: 'It’s on Main network now: it gets this address once it joins Visitors.' },
  ]);
  assert.deepEqual(said([added(MAIN, '192.168.1.21'), { ...stale, ip: '192.168.1.9' }])[1], {
    error: 'One address per network: it has 192.168.1.21 on Main network already.',
  });
});

test('with only the main network, the messages say “your network”, as before', () => {
  const ctx: ReserveContext = { ...CTX, networks: [MAIN], unserved: [] };
  assert.deepEqual(one(added(MAIN, '10.0.0.5'), ctx), { error: 'Use an address in your network (192.168.1.0/24).' });
  assert.deepEqual(one(added(MAIN, ''), ctx), { error: 'Type the address it should always get.' });
  assert.deepEqual(one(added(MAIN, 'x'), ctx), { error: 'Type an address such as 192.168.1.20.' });
});

test('a new line starts with the address it has there, else the same host number as its other one, if that’s free', () => {
  const lines = [added(MAIN, '192.168.1.20')];
  // on the main network now: its address there
  assert.equal(suggestAddress(MAIN, MAC, [], ON_MAIN, CTX), '192.168.1.120');
  // …1.20 → …9.20
  assert.equal(suggestAddress(GUEST, MAC, lines, ON_MAIN, CTX), '192.168.9.20');
  // …1.30 on a /16
  assert.equal(suggestAddress(CAMS, MAC, [added(MAIN, '192.168.1.31')], ON_MAIN, CTX), '10.20.0.31');
  // taken (the printer's): then the one it has now's host number
  assert.equal(suggestAddress(GUEST, MAC, [added(MAIN, '192.168.1.30')], ON_MAIN, CTX), '192.168.9.120');
  // in use by the laptop now, and nothing else to go by: none
  assert.equal(suggestAddress(GUEST, MAC, [added(MAIN, '192.168.1.140')], { now: undefined }, CTX), '');
});

test('whatever the sheet lets through, no address ends up in two host sections (dnsmasq wouldn’t start)', () => {
  // a small deterministic generator: the device's sections (its own, shared, name-only), others', and edits
  let seed = 7;
  const rand = (n: number): number => {
    seed = (seed * 1103515245 + 12345) % 2147483648;
    return seed % n;
  };
  const pool = ['192.168.1.20', '192.168.1.21', '192.168.9.20', '192.168.9.21', '10.20.0.20', '172.16.0.9'];
  const pick = (): string => pool[rand(pool.length)] ?? '192.168.1.20';
  let checked = 0;
  for (let run = 0; run < 3000; run += 1) {
    const hosts: Section[] = [];
    const sections = 1 + rand(4);
    for (let i = 0; i < sections; i += 1) {
      const kind = rand(5);
      const mac = kind === 0 ? [MAC, DOCK] : kind === 1 ? OTHER : kind === 2 ? [OTHER, DOCK] : MAC;
      const ip = kind === 4 && rand(2) === 0 ? undefined : pick();
      hosts.push(section('host', `s${String(i)}`, { mac, name: 'x', ...(ip === undefined ? {} : { ip }) }));
    }
    // a config dnsmasq runs with: no address twice to begin with
    const before = hosts.flatMap((h) => (reservedIp(h) === undefined ? [] : [reservedIp(h)]));
    if (new Set(before).size !== before.length) continue;
    // the sheet's lines: its own lines, some changed or taken off, maybe one added on a network it has none on
    const mine = hostsOf(MAC, hosts);
    let lines = linesOf(hosts).flatMap((l) => (rand(4) === 0 ? [] : [rand(3) === 0 ? { ...l, ip: pick() } : l]));
    const free = NETS.filter((n) => !lines.some((l) => lineNetwork(l, NETS)?.name === n.name));
    const to = free[rand(free.length + 1)];
    if (to !== undefined) lines = [...lines, added(to, pick())];
    const ctx: ReserveContext = { ...CTX, hosts };
    if (lineStates(MAC, lines, ctx, ON_MAIN).some((s) => s.error !== undefined)) continue;
    const result = applied({ dhcp: hosts }, editChanges(MAC, mine, { name: 'x', reserve: true, lines }))['dhcp'] ?? [];
    const ips = result.flatMap((h) => (reservedIp(h) === undefined ? [] : [reservedIp(h)]));
    assert.equal(new Set(ips).size, ips.length, `run ${String(run)}: ${JSON.stringify(result)}`);
    checked += 1;
  }
  assert.ok(checked > 300, `only ${String(checked)} saves passed the checks`);
});

// From the review before the merge (2026-12-08): each case that went wrong before its fix.

test('a line removed takes its section, not the device’s name: the name moves to a section that stays', () => {
  // as LuCI leaves a device: the name on one section only
  const hosts = [
    section('host', 'h1', { mac: MAC, ip: '192.168.1.20' }),
    section('host', 'h2', { mac: MAC, name: 'tv', dns: '1', ip: '192.168.9.48' }),
  ];
  const [main] = linesOf(hosts);
  assert.ok(main !== undefined);
  // saved without a rename, as the sheet does when its name wasn't touched
  const left = after(hosts, editChanges(MAC, hosts, { name: undefined, reserve: true, lines: [main] }));
  assert.deepEqual(
    left.map((h) => [h['.name'], h['ip'], h['name'], h['dns']]),
    [['h1', '192.168.1.20', 'tv', '1']],
  );
  // on a section shared with its dock: the dock keeps the section, this device the name
  const shared = [
    section('host', 'h1', { mac: MAC, ip: '192.168.1.20' }),
    section('host', 'h2', { mac: [DOCK, MAC], name: 'laptop', ip: '192.168.9.48' }),
  ];
  const [first] = linesOf(shared);
  assert.ok(first !== undefined);
  const changes = editChanges(MAC, shared, { name: undefined, reserve: true, lines: [first] });
  assert.deepEqual(
    after(shared, changes).map((h) => [h['.name'], h['name']]),
    [['h1', 'laptop']],
  );
  assert.deepEqual(
    after(shared, changes, DOCK).map((h) => [h['.name'], h['name'], h['ip']]),
    [['h2', 'laptop', '192.168.9.48']],
  );
  // a section that stays with a name of its own keeps it
  const two = [
    section('host', 'h1', { mac: MAC, name: 'tv-main', ip: '192.168.1.20' }),
    section('host', 'h2', { mac: MAC, name: 'tv-guest', ip: '192.168.9.48' }),
  ];
  const [, guest] = linesOf(two);
  assert.ok(guest !== undefined);
  assert.deepEqual(
    after(two, editChanges(MAC, two, { name: undefined, reserve: true, lines: [guest] })).map((h) => h['name']),
    ['tv-guest'],
  );
});

test('a DHCPv6 host ID LuCI put on a section of its own survives a save: it moves to the address’s section', () => {
  // a static lease, then one with only an IPv6 suffix: odhcpd folds the two, the last one's host ID winning
  const hosts = [section('host', 'h1', { mac: MAC, ip: '192.168.1.20' }), section('host', 'h2', { mac: MAC, hostid: 'beef' })];
  const lines = linesOf(hosts);
  // any save, even one that changes nothing here (a speed limit, a port forward's Keep this address)
  const left = after(hosts, editChanges(MAC, hosts, { name: undefined, reserve: true, lines }));
  assert.deepEqual(
    left.map((h) => [h['.name'], h['ip'], h['hostid']]),
    [['h1', '192.168.1.20', 'beef']],
  );
});

test('switched off, a name-only section loses the host ID this page gave it, and keeps one LuCI set', () => {
  // as this page leaves a device with a name-only section before its address: one host ID on both
  const ours = [
    section('host', 'h1', { mac: MAC, name: 'tv', hostid: '20', duid: '0001' }),
    section('host', 'h2', { mac: MAC, name: 'tv', ip: '192.168.1.20', hostid: '20' }),
  ];
  const off = after(ours, editChanges(MAC, ours, { name: undefined, reserve: false, lines: [] }));
  assert.deepEqual(
    off.map((h) => [h['.name'], h['name'], h['ip'], h['hostid']]),
    [['h1', 'tv', undefined, undefined]],
  );
  const luci = [
    section('host', 'h1', { mac: MAC, name: 'tv', hostid: 'beef', duid: '0001' }),
    section('host', 'h2', { mac: MAC, name: 'tv', ip: '192.168.1.20', hostid: 'beef' }),
  ];
  assert.deepEqual(
    after(luci, editChanges(MAC, luci, { name: undefined, reserve: false, lines: [] })).map((h) => h['hostid']),
    ['beef'],
  );
});

test('Keep this address with two sections on one network (LuCI’s): the one dnsmasq uses, the last, takes it', () => {
  const hosts = [
    section('host', 'h1', { mac: MAC, ip: '192.168.1.20' }),
    section('host', 'h2', { mac: MAC, ip: '192.168.1.21' }),
  ];
  const left = after(hosts, keepAddressChanges(MAC, hosts, '192.168.1.55', NETS));
  assert.deepEqual(
    left.map((h) => [h['.name'], h['ip']]),
    [
      ['h1', '192.168.1.20'],
      ['h2', '192.168.1.55'],
    ],
  );
});

test('sections LuCI gave different host IDs: the one odhcpd uses now (the last’s) becomes every section’s', () => {
  const set = [
    section('host', 'h1', { mac: MAC, ip: '192.168.1.20', hostid: 'aa' }),
    section('host', 'h2', { mac: MAC, ip: '192.168.9.48', hostid: 'bb' }),
  ];
  assert.deepEqual(
    after(set, editChanges(MAC, set, { name: 'tv', reserve: true, lines: linesOf(set) })).map((h) => h['hostid']),
    ['bb', 'bb'],
  );
});

const MOVE_IP = '192.168.1.35';
const SOURCE = section('host', 'workstation', { mac: MAC, ip: MOVE_IP, name: 'desktop', dns: '1' });
const MOVE = { key: 'workstation', section: 'workstation', network: 'lan', ip: MOVE_IP };

test('moving one address to a typed MAC keeps names, unrelated reservations and per-device options on their owners', () => {
  const dest = 'aa:bb:cc:dd:ee:ac';
  const hosts = [
    SOURCE,
    section('host', 'office', { mac: MAC, ip: '192.168.9.10', name: 'desktop', leasetime: '2h', tag: 'lab' }),
    section('host', 'laptop', { mac: dest, name: 'laptop', duid: '0003', hostid: 'a6', tag: 'x' }),
    section('host', 'printer', { mac: DOCK, name: 'printer', ip: '192.168.1.222' }),
  ];
  const plan = moveReservation(MAC, MOVE, ' AA-BB-CC-DD-EE-AC ', { ...CTX, hosts, devices: [] });
  assert.equal(plan.error, undefined);
  assert.ok(plan.changes.every((c) => c.config === 'dhcp'));
  const saved = applied({ dhcp: hosts }, plan.changes)['dhcp'] ?? [];
  assert.deepEqual(fixedAddresses(hostsOf(MAC, saved), NETS), ['192.168.9.10']);
  assert.deepEqual(fixedAddresses(hostsOf(dest, saved), NETS), [MOVE_IP]);
  assert.equal(givenName(hostsOf(MAC, saved)), 'desktop');
  assert.equal(givenName(hostsOf(dest, saved)), 'laptop');
  assert.deepEqual(hostsOf(DOCK, saved), [hosts[3]]);
  assert.equal(hostsOf(dest, saved)[0]?.['hostid'], 'a6');
  assert.equal(hostsOf(dest, saved)[0]?.['tag'], 'x');
  assert.equal(hostsOf(dest, saved)[0]?.['duid'], '0003');
  assert.equal(hostsOf(MAC, saved)[0]?.['leasetime'], '2h');
  assert.equal(hostsOf(MAC, saved)[0]?.['tag'], 'lab');
  assert.equal(saved.filter((h) => h['ip'] === MOVE_IP).length, 1);
  assert.equal(moveReservation(MAC, MOVE, dest, { ...CTX, hosts: saved }).changes.length, 0);
});

test('moving a reservation does not move the name, IPv6 identity or speed limit and never drops the current lease', () => {
  const hosts = [section('host', 'workstation', { mac: MAC, ip: MOVE_IP, name: 'desktop', duid: '1234', hostid: 'cafe' })];
  const device = { mac: MAC, name: 'desktop', leases: [MOVE_IP], now: MOVE_IP, online: true };
  const plan = moveReservation(MAC, MOVE, OTHER, { ...CTX, hosts, devices: [device] });
  assert.match(plan.warning ?? '', /old device/);
  assert.deepEqual(plan.changes, [
    { op: 'unset', config: 'dhcp', section: 'workstation', options: ['ip'] },
    { op: 'add', config: 'dhcp', type: 'host', values: { mac: OTHER, dns: '1', ip: MOVE_IP } },
  ]);
  assert.deepEqual(
    moveReservation(MAC, MOVE, OTHER, { ...CTX, hosts, devices: [{ ...device, mac: OTHER }] }).changes,
    plan.changes,
  );
});

test('a move refuses stale, invalid, shared and conflicting records with no partial writes', () => {
  const ctx = { ...CTX, hosts: [SOURCE], devices: [] };
  for (const raw of ['', MAC, '00:00:00:00:00:00', '03:20:20:20:20:20', 'bad', 'ff:ff:ff:ff:ff:ff', '11:22']) {
    assert.deepEqual(moveReservation(MAC, MOVE, raw, ctx).changes, []);
  }
  const variants = [
    { ...ctx, hosts: [] },
    { ...ctx, hosts: [section('host', 'workstation', { mac: DOCK, ip: MOVE_IP })] },
    { ...ctx, hosts: [section('host', 'workstation', { mac: MAC, ip: '192.168.1.36' })] },
    { ...ctx, hosts: [section('host', 'workstation', { mac: [MAC, DOCK], ip: MOVE_IP })] },
    { ...ctx, hosts: [SOURCE, section('host', 't', { mac: OTHER, ip: 'ignore' })] },
    { ...ctx, hosts: [SOURCE, section('host', 't', { mac: OTHER, ip: '192.168.1.44' })] },
    { ...ctx, hosts: [SOURCE, section('host', 't', { mac: DOCK, ip: MOVE_IP })] },
    { ...ctx, hosts: [SOURCE, section('host', 't', { mac: [DOCK, OTHER], ip: '192.168.9.6' })] },
    { ...ctx, lanDhcp: false },
    { ...ctx, networks: [GUEST] },
    { ...ctx, devices: [{ name: 'another', mac: DOCK, now: MOVE_IP, online: true, leases: [] }] },
  ];
  for (const c of variants) {
    const plan = moveReservation(MAC, MOVE, OTHER, c);
    assert.deepEqual(plan.changes, []);
    assert.ok(plan.error !== undefined);
  }
});

test('moving one of several addresses must not silently remove custom DHCP options or an IPv6 identity', () => {
  const main = (options: Record<string, string>) =>
    section('host', 'workstation', { mac: MAC, name: 'desktop', ip: MOVE_IP, ...options });
  const guest = section('host', 'guest', { mac: MAC, name: 'desktop', ip: '192.168.9.35', hostid: '35' });
  for (const extra of [{ tag: 'media' }, { duid: '012345' }, { leasetime: '14h' }, { hostid: 'cafe' }]) {
    const hosts = [main(extra), guest];
    const plan = moveReservation(MAC, MOVE, OTHER, { ...CTX, hosts, devices: [] });
    assert.match(plan.error ?? '', /LuCI/);
    assert.deepEqual(plan.changes, []);
  }
  const hosts = [main({ hostid: '35' }), guest];
  const plan = moveReservation(MAC.replaceAll(':', '-'), MOVE, OTHER, { ...CTX, hosts, devices: [] });
  assert.equal(plan.error, undefined);
  assert.deepEqual(after(hosts, plan.changes), [hosts[1]]);
});
