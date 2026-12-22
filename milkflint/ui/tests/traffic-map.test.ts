// Home's traffic map without a browser (src/features/dashboard/traffic-map):
// the branches and the devices on them, an order that holds still, which
// devices show and which wait behind "N more", how full the line is and
// against what, how a rate is drawn, where everything goes for the room there
// is, the figures under the picture and their words, whose the drops are and
// how they go through the router with Smart Queue and without, the springs, a
// device's kind from its name, and the line speed's boxes.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { BusyDevice } from '@/features/dashboard/model';
import { deviceKind } from '@/features/dashboard/traffic-map/device-kind';
import {
  addSlowed,
  awayFrom,
  coresAverage,
  lineWords,
  queueNow,
  serverName,
  type Slowed,
  slowedCount,
} from '@/features/dashboard/traffic-map/figures';
import { type Fine, fineness } from '@/features/dashboard/traffic-map/fineness';
import { type Drop, type Now, type Places, type Sender, trafficFlow } from '@/features/dashboard/traffic-map/flow';
import {
  coreArcs,
  frontOf,
  gateX,
  inTube,
  LANE_FITS,
  LANES_EACH,
  laneY,
  STONE_BOX,
  waitingAt,
  WAYS,
} from '@/features/dashboard/traffic-map/front';
import { mapLayout, slotsFor, WIDE } from '@/features/dashboard/traffic-map/geometry';
import { lineForm, lineFormSchema, lineSpeedFrom } from '@/features/dashboard/traffic-map/line-form';
import {
  type Branch,
  branchesOf,
  byBranch,
  CABLE,
  fullerWay,
  lineCarries,
  lineLimits,
  lineUses,
  type MapDevice,
  mapDevices,
  mostlyBy,
  NO_ORDER,
  REST,
  sendersOf,
  settle,
  show,
  streamWidth,
} from '@/features/dashboard/traffic-map/model';
import { glideAt, glidePath, glideTo, resting, type Spring, spring } from '@/features/dashboard/traffic-map/motion';
import type { Client, Dashboard, Radio } from '@/features/dashboard/use-dashboard';
import type { Live } from '@/features/network-quality/live';

const M = 1_000_000;
/** How full the fuller way is. */
const use = (...of: Parameters<typeof lineUses>): ReturnType<typeof fullerWay> => fullerWay(lineUses(...of));

const device = (key: string, branch: string, down?: number, up?: number): MapDevice => ({
  key,
  mac: undefined,
  name: key,
  branch,
  down,
  up,
});
const LAN = { 'ipv4-address': [{ address: '192.168.1.1', mask: 24 }] } as unknown as Dashboard['lan'];
const radio = (band: string, over: Partial<Radio> = {}): Radio => ({ band, up: true, off: false, ...over }) as Radio;
const branch = (key: string): Branch => ({
  key,
  label: key,
  wifi: key !== CABLE,
  broken: false,
  count: 1,
  down: undefined,
  up: undefined,
});

test('a device is on its band or on a cable, and links to its page only by a real MAC', () => {
  const row = (key: string, wifi?: Partial<Client>): BusyDevice =>
    ({ key, name: undefined, ip: undefined, wifi, down: 1, up: 2, signal: undefined }) as BusyDevice;
  const [a, b, c] = mapDevices(
    [
      row('5c:e9:1e:00:00:a0', { band: '5 GHz' }),
      { ...row('192.168.1.31'), ip: '192.168.1.31' },
      row('5c:e9:1e:00:00:a1', { band: undefined }),
    ],
    { lan: LAN },
  );
  assert.deepEqual([a?.branch, a?.mac], ['5 GHz', '5c:e9:1e:00:00:a0']);
  assert.deepEqual([b?.branch, b?.mac], [CABLE, undefined]);
  assert.equal(c?.branch, 'wifi');
});

test('on a cable: what answers or moves something, not a phone that left or a VPN’s device', () => {
  const wired = (key: string, ip: string, down?: number): BusyDevice => ({
    key,
    name: undefined,
    ip,
    wifi: undefined,
    down,
    up: down,
    signal: undefined,
  });
  const rows = [
    wired('aa:00:00:00:00:01', '192.168.1.10', 0),
    // left an hour ago, its connections still in the table
    wired('aa:00:00:00:00:02', '192.168.1.11', 0),
    // its packets skip the neighbour table (offloading): busy, and it doesn't answer
    wired('aa:00:00:00:00:03', '192.168.1.12', 90 * M),
    // another network of the router's own
    wired('aa:00:00:00:00:04', '10.20.0.5', 0),
    // WireGuard's, in from outside
    wired('10.8.0.2', '10.8.0.2', 5 * M),
    // on the LAN, its MAC not known
    wired('192.168.1.40', '192.168.1.40', M),
  ];
  const answering = new Set(['aa:00:00:00:00:01', 'aa:00:00:00:00:04']);
  const on = (a: ReadonlySet<string> | undefined): string[] => mapDevices(rows, { answering: a, lan: LAN }).map((d) => d.key);
  assert.deepEqual(on(answering), ['aa:00:00:00:00:01', 'aa:00:00:00:00:03', 'aa:00:00:00:00:04', '192.168.1.40']);
  // a router that can't say who answers: everything that could be on a cable
  assert.deepEqual(
    on(undefined),
    rows.map((r) => r.key).filter((k) => k !== '10.8.0.2'),
  );
});

test('branches: the fastest band first and the cables last, each with its devices added up', () => {
  const d: Pick<Dashboard, 'radios' | 'wired'> = {
    radios: [radio('2.4 GHz'), radio('5 GHz'), radio('6 GHz', { off: true, up: false })],
    wired: 3,
  };
  const out = branchesOf(d, [device('tv', '5 GHz', 10 * M, M), device('mac', '5 GHz', 5 * M), device('nas', CABLE)]);
  assert.deepEqual(
    out.map((b) => [b.key, b.label, b.count, b.down, b.up]),
    [
      ['5 GHz', '5 GHz', 2, 15 * M, M],
      // on, with nothing on it: listed; a radio switched off isn't
      ['2.4 GHz', '2.4 GHz', 0, undefined, undefined],
      // two of the three wired ones have nothing going through the router
      [CABLE, 'Ethernet', 3, undefined, undefined],
    ],
  );
  assert.deepEqual(branchesOf({ radios: [], wired: 0 }, []), []);
});

