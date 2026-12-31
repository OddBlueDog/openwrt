// All devices behind a Wi-Fi repeater that puts its own MAC on them: each
// keeps its own row, name and address, and the repeater keeps its own.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test, type TestContext } from 'node:test';
import { z } from 'zod';
import { FakeRouter } from '@/demo/fake-router';
import { recordingSchema } from '@/demo/recording';
import { type Device, loadClients } from '@/features/clients/api';
import { deviceCounts } from '@/features/clients/model';

const recording = recordingSchema.parse(JSON.parse(readFileSync(new URL('../demo/recording.json', import.meta.url), 'utf8')));
const calls = z.array(
  z.object({ id: z.number(), params: z.tuple([z.string(), z.string(), z.string(), z.record(z.string(), z.unknown())]) }),
);

const REPEATER = '02:aa:00:00:00:01';
const SERVER = '02:bb:00:00:00:02';
const CAMERA = '02:bb:00:00:00:03';
/** another repeater, on 2.4 GHz where the first is on 5 GHz */
const ATTIC = '02:aa:00:00:00:04';

interface Told {
  /** with 40000 s left unless given */
  leases: { macaddr: string; ipaddr: string; hostname?: string; expires?: number }[];
  /** the repeater's MAC unless given; answering now on Wi-Fi */
  neighbors: {
    ip: string;
    mac?: string;
    dev?: string;
    state?: number;
    active?: boolean;
    answered?: number | null | undefined;
    via_wifi?: boolean;
  }[];
  hints?: Record<string, { name?: string; ip6addrs?: string[] }>;
  leases6?: { macaddr?: string; duid: string; ip6addrs: string[] }[];
  /** dhcp's host sections: MAC, address and name */
  fixed?: { mac: string | string[]; ip: string; name?: string }[];
  /** MACs among the Wi-Fi stations: of every access point, or by the access point's name */
  stations?: string[] | Record<string, string[]>;
  links?: Record<string, unknown>;
  /** a guest network at 192.168.2.1 as well */
  guest?: boolean;
}

type Loaded = ((mac: string) => Device) & { devices: Device[] };

const NETWORK = {
  lan: { '.type': 'interface', '.name': 'lan', '.index': 0, proto: 'static', device: 'br-lan', ipaddr: ['192.168.1.1/24'] },
  guest: { '.type': 'interface', '.name': 'guest', '.index': 1, proto: 'static', device: 'br-guest', ipaddr: ['192.168.2.1/24'] },
};

const dhcp = (fixed: NonNullable<Told['fixed']>, guest: boolean): Record<string, unknown> => ({
  lan: { '.type': 'dhcp', '.name': 'lan', '.index': 0, interface: 'lan', start: '100', limit: '150' },
  ...(guest ? { guest: { '.type': 'dhcp', '.name': 'guest', '.index': 0, interface: 'guest', start: '100', limit: '150' } } : {}),
  ...Object.fromEntries(fixed.map((h, i) => [`h${i}`, { '.type': 'host', '.name': `h${i}`, '.index': i + 1, ...h }])),
});