test('a band is down only when every radio on it is', () => {
  const broken = (...radios: Radio[]): boolean | undefined => branchesOf({ radios, wired: 0 }, [])[0]?.broken;
  assert.equal(broken(radio('5 GHz', { up: false })), true);
  assert.equal(broken(radio('5 GHz', { up: false }), radio('5 GHz')), false);
  assert.equal(broken(radio('5 GHz'), radio('5 GHz', { up: false })), false);
});

test('the order holds still: a device passes another only once it’s clearly busier, and nothing moves while held', () => {
  const at = (a: number, b: number): MapDevice[] => [device('a', '5 GHz', a), device('b', '5 GHz', b)];
  const first = settle(NO_ORDER, at(20 * M, 10 * M));
  assert.deepEqual(first.keys, ['a', 'b']);
  // a little busier, reading after reading: they don't swap
  let order = first;
  for (let i = 0; i < 20; i++) order = settle(order, at(20 * M, 25 * M));
  assert.deepEqual(order.keys, ['a', 'b']);
  // one spike is evened out; a rate that lasts moves it up
  assert.deepEqual(settle(first, at(20 * M, 35 * M)).keys, ['a', 'b']);
  for (let i = 0; i < 6; i++) order = settle(order, at(20 * M, 90 * M));
  assert.deepEqual(order.keys, ['b', 'a']);
  let held = first;
  for (let i = 0; i < 6; i++) held = settle(held, at(20 * M, 90 * M), true);
  assert.deepEqual(held.keys, ['a', 'b']);
});

test('the order: a new device goes in by its rate, held or not, and one that left goes', () => {
  const first = settle(NO_ORDER, [device('a', '5 GHz', 50 * M), device('b', '5 GHz', M)]);
  const next = [device('b', '5 GHz', M), device('a', '5 GHz', 50 * M), device('c', CABLE, 9 * M)];
  assert.deepEqual(settle(first, next).keys, ['a', 'c', 'b']);
  assert.deepEqual(settle(first, next, true).keys, ['a', 'c', 'b']);
  assert.deepEqual(settle(first, [device('b', '5 GHz', M)]).keys, ['b']);
  // listed twice, it's still one
  const twice = settle(NO_ORDER, [device('a', '2.4 GHz', M), device('a', '5 GHz', M)]);
  assert.deepEqual(twice.keys, ['a']);
  // one that isn't measured this time keeps its place
  assert.deepEqual(settle(first, [device('a', '5 GHz'), device('b', '5 GHz', M)]).keys, ['a', 'b']);
  assert.equal(settle(first, [device('a', '5 GHz')]).rates.get('a'), 50 * M);
});

test('which show: the busiest, branch by branch, the rest behind "N more"; all of them, or one branch’s', () => {
  const branches = [branch('5 GHz'), branch('2.4 GHz'), branch(CABLE)];
  // the busiest first: every third one on each branch
  const devices = Array.from({ length: 20 }, (_, i) => device(`d${String(i)}`, branches[i % 3]?.key ?? CABLE, (20 - i) * 10 * M));
  const order = settle(NO_ORDER, devices);
  const keys = (list: MapDevice[]): string[] => list.map((d) => d.key);

  const busiest = show(order, devices, branches, { only: undefined, all: false, slots: 7 });
  assert.deepEqual(keys(busiest.rows), ['d0', 'd3', 'd1', 'd4', 'd2', 'd5']);
  assert.equal(busiest.folded.length, 14);
  assert.equal(busiest.pool, 20);

  const all = show(order, devices, branches, { only: undefined, all: true, slots: 7 });
  assert.equal(all.rows.length, 20);
  assert.deepEqual(all.folded, []);

  const wired = show(order, devices, branches, { only: CABLE, all: false, slots: 7 });
  assert.deepEqual(keys(wired.rows), ['d2', 'd5', 'd8', 'd11', 'd14', 'd17']);
  assert.deepEqual(wired.folded, []);

  // the one someone's on stays, when busier ones have taken its place
  const on = show(order, devices, branches, { only: undefined, all: false, slots: 7, keep: 'd9' });
  assert.deepEqual(keys(on.rows), ['d0', 'd3', 'd9', 'd1', 'd4', 'd2']);
  assert.deepEqual([on.folded.length, on.folded[0]?.key], [14, 'd5']);

  // exactly as many as there's room for: no "1 more" in the last one's place
  const seven = devices.slice(0, 7);
  assert.equal(show(settle(NO_ORDER, seven), seven, branches, { only: undefined, all: false, slots: 7 }).rows.length, 7);
});

test('"N more" adds up by branch', () => {
  const sums = byBranch([device('a', '5 GHz', 3, 1), device('b', CABLE, 5), device('c', '5 GHz', 4, 2)]);
  assert.deepEqual(
    [...sums],
    [
      ['5 GHz', { down: 7, up: 3 }],
      [CABLE, { down: 5, up: 0 }],
    ],
  );
});

const CAKE = [
  { download: true, bandwidth: 900 * M },
  { download: false, bandwidth: 110 * M },
];

test('how full the line is: against the speed typed, else Smart Queue’s limit, each way on its own', () => {
  assert.deepEqual(lineLimits(undefined, CAKE), { down: 900 * M, up: 110 * M });
  assert.deepEqual(lineLimits({ down: 500_000 }, CAKE), { down: 500 * M, up: 110 * M });
  assert.deepEqual(lineLimits({ down: 500_000, up: 50_000 }, []), { down: 500 * M, up: 50 * M });
  assert.deepEqual(lineLimits({}, []), { down: undefined, up: undefined });
  // an unlimited Smart Queue has no limit to measure against
  assert.deepEqual(lineLimits({}, [{ download: true, bandwidth: 0 }]), { down: undefined, up: undefined });

  const limits = lineLimits(undefined, CAKE);
  assert.deepEqual(use({ down: 450 * M, up: 11 * M }, limits), { way: 'down', share: 0.5, rate: 450 * M, limit: 900 * M });
  // the fuller way counts
  assert.equal(use({ down: 90 * M, up: 99 * M }, limits)?.way, 'up');
  // over the limit is full, not more
  assert.equal(use({ down: 1200 * M, up: 0 }, limits)?.share, 1);
  assert.equal(use({ down: 1200 * M, up: 0 }, { down: undefined, up: undefined }), undefined);
  assert.equal(use({ down: undefined, up: undefined }, limits), undefined);
});

test('a nearly full line names the device behind at least half of it, if one is', () => {
  const devices = [device('laptop', '5 GHz', 600 * M), device('tv', '5 GHz', 200 * M)];
  const at = (down: number) => use({ down, up: 0 }, { down: 900 * M, up: undefined });
  assert.equal(mostlyBy(at(810 * M), devices)?.key, 'laptop');
  assert.equal(mostlyBy(at(500 * M), devices), undefined);
  assert.equal(mostlyBy(at(810 * M), [device('a', CABLE, 300 * M), device('b', CABLE, 300 * M)]), undefined);
  assert.equal(mostlyBy(undefined, devices), undefined);
  // a copy between two devices in the house isn't what fills the line, and may not be told from what does
  assert.equal(mostlyBy(at(810 * M), [device('laptop', '5 GHz', 1100 * M)]), undefined);
  assert.equal(mostlyBy(at(810 * M), [device('laptop', '5 GHz', 900 * M), device('pc', CABLE, 780 * M)]), undefined);
});

test('a rate as a stream: wider with it, nothing when idle, and never too wide for its column', () => {
  assert.equal(streamWidth(undefined), 0);
  assert.equal(streamWidth(7999), 0);
  const rates = [8000, 100_000, M, 10 * M, 100 * M, 500 * M];
  for (const slim of [false, true]) {
    const widths = rates.map((r) => streamWidth(r, slim));
    for (const [i, w] of widths.entries()) assert.ok(i === 0 || w > (widths[i - 1] ?? 0), `${String(rates[i])}: ${String(w)}`);
    // the two ways lie beside each other: neither may cover the other
    assert.ok(streamWidth(10_000 * M, slim) <= (slim ? 9 : 16));
  }
  assert.ok(streamWidth(500 * M, true) < streamWidth(500 * M));
});

test('the layout: everything within the card, nothing over anything else, at every width it’s wide', () => {
  for (const width of [WIDE, 896, 1000, 1240, 1536, 2200])
    for (const height of [380, 410, 430])
      for (const branches of [1, 2, 3, 4]) {
        const l = mapLayout({ width, height, branches, rows: 7, dense: false });
        const at = `${String(width)} by ${String(height)}, ${String(branches)} branches`;
        assert.equal(l.kind, 'wide', at);
        assert.equal(l.branches.length, branches, at);
        const [first] = l.branches;
        const { ball, stone, words } = l;
        // the ball whole, its rings too
        assert.ok(ball.x - ball.r * 1.25 >= 0 && ball.y - ball.r * 1.25 >= 0, at);
        assert.ok(l.internet.y + l.internet.h / 2 <= height, at);
        // left to right with room for the line and the streams between
        assert.ok(stone.x - stone.size * 0.41 > ball.x + ball.r + 60, at);
        assert.ok(first !== undefined && first.node.x - first.node.r > stone.x + stone.size * 0.41 + 40, at);
        assert.ok(l.list.x > first.node.x + first.node.r + 60 && l.list.x > first.x + first.w + 24, at);
        assert.ok(l.list.x + l.list.w <= width - 20, at);
        // "500 of 500 Mbit/s", whole
        assert.ok(l.line.w >= 104, `${at}: ${String(l.line.w)}`);
        assert.ok(l.line.down >= 0 && l.line.down + 34 <= ball.y - (ball.r * 47) / 94, at);
        for (const [i, b] of l.branches.entries()) {
          const next = l.branches[i + 1];
          assert.ok(b.y - b.h / 2 >= 0 && b.y + b.h / 2 <= height, at);
          assert.ok(b.node.y - b.node.r >= b.y - b.h / 2 && b.node.y + b.node.r < b.y + b.h / 2, at);
          assert.ok(next === undefined || next.y - next.h / 2 >= b.y + b.h / 2 + 4, at);
        }
        // the words under the stone: clear of the bands', and all of them on the card
        assert.ok(words.y >= stone.y + stone.size * 0.42 && words.y + 104 <= height, `${at}: ${String(words.y)}`);
        assert.ok(words.x > 0 && words.x + words.w <= first.x + 24, at);
      }
});

test('the layout on a phone: the line across the top the other way round, its words clear of the list', () => {
  for (const width of [280, 318, 350, 620, WIDE - 1]) {
    const l = mapLayout({ width, height: undefined, branches: 3, rows: 7, dense: false });
    const at = String(width);
    assert.deepEqual([l.kind, l.side, l.branches.length, l.coreWords], ['narrow', -1, 0, false], at);
    assert.ok(l.stone.x - l.stone.size / 2 >= 0 && l.ball.x + l.ball.r * 1.25 <= width, at);
    assert.ok(l.line.x >= l.stone.x + l.stone.size * 0.4 && l.line.x + l.line.w <= l.ball.x, at);
    assert.ok(l.words.y + 36 <= l.list.top, at);
    assert.ok(l.list.x > l.stone.x && l.list.x + l.list.w <= width - 20, at);
  }
});