async function load(t: TestContext, told: Told): Promise<Loaded> {
  const demo = new FakeRouter(recording);
  const answers = new Map<string, unknown>([
    [
      'luci-rpc getDHCPLeases',
      { dhcp_leases: told.leases.map((l) => ({ expires: 40000, ...l })), dhcp6_leases: told.leases6 ?? [] },
    ],
    [
      'milkflint neighbors',
      {
        neighbors: told.neighbors.map((n) => ({
          mac: REPEATER,
          dev: 'br-lan',
          state: 2,
          active: true,
          answered: 0,
          via_wifi: true,
          ...n,
        })),
      },
    ],
    ['luci-rpc getHostHints', told.hints ?? {}],
    ['milkflint.devices links', { devices: told.links ?? {} }],
  ]);
  const stations = (ap: unknown): string[] =>
    Array.isArray(told.stations) ? told.stations : (told.stations?.[String(ap)] ?? []);
  t.mock.method(globalThis, 'fetch', (_url: unknown, init: RequestInit) => {
    const batch = calls.parse(JSON.parse(typeof init.body === 'string' ? init.body : '[]'));
    return Promise.resolve(
      Response.json(
        batch.map(({ id, params: [, object, method, args] }) => {
          const config = object === 'uci' && method === 'get' ? args['config'] : undefined;
          const own =
            object === 'iwinfo' && method === 'assoclist'
              ? { results: stations(args['device']).map((mac) => ({ mac, signal: -50, connected_time: 60 })) }
              : config === 'dhcp' && (told.fixed !== undefined || told.guest === true)
                ? { values: dhcp(told.fixed ?? [], told.guest === true) }
                : config === 'network' && told.guest === true
                  ? { values: NETWORK }
                  : answers.get(`${object} ${method}`);
          return { jsonrpc: '2.0', id, result: own === undefined ? demo.answer(object, method, args) : [0, own] };
        }),
      ),
    );
  });
  const { devices } = await loadClients();
  const of = (mac: string): Device => {
    const [found, ...more] = devices.filter((d) => d.mac === mac);
    assert.ok(found !== undefined && more.length === 0, `one row for ${mac}`);
    return found;
  };
  return Object.assign(of, { devices });
}

/** What the router said, listed in either order: which comes first mustn't matter. */
const eitherWay = (told: Told): Told[] => [
  told,
  {
    ...told,
    leases: [...told.leases].reverse(),
    neighbors: [...told.neighbors].reverse(),
    ...(told.fixed === undefined ? {} : { fixed: [...told.fixed].reverse() }),
  },
];

const REPEATER_LEASE = { macaddr: REPEATER, ipaddr: '192.168.1.50', hostname: 'hall-repeater' };
const SERVER_LEASE = { macaddr: SERVER, ipaddr: '192.168.1.60', hostname: 'server' };
const CAMERA_LEASE = { macaddr: CAMERA, ipaddr: '192.168.1.61', hostname: 'camera' };

test('devices behind a repeater are online at their own addresses, through it', async (t) => {
  const of = await load(t, {
    leases: [REPEATER_LEASE, SERVER_LEASE, CAMERA_LEASE],
    neighbors: [{ ip: '192.168.1.60' }, { ip: '192.168.1.50' }, { ip: '192.168.1.61' }],
    hints: { [REPEATER]: { name: 'hall-repeater.lan' }, [SERVER]: { name: 'server.lan' } },
    // the port the server was on before it moved behind the repeater
    links: { [SERVER]: { port: 'lan2', speed: 1000, shared: false, recent: false } },
  });
  assert.partialDeepStrictEqual(of(REPEATER), { name: 'hall-repeater', ip: '192.168.1.50', online: true });
  assert.equal(of(REPEATER).behind, undefined);
  for (const [mac, name, ip] of [
    [SERVER, 'server', '192.168.1.60'],
    [CAMERA, 'camera', '192.168.1.61'],
  ] as const) {
    const d = of(mac);
    assert.partialDeepStrictEqual(d, { name, ip, now: ip, online: true, behind: { mac: REPEATER, name: 'hall-repeater' } });
    assert.equal(d.leaseExpires, 40000);
    assert.equal(d.otherMac, undefined);
    assert.equal(d.wired, undefined);
    assert.equal(d.unknown, undefined);
  }
});

test('a repeater with an address set by hand takes neither the address nor the name of what is behind it', async (t) => {
  // its name is what the router's DNS says for the address it answers at
  const hints = { [REPEATER]: { name: 'Server.lan' }, [SERVER]: { name: 'server.lan' } };
  const alone = await load(t, { leases: [SERVER_LEASE], neighbors: [{ ip: '192.168.1.60' }], hints });
  assert.partialDeepStrictEqual(alone(SERVER), { name: 'server', ip: '192.168.1.60', online: true });
  assert.equal(alone(REPEATER).online, true);
  assert.equal(alone(REPEATER).name, undefined);
  assert.equal(alone(REPEATER).ip, undefined);
  t.mock.restoreAll();

  const both = await load(t, {
    leases: [SERVER_LEASE],
    neighbors: [{ ip: '192.168.1.60' }, { ip: '192.168.1.5', state: 4, answered: 900 }],
    hints,
  });
  assert.equal(both(REPEATER).ip, '192.168.1.5');
  assert.equal(both(SERVER).ip, '192.168.1.60');
  t.mock.restoreAll();

  // a lease that gave no name of its own doesn't make it the repeater's either
  const unnamed = await load(t, {
    leases: [{ macaddr: REPEATER, ipaddr: '192.168.1.50' }, SERVER_LEASE],
    neighbors: [{ ip: '192.168.1.50' }, { ip: '192.168.1.60' }],
    hints,
  });
  assert.equal(unnamed(REPEATER).name, undefined);
  assert.equal(unnamed(REPEATER).ip, '192.168.1.50');
});