test('the line and the lanes: from the ball to the stone whichever way they run, and inside the stone', () => {
  for (const width of [350, 900, 1240]) {
    const l = mapLayout({ width, height: width < WIDE ? undefined : 430, branches: 3, rows: 7, dense: false });
    const f = frontOf(l);
    const half = (l.stone.size / STONE_BOX) * 100;
    for (const way of WAYS) {
      const [ball, stone] = [inTube(f, way, 0), inTube(f, way, 1)];
      assert.equal(Math.sign(stone.x - ball.x), l.side);
      assert.ok(Math.abs(stone.x - l.stone.x) < half, 'it ends under the stone');
      assert.ok(Math.abs(ball.x - l.ball.x) > l.ball.r, 'and starts off the ball');
      for (let lane = 0; lane < LANES_EACH; lane++)
        for (let k = 0; k < LANE_FITS; k++) {
          const at = waitingAt(f, way, lane, k);
          assert.ok(Math.abs(at.x - l.stone.x) < half && Math.abs(at.y - l.stone.y) < half);
        }
    }
    // down is let go on the devices' side, up on the line's
    assert.ok(gateX(0) > 0 && gateX(1) < 0);
    assert.ok(laneY(0, LANES_EACH - 1) + 10 < laneY(1, 0));
  }
});

test('the cores’ edges: as many as there are, none over another, clear of where the line and the streams meet the stone', () => {
  for (const count of [1, 2, 3, 4, 6, 8]) {
    const arcs = coreArcs(count);
    assert.equal(arcs.length, count);
    for (const [from, to] of arcs) {
      assert.ok(to - from >= 20, String(count));
      assert.ok(from >= 28 && to <= 332 && !(from < 208 && to > 152), String(count));
    }
    const sorted = [...arcs].sort((a, b) => a[0] - b[0]);
    for (const [i, [from]] of sorted.entries()) assert.ok(i === 0 || from > (sorted[i - 1]?.[1] ?? 0));
  }
  assert.deepEqual(coreArcs(0), []);
});

// ---- the figures ----

const NOW = 1_800_000_000;
/** An hour of pings, every five seconds: `last` are the newest. */
const pings = (usual: number | null, last: readonly (number | null)[], over: Partial<Live['status']> = {}): Live => ({
  status: {
    enabled: true,
    now: NOW,
    interval: 5,
    targets: { gateway: null, internet: '1.1.1.1', dns_server: '9.9.9.9', dns_domain: 'example.org' },
    samples: [],
    ...over,
  },
  samples: Array.from({ length: 720 }, (_, i) => ({
    t: NOW - (719 - i) * 5,
    gateway: null,
    internet: i >= 720 - last.length ? (last[i - 720 + last.length] ?? null) : usual,
    dns: 12,
  })),
});

test('how far away the internet is: the middle of the last three pings, against the hour’s usual', () => {
  const calm = awayFrom(pings(15, []));
  assert.deepEqual([calm?.target, calm?.now, calm?.typical, calm?.late, calm?.lost, calm?.dns], ['1.1.1.1', 15, 15, 0, 0, 12]);
  // one slow ping, or one lost, isn't news
  assert.deepEqual([awayFrom(pings(15, [15, 15, 300]))?.now, awayFrom(pings(15, [15, null, 15]))?.now], [15, 15]);
  assert.equal(awayFrom(pings(15, [15, 15, 300]))?.late, 0);
  // two are: late, and as late as it's drawn from 160 ms over
  const slow = awayFrom(pings(15, [15, 105, 105]));
  assert.ok(slow?.now === 105 && slow.late > 0.4 && slow.late < 0.6, String(slow?.late));
  assert.equal(awayFrom(pings(15, [400, 400, 400]))?.late, 1);
  // far away every day isn't late
  assert.equal(awayFrom(pings(240, []))?.late, 0);
  // no answers, answers of long ago, switched off, not asked yet: no figure
  const [silent, stopped] = [awayFrom(pings(15, [null, null, null])), awayFrom(pings(15, [], { now: NOW + 600 }))];
  assert.deepEqual([silent?.now, silent?.waiting, stopped?.now, stopped?.waiting], [undefined, false, undefined, true]);
  // sent every 30 s: one of half a minute ago is still the last
  assert.equal(awayFrom(pings(15, [], { now: NOW + 40, interval: 30 }))?.now, 15);
  // just turned on: nothing was lost yet
  const { status } = pings(15, []);
  assert.deepEqual([awayFrom({ status, samples: [] })?.lost, awayFrom({ status, samples: [] })?.waiting], [undefined, true]);
  assert.equal(awayFrom(pings(15, [], { enabled: false })), undefined);
  assert.equal(awayFrom(undefined), undefined);
});

test('the server that’s pinged: by whose it is, when everybody knows it', () => {
  assert.equal(serverName('1.1.1.1'), 'Cloudflare (1.1.1.1)');
  assert.equal(serverName('8.8.8.8'), 'Google (8.8.8.8)');
  assert.equal(serverName('ping.example.net'), 'ping.example.net');
});

const cake = (over: Partial<Dashboard['cake'][number]> = {}): Dashboard['cake'][number] => ({
  dev: 'eth1',
  download: true,
  rate: 100 * M,
  bandwidth: 500 * M,
  bytes: 0,
  avgDelayUs: 1500,
  peakDelayUs: 9000,
  drops: 0,
  ecnMarks: 0,
  flows: 1,
  ...over,
});

test('how long Smart Queue holds traffic: the slower way’s, and only of a way that moves', () => {
  const two = [cake(), cake({ download: false, avgDelayUs: 4200 })];
  assert.deepEqual(queueNow({ cake: two, queuesOk: true }, false), { on: true, waitMs: 4.2 });
  // a quiet way keeps the last delay it measured, which says nothing of now
  assert.deepEqual(queueNow({ cake: [cake(), cake({ avgDelayUs: 90_000, rate: 900 })], queuesOk: true }, false).waitMs, 1.5);
  assert.equal(queueNow({ cake: [cake({ rate: 900 })], queuesOk: true }, false).waitMs, 0);
  // before the first rate, or with a way that moves and says nothing: not known, which isn't "none"
  assert.deepEqual(queueNow({ cake: [cake({ rate: undefined })], queuesOk: true }, false), { on: true, waitMs: undefined });
  assert.equal(queueNow({ cake: [cake(), cake({ avgDelayUs: undefined })], queuesOk: true }, false).waitMs, undefined);
  assert.deepEqual(queueNow({ cake: [], queuesOk: true }, false), { on: false, waitMs: undefined });
  // the router didn't answer, or it's an access point: not known, which isn't off
  assert.equal(queueNow({ cake: [], queuesOk: false }, false).on, undefined);
  assert.equal(queueNow({ cake: [], queuesOk: true }, true).on, undefined);
});

test('what Smart Queue slowed in the last ten seconds: counted from its totals, which may start again', () => {
  let s: Slowed = [];
  const read = (t: number, drops: number, ecnMarks = 0): number | undefined => {
    s = addSlowed(s, t, [cake({ drops, ecnMarks })]);
    return slowedCount(s);
  };
  assert.equal(read(0, 1000), undefined);
  assert.equal(read(2, 1004, 3), 7);
  // the same reading again adds nothing
  const same = s;
  assert.equal(addSlowed(s, 2, [cake({ drops: 1004, ecnMarks: 3 })]), same);
  for (const t of [4, 6, 8, 10]) assert.equal(read(t, 1004, 3), 7);
  // out of the ten seconds
  assert.equal(read(12, 1004, 3), 0);
  assert.equal(read(14, 1010, 3), 6);
  assert.ok(s.length <= 7);
  // set up again: its counters start at nothing
  assert.equal(read(16, 2), undefined);
  assert.equal(read(18, 5), 3);
  // not read for minutes (the tab was hidden): what came in between isn't the last ten seconds'
  assert.equal(read(600, 5005), undefined);
  assert.equal(read(602, 5006), 1);
  assert.deepEqual(addSlowed(s, 20, []), []);
  const none: Slowed = [];
  assert.equal(addSlowed(none, 20, []), none);
});

test('what’s said of the line: which way is full, whose it mostly is, and what the router does about it', () => {
  const limits = { down: 500 * M, up: 50 * M };
  const say = (down: number, up: number, on: boolean | undefined, mostly?: string) => {
    const words = lineWords(lineUses({ down, up }, limits), { on, waitMs: undefined }, mostly);
    return [words.title, words.detail, words.busy];
  };
  assert.deepEqual(say(10 * M, M, true), ['Room to spare', 'Smart Queue is ready for when the line fills.', false]);
  assert.deepEqual(say(10 * M, M, false), ['Room to spare', 'Nothing has to wait.', false]);
  assert.deepEqual(say(420 * M, M, true), ['Download is nearly full', 'Devices take turns, light traffic first.', true]);
  assert.deepEqual(say(490 * M, 45 * M, true, 'tv'), [
    'Download is full',
    'Mostly tv. Devices take turns, light traffic first.',
    true,
  ]);
  assert.deepEqual(say(M, 49 * M, false, 'phone'), [
    'Upload is full',
    'Mostly phone. Smart Queue is off: one queue for all.',
    true,
  ]);
  assert.deepEqual(say(490 * M, 49 * M, undefined), ['Both ways are full', undefined, true]);
  // only the download's speed is known: nothing is said of the upload, which may be full
  const half = lineWords(
    lineUses({ down: M, up: 49 * M }, { down: 500 * M, up: undefined }),
    { on: false, waitMs: undefined },
    'tv',
  );
  assert.deepEqual([half.title, half.busy], ['Download has room', false]);
  assert.match(half.detail ?? '', /^The upload speed isn’t set/);
  assert.deepEqual(
    lineWords(lineUses({ down: M, up: M }, { down: undefined, up: undefined }), { on: false, waitMs: undefined }, undefined),
    {
      title: 'Your router',
      detail: undefined,
      busy: false,
    },
  );
});

test('the processor: its own average, or its cores’ when it gives none', () => {
  assert.equal(coresAverage([0.5, 0.1], 0.4), 0.4);
  assert.equal(coresAverage([0.5, null, 0.1], undefined), 0.3);
  assert.equal(coresAverage([null], undefined), undefined);
  assert.equal(coresAverage([], undefined), undefined);
});

// ---- the drops ----

test('whose the drops are: each device’s part of the line, and what no device accounts for', () => {
  const carries = lineCarries({ down: 500 * M, up: 50 * M }, { down: 0, up: 0 });
  const senders = sendersOf(
    [
      { key: 'tv', down: 250 * M, up: M },
      { key: 'phone', down: 0.5 * M, up: 0.1 * M },
      { key: 'asleep', down: 100, up: undefined },
    ],
    { down: 250.5 * M, up: 26.1 * M },
    carries,
  );
  assert.deepEqual(
    senders.map((s) => s.key),
    ['tv', 'phone', REST],
  );
  const [tv, phone, rest] = [senders.at(0), senders.at(1), senders.at(2)];
  assert.deepEqual(tv?.share, [0.5, 0.02]);
  assert.deepEqual([tv.small, phone?.small, rest?.small], [false, true, false]);
  // all of theirs goes over the line; and 25 Mbit/s up is somebody else's
  assert.ok(tv.outside.every((part) => part > 0.999));
  assert.deepEqual(rest?.share, [0, 0.5]);
  assert.equal(new Set(senders.map((s) => s.lane)).size, 3);

  // devices that move more than the line does copy things to each other
  const [copy] = sendersOf([{ key: 'nas', down: 400 * M, up: 400 * M }], { down: 100 * M, up: 0 }, carries);
  assert.deepEqual(copy?.outside, [0.25, 0]);
  // but not for the little the two counts are apart, nor for what a page like this one asks of the router
  const [near] = sendersOf([{ key: 'pc', down: 50 * M, up: 1.2 * M }], { down: 40 * M, up: 0.4 * M }, carries);
  assert.deepEqual(near?.outside, [1, 1]);
  // with no internet none of it goes there, however little it is
  const [cut] = sendersOf([{ key: 'pc', down: 0.3 * M, up: 0.3 * M }], { down: undefined, up: undefined }, carries);
  assert.deepEqual(cut?.outside, [0, 0]);
  // a line of no known speed: what it has carried, and at least 100 Mbit/s
  assert.deepEqual(lineCarries({ down: undefined, up: undefined }, { down: 300 * M, up: 5 * M }), { down: 300 * M, up: 100 * M });

  // more than there are lanes: the busiest have their own, the rest share the last
  const many = sendersOf(
    Array.from({ length: 9 }, (_, i) => ({ key: String(i), down: (i + 1) * 10 * M, up: 0 })),
    { down: 450 * M, up: 0 },
    carries,
  );
  assert.deepEqual(
    many.filter((s) => s.lane < LANES_EACH - 1).map((s) => s.key),
    ['5', '6', '7', '8'],
  );
  assert.ok(many.every((s) => s.lane >= 0 && s.lane < LANES_EACH));
});