test('the repeater being there does not keep a device behind it online', async (t) => {
  const told = (answered: number | null, active: boolean): Told => ({
    leases: [REPEATER_LEASE, SERVER_LEASE],
    neighbors: [{ ip: '192.168.1.50' }, { ip: '192.168.1.60', state: 4, active, answered }],
    stations: [REPEATER],
  });
  for (const [answered, active, online] of [
    [299, true, true],
    // nothing heard from the repeater for a while: still not its address
    [120, false, true],
    [300, true, false],
    [300, false, false],
    [null, true, false],
  ] as const) {
    const of = await load(t, told(answered, active));
    const what = `answered ${String(answered)} s ago`;
    assert.equal(of(SERVER).online, online, what);
    assert.equal(of(SERVER).unknown, online ? undefined : true, what);
    assert.equal(of(SERVER).ip, '192.168.1.60', what);
    assert.equal(of(SERVER).behind?.mac, REPEATER, what);
    assert.equal(of(REPEATER).ip, '192.168.1.50', what);
    t.mock.restoreAll();
  }
});

test('an address taken by a wired device still warns, and one seen itself is behind nothing', async (t) => {
  const wired = await load(t, { leases: [SERVER_LEASE], neighbors: [{ ip: '192.168.1.60', via_wifi: false }] });
  assert.partialDeepStrictEqual(wired(REPEATER), { ip: '192.168.1.60', online: true });
  assert.equal(wired(SERVER).online, false);
  assert.equal(wired(SERVER).behind, undefined);
  t.mock.restoreAll();

  const joined = await load(t, {
    leases: [REPEATER_LEASE, SERVER_LEASE],
    neighbors: [{ ip: '192.168.1.50' }, { ip: '192.168.1.60' }],
    stations: [REPEATER, SERVER],
  });
  assert.equal(joined(SERVER).online, true);
  assert.notEqual(joined(SERVER).wifi, undefined);
  assert.equal(joined(SERVER).behind, undefined);
  t.mock.restoreAll();

  const cabled = await load(t, {
    leases: [REPEATER_LEASE, SERVER_LEASE],
    neighbors: [{ ip: '192.168.1.50' }, { ip: '192.168.1.60' }],
    links: { [SERVER]: { port: 'lan2', speed: 1000, shared: false, recent: true } },
  });
  assert.equal(cabled(SERVER).online, true);
  assert.equal(cabled(SERVER).wired?.port, 'lan2');
  assert.equal(cabled(SERVER).behind, undefined);
});

test('a repeater keeps its own name and address, also where they look like those behind it', async (t) => {
  // it calls itself what the device behind it is called
  const same = await load(t, {
    leases: [{ ...REPEATER_LEASE, hostname: 'server' }, SERVER_LEASE],
    neighbors: [{ ip: '192.168.1.50' }, { ip: '192.168.1.60' }],
  });
  assert.equal(same(REPEATER).name, 'server');
  t.mock.restoreAll();

  // quiet itself, and seen last at the address behind it
  const quiet = await load(t, {
    leases: [SERVER_LEASE],
    neighbors: [
      { ip: '192.168.1.5', state: 4, active: false, answered: 900 },
      { ip: '192.168.1.60', state: 4, active: false, answered: 100 },
    ],
    stations: [REPEATER],
  });
  assert.equal(quiet(REPEATER).ip, '192.168.1.5');
  assert.equal(quiet(SERVER).ip, '192.168.1.60');
});