/** A plain map to run the drops on: 200 px from the ball to the stone, 300 on to each device. */
const places: Places = {
  outside: (way) => ({ long: 200, far: 60, at: (s) => ({ x: way === 0 ? s : 200 - s, y: 0 }) }),
  house: (way, key) =>
    key === REST ? undefined : { long: 300, far: 0, at: (s) => ({ x: way === 0 ? 300 + s : 600 - s, y: 0 }) },
  waiting: (way, lane, k) => ({ x: way === 0 ? 290 - 9 * k : 210 + 9 * k, y: 10 * lane }),
  single: (way, k) => ({ x: way === 0 ? 190 - 9 * k : 30 + 9 * k, y: 0 }),
  singleHolds: () => 12,
  singleTail: (k) => 10 + 9 * k,
  city: () => 0,
};
const sender = (key: string, lane: number, share: readonly [number, number], over: Partial<Sender> = {}): Sender => ({
  key,
  lane,
  share,
  outside: [1, 1],
  small: false,
  ...over,
});
/** Runs the map that long, and calls `look` after every step; the same drops every time. */
function run(now: Now, seconds: number, look: (drops: readonly Drop[]) => void, flow = trafficFlow(seeded())): typeof flow {
  for (let i = 0; i < seconds * 60; i++) {
    // a new reading is drawn at once, with no time gone by
    if (i % 120 === 119) flow.step(0, now, places);
    flow.step(1 / 60, now, places);
    for (const d of flow.drops) assert.ok(Number.isFinite(d.x + d.y + d.vx + d.vy), `${d.key}: ${String(d.x)}, ${String(d.y)}`);
    look(flow.drops);
  }
  return flow;
}
function seeded(): () => number {
  let n = 4711;
  return () => {
    n = (n * 16807) % 2147483647;
    return n / 2147483647;
  };
}
/** In a queue, and stopped or shuffling up: not on its way along the stone still. */
const stands = (d: Drop): boolean => d.state === 'wait' && Math.hypot(d.vx, d.vy) < 220;
/** How long, on average, those of a sender's drops that weren't turned back are in a queue, s, its way through the stone among it. */
function queued(now: Now, key: string, way: number): number {
  const waits = new Map<Drop, number>();
  run(now, 40, (drops) => {
    for (const d of drops) {
      if (d.key !== key || d.way !== way) continue;
      if (d.state === 'wait') waits.set(d, (waits.get(d) ?? 0) + 1 / 60);
    }
  });
  return [...waits.values()].reduce((a, b) => a + b, 0) / Math.max(1, waits.size);
}
/** How much longer that is than with nobody else on the line: what the others make it wait. */
const stood = (now: Now, key: string, way = 0): number =>
  queued(now, key, way) - queued({ ...now, senders: now.senders.filter((s) => s.key === key) }, key, way);

test('a full line with Smart Queue: small traffic hardly waits, no lane holds more than it can, and only a slowed line bursts', () => {
  const senders = [sender('tv', 0, [0.95, 0]), sender('call', 1, [0.01, 0], { small: true })];
  const full: Now = { queue: true, full: [true, false], slowing: true, senders };
  let most = 0;
  let standing = 0;
  let burst = 0;
  const flow = trafficFlow(seeded());
  run(
    full,
    40,
    (drops) => {
      const lane = drops.filter((d) => d.state === 'wait' && d.key === 'tv');
      most = Math.max(most, lane.length);
      standing = Math.max(standing, lane.filter(stands).length);
      burst = Math.max(burst, flow.bursts.length);
    },
    flow,
  );
  assert.ok(standing > 1 && standing <= LANE_FITS && most <= LANE_FITS, `${String(standing)}, ${String(most)}`);
  assert.ok(burst > 0, 'something was turned back');
  // the call hardly waits for the TV, whose own stand behind each other
  const [call, tv] = [queued(full, 'call', 0), queued(full, 'tv', 0)];
  assert.ok(stood(full, 'call') < 0.1 && call < 0.75 * tv, `${String(stood(full, 'call'))}: ${String(call)}, ${String(tv)}`);

  // a full line on which the router turns nothing back: nothing bursts
  let quiet = 0;
  const held = trafficFlow(seeded());
  run(
    { ...full, slowing: false },
    40,
    () => {
      quiet += held.bursts.length;
    },
    held,
  );
  assert.equal(quiet, 0);

  // nor with room to spare
  let calm = 0;
  const easy = trafficFlow(seeded());
  run(
    { ...full, full: [false, false], slowing: false, senders: [sender('tv', 0, [0.4, 0.1])] },
    40,
    () => {
      calm += easy.bursts.length;
    },
    easy,
  );
  assert.equal(calm, 0);
});

test('a full line without it: everybody stands in one queue, a call behind the big download', () => {
  const senders = [sender('tv', 0, [0.95, 0.95]), sender('call', 1, [0.01, 0.01], { small: true })];
  for (const way of WAYS) {
    const full: [boolean, boolean] = [way === 0, way === 1];
    const [on, off] = [true, false].map((queue) => stood({ queue, full, slowing: queue, senders }, 'call', way));
    assert.ok((off ?? 0) > 3 * (on ?? 0) && (off ?? 0) > 0.3, `${String(way)}: ${String(on)}, ${String(off)}`);
  }
});

test('nothing jumps across the router: what it passes on is seen to go through it, with Smart Queue, without, and not known', () => {
  for (const queue of [true, false, undefined])
    for (const small of [false, true]) {
      const now = { queue, full: [false, false], slowing: false, senders: [sender('pc', 2, [0.3, 0.3], { small })] } as const;
      const last = new Map<Drop, number>();
      const crossed = [0, 0];
      run(now, 20, (drops) => {
        for (const d of drops) {
          const was = last.get(d);
          last.set(d, d.x);
          // between the router's two sides, 200 and 300
          if (was === undefined || Math.min(was, d.x) < 200 || Math.max(was, d.x) > 300) continue;
          crossed[d.way] = (crossed[d.way] ?? 0) + 1;
          assert.ok(Math.abs(d.x - was) < 10, `${String(queue)}: ${String(was)} to ${String(d.x)}`);
        }
      });
      // twenty steps at the least each, a third of a second
      const drops = [...last.keys()];
      for (const way of WAYS)
        assert.ok((crossed[way] ?? 0) > 8 * drops.filter((d) => d.way === way).length, `${String(queue)}, ${String(way)}`);
    }
});

test('what one device sends to another goes into the router and out to it; with nobody known to get it, it ends in there', () => {
  const nas = sender('nas', 0, [0, 0.4], { outside: [1, 0] });
  const tv = sender('tv', 1, [0.4, 0], { outside: [0, 1] });
  const now = { queue: true, full: [false, false], slowing: false } as const;
  const [sent, got] = [new Set<Drop>(), new Set<Drop>()];
  run({ ...now, senders: [nas, tv] }, 20, (drops) => {
    for (const d of drops) {
      if (d.key === 'nas') sent.add(d);
      else if (d.state === 'out' && d.way === 0) got.add(d);
      assert.ok(d.x > 200, 'never on the line');
    }
  });
  const handed = [...sent].filter((d) => got.has(d)).length;
  assert.ok(handed > 10 && got.size - handed < 0.3 * got.size, `${String(handed)} of ${String(got.size)}`);

  let [deepest, end] = [600, 0];
  run({ ...now, senders: [nas] }, 20, (drops) => {
    for (const d of drops) {
      if (d.state === 'home') end++;
      deepest = Math.min(deepest, d.x);
    }
  });
  assert.ok(end > 0 && deepest < 290 && deepest > 200, `${String(end)}, ${String(deepest)}`);
});

test('drops never pile up: many devices, an idle map, one that leaves, and Smart Queue switched on and off', () => {
  const senders = Array.from({ length: 30 }, (_, i) => sender(String(i), i % LANES_EACH, [0.9, 0.9]));
  const now: Now = { queue: true, full: [true, true], slowing: true, senders };
  let most = 0;
  const flow = run(now, 20, (drops) => {
    most = Math.max(most, drops.length);
  });
  assert.ok(most < 400, String(most));
  run({ ...now, queue: false }, 10, () => undefined, flow);
  run({ ...now, senders: senders.slice(1) }, 10, () => undefined, flow);
  assert.ok(!flow.drops.some((d) => d.key === '0' && d.state === 'wait'), 'one that left waits no more');
  run({ ...now, full: [false, false], senders: [] }, 10, () => undefined, flow);
  assert.equal(flow.drops.length, 0);
});

test('what stays in the house doesn’t cross the line, and what no row accounts for goes no further than the router', () => {
  run(
    { queue: true, full: [false, false], slowing: false, senders: [sender('nas', 0, [0.5, 0.5], { outside: [0, 0] })] },
    10,
    (drops) => {
      for (const d of drops) assert.ok(d.x > 200, `on the line: ${String(d.x)}`);
    },
  );
  run({ queue: true, full: [false, false], slowing: false, senders: [sender(REST, 0, [0.5, 0.5])] }, 10, (drops) => {
    for (const d of drops) assert.ok(d.x < 301, `past the router: ${String(d.x)}`);
  });
});

test('the rows: they fit the room they’re given, spread a little when few, and scroll only when every one is listed', () => {
  for (const [width, height] of [
    [1240, 410],
    [900, 410],
    [620, 410],
    [620, 430],
    [350, undefined],
  ] as const) {
    const slots = slotsFor(width, height);
    const at = `${String(width)} by ${String(height)}, ${String(slots)} slots`;
    assert.ok(slots >= 2, at);
    for (let rows = 1; rows <= slots; rows++) {
      const { list, height: tall } = mapLayout({ width, height, branches: 2, rows, dense: false });
      const last = list.first + (rows - 1) * list.pitch + list.row / 2;
      assert.ok(list.first - list.row / 2 >= 0, `${at}, ${String(rows)}: first`);
      assert.ok(list.top + last <= tall + 0.5, `${at}, ${String(rows)}: last ends at ${String(list.top + last)}`);
      assert.ok(list.pitch >= list.row + 4, `${at}, ${String(rows)}: apart`);
      assert.equal(list.content, list.height, `${at}, ${String(rows)}: no scrolling`);
    }
  }
  const all = mapLayout({ width: 1240, height: 410, branches: 2, rows: 20, dense: true }).list;
  assert.equal(all.content, 20 * all.pitch);
  assert.ok(all.content > all.height);
  // a list too narrow for a name and both rates on one line keeps two lines, and scrolls further
  const narrow = mapLayout({ width: 900, height: 410, branches: 2, rows: 20, dense: true }).list;
  assert.equal(narrow.dense, false);
  assert.ok(narrow.row > all.row && narrow.content === 20 * narrow.pitch && narrow.content > all.content);
  // on a phone the card grows instead
  const phone = mapLayout({ width: 350, height: undefined, branches: 2, rows: 20, dense: true });
  assert.equal(phone.kind, 'narrow');
  assert.equal(phone.list.content, phone.list.height);
  assert.equal(phone.height, phone.list.top + phone.list.content);
});