test('after the router’s restart, which loses the leases, a fixed address says whose it is', async (t) => {
  const fixed = [
    { mac: SERVER, ip: '192.168.1.60', name: 'nas' },
    { mac: CAMERA, ip: '192.168.1.61' },
  ];
  const hints = { [REPEATER]: { name: 'nas.lan' } };
  const at = async (told: Partial<Told>): Promise<Loaded> => {
    t.mock.restoreAll();
    return load(t, { leases: [], neighbors: [{ ip: '192.168.1.60' }], hints, fixed, ...told });
  };
  // the repeater is at an address of its own, or at a second device's
  for (const second of ['192.168.1.50', '192.168.1.61']) {
    const of = await at({ neighbors: [{ ip: '192.168.1.60' }, { ip: second }] });
    assert.partialDeepStrictEqual(of(SERVER), { name: 'nas', ip: '192.168.1.60', online: true, behind: { mac: REPEATER } });
    assert.equal(of(SERVER).otherMac, undefined);
    assert.equal(of(REPEATER).name, undefined);
    assert.equal(of(REPEATER).ip, second === '192.168.1.50' ? second : undefined);
    assert.equal(of(CAMERA).online, second === '192.168.1.61');
  }
  const leased = await at({ leases: [REPEATER_LEASE] });
  assert.equal(leased(SERVER).behind?.mac, REPEATER);

  // with this address alone it's a phone somebody gave it to: that still warns
  const phone = await at({});
  assert.partialDeepStrictEqual(phone(SERVER), { online: false, otherMac: REPEATER });
  assert.equal(phone(SERVER).behind, undefined);
  assert.equal(phone(REPEATER).ip, '192.168.1.60');

  // one address for two MACs doesn't say which of them has it
  const shared = await at({
    fixed: [{ mac: [SERVER, CAMERA], ip: '192.168.1.60' }],
    neighbors: [{ ip: '192.168.1.60' }, { ip: '192.168.1.50' }],
  });
  assert.equal(shared(SERVER).behind, undefined);
  assert.equal(shared(CAMERA).behind, undefined);

  // a lease says more than the fixed address, which it gets at its next renewal
  const elsewhere = await at({
    leases: [{ ...SERVER_LEASE, ipaddr: '192.168.1.70' }],
    neighbors: [{ ip: '192.168.1.60' }, { ip: '192.168.1.50' }],
  });
  assert.equal(elsewhere(SERVER).behind, undefined);
});

test('a DHCPv6 lease goes to the device behind the repeater, and what it made itself stays unknown', async (t) => {
  const of = await load(t, {
    leases: [REPEATER_LEASE, SERVER_LEASE],
    neighbors: [{ ip: '192.168.1.50' }, { ip: '192.168.1.60' }],
    leases6: [
      { macaddr: SERVER, duid: '0003000102bb00000002', ip6addrs: ['fd00::60'] },
      { macaddr: REPEATER, duid: '0003000102aa00000001', ip6addrs: ['fd00::50'] },
    ],
    hints: { [REPEATER]: { ip6addrs: ['FD00::60', 'fd00::50', '2001:db8::1234'] } },
  });
  assert.deepEqual([of(SERVER).ipv6, of(SERVER).duids], [['fd00::60'], ['0003000102bb00000002']]);
  assert.deepEqual([of(REPEATER).ipv6, of(REPEATER).duids], [['2001:db8::1234', 'fd00::50'], ['0003000102aa00000001']]);
});