test('a spring glides: from rest to its target without passing it, the same at any frame rate, then rests exactly', () => {
  const run = (hz: number, seconds: number): Spring[] => {
    const out: Spring[] = [{ at: 0, speed: 0 }];
    for (let i = 0; i < hz * seconds; i++) out.push(spring(out.at(-1) ?? { at: 0, speed: 0 }, 100, 1 / hz, 8.5));
    return out;
  };
  const sixty = run(60, 2);
  for (const [i, s] of sixty.entries()) {
    assert.ok(s.at <= 100, `past it at ${String(i)}: ${String(s.at)}`);
    assert.ok(i === 0 || s.at >= (sixty[i - 1]?.at ?? 0), `back at ${String(i)}`);
  }
  // it starts gently: the first step is smaller than the ones after it
  const step = (i: number): number => (sixty[i + 1]?.at ?? 0) - (sixty[i]?.at ?? 0);
  assert.ok(step(0) < step(3));
  assert.deepEqual(sixty.at(-1), { at: 100, speed: 0 });
  assert.ok(Math.abs((run(120, 0.2).at(-1)?.at ?? 0) - (run(60, 0.2).at(-1)?.at ?? 0)) < 0.01);
});

test('a glide is the same spring, wherever it’s worked out: by its time alone, and as the browser is given it', () => {
  const g = glideTo(resting(0), 300, 8.5, 1000);
  // stepped frame by frame, or asked for a moment
  let s: Spring = { at: 0, speed: 0 };
  for (let i = 0; i < 30; i++) s = spring(s, 300, 1 / 60, 8.5);
  assert.ok(Math.abs(glideAt(g, 1500).at - s.at) < 0.001);
  assert.equal(glideAt(g, 900).at, 0, 'not before it sets out');
  assert.deepEqual(glideAt(g, Infinity), { at: 300, speed: 0 });
  // sent elsewhere on its way, it goes on from there, no slower at once
  const on = glideTo(g, 100, 8.5, 1200);
  assert.deepEqual(glideAt(on, 1200), glideAt(g, 1200));
  // the browser goes straight between the places it's given: never far off the spring
  const path = glidePath(on, 1250);
  assert.ok(path !== undefined);
  assert.equal(path.places[0]?.offset, 0);
  assert.deepEqual(path.places.at(-1), { offset: 1, at: 100 });
  for (const [i, p] of path.places.entries()) {
    const next = path.places[i + 1];
    if (next === undefined) break;
    const middle = glideAt(on, 1250 + (path.ms * (p.offset + next.offset)) / 2).at;
    assert.ok(Math.abs((p.at + next.at) / 2 - middle) < 1, `${String(i)}: ${String((p.at + next.at) / 2 - middle)} px off`);
  }
  assert.equal(glidePath(resting(40), 1250), undefined, 'one that’s there has no way to go');
});

test('how finely the ball is drawn: coarser while that helps, and as fine as it was when it doesn’t', () => {
  const run = (f: ReturnType<typeof fineness>, seconds: number, each: (f: Fine) => number): Fine => {
    for (let t = 0; t < seconds;) {
      const s = each(f.now());
      f.step(s);
      t += s;
    }
    return f.now();
  };
  const whole = { fine: 1, every: 1 };
  assert.deepEqual(
    run(fineness(), 30, () => 1 / 60),
    whole,
    'a quick chip',
  );
  // one late frame every two seconds, as when the page is busy
  let n = 0;
  assert.deepEqual(
    run(fineness(), 30, () => (n++ % 120 === 0 ? 0.05 : 1 / 60)),
    whole,
    'a late frame now and then',
  );
  assert.deepEqual(
    run(fineness(), 30, () => 1 / 30),
    whole,
    'a screen that shows 30 a second whatever is drawn',
  );
  const weak = run(fineness(), 30, ({ fine, every }) => 0.012 + (0.03 * fine * fine) / every);
  assert.ok(weak.fine < 1 && weak.every > 0, 'a weak chip gets a coarser one');
  assert.equal(
    run(fineness(), 60, ({ fine, every }) => 0.041 + (0.2 * fine * fine) / Math.max(1, every)).every,
    0,
    'a hopeless one none',
  );
});

test('a device’s kind, from a name that says it, and none from one that doesn’t', () => {
  const kinds: Record<string, ReturnType<typeof deviceKind>> = {
    'Sam’s iPhone': 'phone',
    'Samsung-Galaxy-S24-Ultra-of-Alex': 'phone',
    'Galaxy-Tab-S9': 'tablet',
    'iPad-Air-11-inch': 'tablet',
    'Sam’s MacBook Pro (16-inch, 2024)': 'laptop',
    'DESKTOP-7Q2LX9K': 'computer',
    'lounge-apple-tv-4k': 'tv',
    'PlayStation-5-Digital-Edition': 'console',
    'kitchen-echo-show-8': 'speaker',
    'Apple-Watch': 'watch',
    'front-door-cam': 'camera',
    'Front doorbell': 'doorbell',
    'Hallway light': 'light',
    'Synology NAS': 'storage',
    // words within other words don't count
    Campbell: undefined,
    'delightful-thing': undefined,
    '192.168.1.31': undefined,
  };
  for (const [name, kind] of Object.entries(kinds)) assert.equal(deviceKind(name), kind, name);
  assert.equal(deviceKind(undefined), undefined);
});

test('the line speed’s boxes: Mbit/s typed, kbit/s kept, an empty one left out, and what isn’t a speed refused', () => {
  assert.deepEqual(lineForm({ down: 900_000, up: 67_500 }), { down: '900', up: '67.5' });
  assert.deepEqual(lineForm({}), { down: '', up: '' });
  assert.deepEqual(lineSpeedFrom({ down: ' 900 ', up: '' }), { down: 900_000, up: undefined });
  for (const kbit of [1, 67_500, 8_123_456, 100_000_000])
    assert.equal(lineSpeedFrom(lineForm({ down: kbit })).down, kbit, String(kbit));
  const ok = (down: string): boolean => lineFormSchema.safeParse({ down, up: '' }).success;
  for (const v of ['', ' ', '1', '67.5', '0.001', '100000']) assert.ok(ok(v), `“${v}”`);
  for (const v of ['0', '-5', '100001', '1e3', '12.3456', '1,000', 'fast', '0x10']) assert.ok(!ok(v), `“${v}”`);
});