test('an address leased to one device and kept for another is the first one’s, fresh or not, in either order', async (t) => {
  for (const [answered, online] of [
    [0, true],
    [299, true],
    [300, false],
    [301, false],
    [null, false],
    // a router that doesn't say
    [undefined, false],
  ] as const) {
    for (const told of eitherWay({
      leases: [REPEATER_LEASE, SERVER_LEASE],
      neighbors: [{ ip: '192.168.1.50' }, { ip: '192.168.1.60', answered }],
      fixed: [
        { mac: CAMERA, ip: '192.168.1.60', name: 'camera' },
        { mac: REPEATER, ip: '192.168.1.50' },
      ],
      leases6: [{ macaddr: SERVER, duid: '0003000102bb00000002', ip6addrs: ['fd00::60'] }],
      hints: { [REPEATER]: { ip6addrs: ['fd00::60'] } },
      stations: [REPEATER],
    })) {
      const of = await load(t, told);
      const what = `answered ${String(answered)} s ago, ${told.leases[0]?.hostname ?? ''} first`;
      const server = of(SERVER);
      assert.partialDeepStrictEqual(
        server,
        { name: 'server', ip: '192.168.1.60', now: '192.168.1.60', leaseExpires: 40000, online, behind: { mac: REPEATER } },
        what,
      );
      assert.equal(server.otherMac, undefined, what);
      assert.equal(server.unknown, online ? undefined : true, what);
      assert.deepEqual([server.ipv6, server.duids], [['fd00::60'], ['0003000102bb00000002']], what);
      // it's away, whatever the first one does, and warned only while the address is taken
      const camera = of(CAMERA);
      assert.partialDeepStrictEqual(camera, { name: 'camera', ip: '192.168.1.60', online: false }, what);
      assert.deepEqual([camera.behind, camera.unknown], [undefined, undefined], what);
      assert.equal(camera.otherMac, online ? SERVER : undefined, what);
      assert.deepEqual([of(REPEATER).ip, of(REPEATER).ipv6], ['192.168.1.50', []], what);
      assert.partialDeepStrictEqual(deviceCounts(of.devices), { known: 3, online: online ? 2 : 1 }, what);
      t.mock.restoreAll();
    }
  }
});

test('an address with two leases is the newer one’s; kept for two devices, neither’s', async (t) => {
  for (const told of eitherWay({
    leases: [REPEATER_LEASE, SERVER_LEASE, { ...CAMERA_LEASE, ipaddr: '192.168.1.60', expires: 100 }],
    neighbors: [{ ip: '192.168.1.50' }, { ip: '192.168.1.60' }],
  })) {
    const of = await load(t, told);
    assert.partialDeepStrictEqual(of(SERVER), { online: true, ip: '192.168.1.60', behind: { mac: REPEATER } });
    assert.partialDeepStrictEqual(of(CAMERA), { online: false, ip: undefined });
    assert.equal(of(CAMERA).behind, undefined);
    t.mock.restoreAll();
  }

  const neighbors = [{ ip: '192.168.1.50' }, { ip: '192.168.1.60' }];
  for (const told of eitherWay({
    leases: [REPEATER_LEASE],
    neighbors,
    fixed: [
      { mac: SERVER, ip: '192.168.1.60' },
      { mac: CAMERA, ip: '192.168.1.60' },
    ],
  })) {
    const of = await load(t, told);
    for (const mac of [SERVER, CAMERA]) {
      assert.partialDeepStrictEqual(of(mac), { online: false, otherMac: REPEATER });
      assert.equal(of(mac).behind, undefined);
    }
    t.mock.restoreAll();
  }
  // one device's, twice, is still that device's
  const twice = await load(t, {
    leases: [REPEATER_LEASE],
    neighbors,
    fixed: [
      { mac: SERVER, ip: '192.168.1.60' },
      { mac: SERVER.toUpperCase(), ip: '192.168.1.60' },
    ],
  });
  assert.partialDeepStrictEqual(twice(SERVER), { online: true, behind: { mac: REPEATER } });
});

test('a device that moved from one repeater to another is shown at the address that answers, through the one it goes through now', async (t) => {
  const move = (first: number, second: number): Told => ({
    leases: [
      REPEATER_LEASE,
      { macaddr: ATTIC, ipaddr: '192.168.1.51', hostname: 'attic' },
      SERVER_LEASE,
      { ...SERVER_LEASE, ipaddr: '192.168.1.61', expires: 100 },
    ],
    neighbors: [
      { ip: '192.168.1.50' },
      { ip: '192.168.1.51', mac: ATTIC },
      { ip: '192.168.1.60', answered: first },
      { ip: '192.168.1.61', mac: ATTIC, answered: second },
    ],
    stations: { 'phy1-ap0': [REPEATER], 'phy0-ap0': [ATTIC] },
    // its DHCPv6 address was last seen through the first
    leases6: [{ macaddr: SERVER, duid: '0003000102bb00000002', ip6addrs: ['fd00::60'] }],
    hints: { [REPEATER]: { ip6addrs: ['fd00::60'] } },
  });
  for (const [first, second, online, ip, behind] of [
    // the newer lease's address is quiet: the other one says where it is
    [900, 10, true, '192.168.1.61', { mac: ATTIC, name: 'attic', band: '2.4 GHz' }],
    [10, 900, true, '192.168.1.60', { mac: REPEATER, name: 'hall-repeater', band: '5 GHz' }],
    [10, 10, true, '192.168.1.60', { mac: REPEATER, name: 'hall-repeater', band: '5 GHz' }],
    [900, 900, false, '192.168.1.60', { mac: REPEATER, name: 'hall-repeater', band: '5 GHz' }],
  ] as const) {
    for (const told of eitherWay(move(first, second))) {
      const of = await load(t, told);
      const what = `${String(first)} and ${String(second)} s ago, ${told.neighbors[0]?.ip ?? ''} first`;
      const d = of(SERVER);
      assert.partialDeepStrictEqual(d, { online, ip, now: ip }, what);
      assert.deepEqual(d.behind, behind, what);
      assert.equal(d.leaseExpires, ip === '192.168.1.60' ? 40000 : 100, what);
      assert.deepEqual([d.ipv6, d.duids], [['fd00::60'], ['0003000102bb00000002']], what);
      assert.deepEqual([of(REPEATER).ip, of(ATTIC).ip], ['192.168.1.50', '192.168.1.51'], what);
      t.mock.restoreAll();
    }
  }
});

test('behind a repeater on two networks: the address on the one it is on now', async (t) => {
  for (const [main, guest, ip, by] of [
    [900, 10, '192.168.2.60', ATTIC],
    [10, 900, '192.168.1.60', REPEATER],
  ] as const) {
    for (const told of eitherWay({
      guest: true,
      leases: [REPEATER_LEASE, SERVER_LEASE, { ...SERVER_LEASE, ipaddr: '192.168.2.60', expires: 100 }],
      neighbors: [
        { ip: '192.168.1.50' },
        { ip: '192.168.1.60', answered: main },
        { ip: '192.168.2.50', mac: ATTIC, dev: 'br-guest' },
        { ip: '192.168.2.60', mac: ATTIC, dev: 'br-guest', answered: guest },
      ],
    })) {
      const of = await load(t, told);
      assert.partialDeepStrictEqual(of(SERVER), { online: true, ip, behind: { mac: by } });
      t.mock.restoreAll();
    }
  }
});

test('plugged in or joined to this router’s Wi-Fi again, a device is behind nothing', async (t) => {
  const told = (over: Partial<Told>): Told => ({
    leases: [REPEATER_LEASE, SERVER_LEASE],
    neighbors: [{ ip: '192.168.1.50' }, { ip: '192.168.1.60', mac: SERVER }],
    ...over,
  });
  for (const over of [
    { neighbors: [{ ip: '192.168.1.50' }, { ip: '192.168.1.60', mac: SERVER, via_wifi: false }] },
    { stations: [REPEATER, SERVER] },
    // an address it had through the repeater is still in the table
    {
      leases: [REPEATER_LEASE, SERVER_LEASE, { ...SERVER_LEASE, ipaddr: '192.168.1.61', expires: 100 }],
      neighbors: [{ ip: '192.168.1.61', answered: 200 }, { ip: '192.168.1.60', mac: SERVER }, { ip: '192.168.1.50' }],
    },
  ] satisfies Partial<Told>[]) {
    const of = await load(t, told(over));
    assert.partialDeepStrictEqual(of(SERVER), { online: true, ip: '192.168.1.60' });
    assert.deepEqual([of(SERVER).behind, of(SERVER).otherMac], [undefined, undefined]);
    t.mock.restoreAll();
  }
});
