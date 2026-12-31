import assert from 'node:assert/strict';
import test from 'node:test';
import type { Conn, Connections } from '../src/features/lan/connections-api.ts';
import type { PriorityContext } from '../src/features/priorities/priority-context.ts';
import {
  byAddress,
  connectionProblem,
  indexDevices,
  matchOf,
  possibleMatches,
  presetIndex,
  projectSnapshot,
  proposal,
  reviewRules,
  ruleFromConnection,
  serviceGroups,
  setApart,
  sourceOf,
  sourcesIn,
  stillIts,
} from '../src/features/priorities/priority-candidates.ts';
import { newRule, rule, type PriorityRule } from '../src/features/priorities/priority-presets.ts';
import { priorityData, priorityFormSchema, toChanges } from '../src/features/priorities/model.ts';
import { section } from './uci-fixture.ts';

const mac = '02:00:00:00:00:50';
const owner = '192.168.1.50';
const v6 = 'fd00::50';
const context: PriorityContext = {
  routerAddresses: ['192.168.1.1', '192.0.2.1', 'fd00::1'],
  localPrefixes: ['192.168.1.0/24', '192.168.2.0/24', 'fd00::/64'],
  remoteAccessPrefixes: ['10.3.0.0/24'],
  sourceNetworks: [
    { prefix: '192.168.1.0/24', network: 'lan', main: true },
    { prefix: 'fd00::/64', network: 'lan', main: true },
    { prefix: '192.168.2.0/24', network: 'guest', main: false },
    // the large networks the capped samples below fill
    { prefix: '10.1.0.0/16', network: 'net1', main: false },
    { prefix: '10.2.0.0/16', network: 'net2', main: false },
  ],
  routeSkips: [],
  zones: { lan: ['lan'], guest: ['guest'] },
  hasDscpRules: true,
};
const known = { mac, name: 'Console', ips: [owner, v6] };
const index = indexDevices([known], context);
const udp: Conn = {
  l3: 'ipv4',
  l4: 'udp',
  owner,
  remote: '203.0.113.8',
  lport: 45001,
  rport: 19132,
  state: null,
  inbound: false,
  offloaded: true,
  in_bytes: 400,
  out_bytes: 115,
};
const six: Conn = { ...udp, l3: 'ipv6', owner: v6, remote: '2001:db8:0:0:0:0:0:9', rport: 19133 };
const tcp: Conn = { ...udp, l4: 'tcp', rport: 443 };
const proposed = (row: Conn) => ({ ...proposal(row, 1000, sourceOf(row.owner, index)), priority: 'gaming' as const });
const exact: PriorityRule = {
  name: 'Console',
  enabled: true,
  device: mac,
  protocol: 'udp',
  ports: '19132',
  subnet: '203.0.113.8/32',
  matchDscp: 0,
  priority: 'gaming',
};

test('an explicit rule contains only the reviewed fields, with host CIDR and no client port', () => {
  assert.deepEqual(ruleFromConnection(proposed(udp), index, context), { value: exact });
  assert.deepEqual(ruleFromConnection(proposed(six), index, context).value, {
    ...exact,
    subnet: '2001:db8::9/128',
    ports: '19133',
  });
  const wide = ruleFromConnection(
    { ...proposed(six), match: { ...matchOf(six), subnet: '', sourcePorts: '45001', matchDscp: undefined } },
    index,
    context,
  ).value;
  assert.ok(wide);
  assert.equal('matchDscp' in wide, false);
  assert.equal(wide.sourcePorts, '45001');
  assert.equal(wide.subnet, '');
  assert.ok(rule.safeParse(wide).success);
  assert.match(ruleFromConnection(proposed(tcp), index, context).error ?? '', /UDP/);
  assert.equal(ruleFromConnection({ ...proposed(tcp), priority: 'video' }, index, context).value?.protocol, 'tcp');
  assert.equal(possibleMatches([udp, { ...udp, remote: '203.0.113.20' }, six, tcp], [exact], index, context), 1);
  assert.equal(
    possibleMatches([udp, { ...udp, remote: '203.0.113.20' }, six, tcp], [{ ...exact, subnet: '' }], index, context),
    2,
  );
});

test('a match adjusted with the rule row’s own fields makes the rule those fields say, checked as a row is', () => {
  const video = { ...proposed(tcp), priority: 'video' as const };
  // a range of the service's ports on a provider's whole network, either protocol kept Normal
  const adjusted = ruleFromConnection(
    {
      ...video,
      priority: 'normal',
      match: { protocol: 'any', ports: '443-445', subnet: '203.0.113.0/24', sourcePorts: '', matchDscp: 46 },
    },
    index,
    context,
  ).value;
  assert.deepEqual(adjusted, {
    name: 'Console',
    enabled: true,
    device: mac,
    protocol: 'any',
    ports: '443-445',
    subnet: '203.0.113.0/24',
    matchDscp: 46,
    priority: 'normal',
  });
  assert.ok(rule.safeParse(adjusted).success);
  // the row's checks apply: a promotion needs a protocol and a port, Gaming needs UDP, ports and subnets are read
  for (const [patch, message] of [
    [{ protocol: 'any' as const }, /protocol and a specific/],
    [{ ports: '' }, /protocol and a specific/],
    [{ ports: '0-70000' }, /between 1 and 65535/],
    [{ subnet: 'example.com' }, /destination subnet/],
    [{ ports: '1-65535' }, /narrower/],
  ] as const)
    assert.match(ruleFromConnection({ ...video, match: { ...matchOf(tcp), ...patch } }, index, context).error ?? '', message);
  // a UDP connection turned to TCP can no longer be Gaming
  assert.match(
    ruleFromConnection({ ...proposed(udp), match: { ...matchOf(udp), protocol: 'tcp' } }, index, context).error ?? '',
    /UDP/,
  );
  // a client port alone is a match of its own
  assert.equal(
    ruleFromConnection({ ...video, match: { ...matchOf(tcp), ports: '', sourcePorts: '3074' } }, index, context).value
      ?.sourcePorts,
    '3074',
  );
  // nothing changed: the connection's own match
  assert.deepEqual(matchOf(tcp), { protocol: 'tcp', ports: '443', subnet: '203.0.113.8/32', matchDscp: 0 });
});

test('router, inbound, ambiguous families, special, local and remote-access traffic cannot become candidates', () => {
  for (const invalid of [
    { owner: 'router' },
    { owner: '192.168.1.1' },
    { owner: '10.3.0.8' },
    { owner: '192.168.1.0/24' },
    { owner: '' },
    { l4: 'icmp' },
    { owner: v6 },
    { remote: '192.168.2.1' },
    { remote: '192.0.2.1' },
    { remote: '127.0.0.1' },
    { remote: '224.0.0.1' },
    { remote: 'fd00::8' },
    { remote: 'bad' },
    { inbound: true },
    { rport: 0 },
    { rport: null },
    { rport: 65536 },
    { rport: 12.5 },
  ]) {
    const c = { ...udp, ...invalid };
    assert.ok(connectionProblem(c, context) !== undefined, JSON.stringify(invalid));
    assert.equal(ruleFromConnection(proposed(c), index, context).value, undefined);
  }
  assert.equal(connectionProblem({ ...six, remote: 'fe80::1' }, context) !== undefined, true);
  assert.equal(connectionProblem(tcp, context), undefined);
});

test('a changed or ambiguous owner must be reviewed and unknown IPv6 stays scoped to that exact address', () => {
  const other = { ...known, mac: '02:00:00:00:00:51' };
  for (const replacement of [indexDevices([other]), indexDevices([known, other]), indexDevices([])]) {
    assert.match(ruleFromConnection(proposed(udp), replacement, context).error ?? '', /changed/);
  }
  const none = indexDevices([]);
  const ip = sourceOf(six.owner, none);
  assert.equal(ruleFromConnection({ ...proposed(six), source: ip }, none, context).value?.device, v6);
  assert.equal(
    ruleFromConnection({ ...proposed(udp), source: { key: 'any', label: 'Any', ips: [owner] } }, index, context).value,
    undefined,
  );
});

test('behind a repeater, one address taken apart is a source of its own, with the repeater’s MAC still on its frames', () => {
  const repeater = '02:aa:00:00:00:01';
  const child = '02:bb:00:00:00:02';
  const hall = { mac: repeater, name: 'Hall', ips: ['192.168.1.60', '192.168.1.61', '192.168.1.62'] };
  const frames = indexDevices([hall], context);
  const apart = byAddress('192.168.1.61', 'Server', [child, repeater]);
  const own = setApart(frames, apart);
  const at = (n: number): Conn => ({ ...udp, owner: `192.168.1.${String(n)}` });
  assert.equal(sourceOf('192.168.1.61', frames).key, repeater);
  assert.deepEqual(sourceOf('192.168.1.61', own), { key: '192.168.1.61', label: 'Server', ips: ['192.168.1.61'] });
  // the repeater and what else is behind it stay as they are
  for (const n of [60, 62]) assert.equal(sourceOf(at(n).owner, own).key, repeater);
  assert.deepEqual([frames.known.size, own.known.size], [1, 2]);

  // a rule for it is by that address, and takes none of the others' traffic
  const draft = { ...proposal(at(61), 1000, apart.source), priority: 'gaming' as const };
  const mine = ruleFromConnection(draft, own, context).value;
  assert.ok(mine);
  assert.equal(mine.device, '192.168.1.61');
  assert.equal(possibleMatches([at(60), at(61), at(62)], [mine], own, context), 1);
  // one for the repeater, by its MAC, takes them all, and so comes before it
  const all = { ...mine, name: 'Hall', device: repeater };
  assert.equal(possibleMatches([at(60), at(61), at(62)], [all], own, context), 3);
  assert.equal(reviewRules([all], [mine], false, own).earlier, 0);
  // one by its own MAC takes nothing
  assert.equal(possibleMatches([at(60), at(61), at(62)], [{ ...mine, device: child }], own, context), 0);

  // each with its own connections in the list
  const rows = [at(60), at(61), at(61)].map((c, i) => ({ ...c, lport: 45000 + i }));
  const devices = [60, 61].map((n) => ({ addr: `192.168.1.${String(n)}`, n: n - 59, bytes: 3, in: 1, out: 2 }));
  assert.deepEqual(
    sourcesIn(snapshot(rows, 1000, { devices }), own).map((s) => [s.key, s.n]),
    [
      [repeater, 1],
      ['192.168.1.61', 2],
    ],
  );
});

test('an address somebody else has now, or two at once, isn’t taken apart; one nobody answers for, or its own, is', () => {
  const [child, repeater, other] = ['02:bb:00:00:00:02', '02:aa:00:00:00:01', '02:cc:00:00:00:03'];
  const apart = byAddress('192.168.1.61', 'Server', [child, repeater]);
  const held = (...macs: string[]) =>
    indexDevices(
      macs.map((m) => ({ mac: m, name: undefined, ips: ['192.168.1.61'] })),
      context,
    );
  for (const [index, still] of [
    [held(repeater), true],
    [held(child), true],
    [held(), true],
    [held(other), false],
    [held(repeater, other), false],
  ] as const) {
    assert.equal(stillIts(apart, index), still);
    assert.equal(setApart(index, apart).known.has('192.168.1.61'), still);
  }
});

function snapshot(rows: Conn[], at = 1000, patch: Partial<Connections> = {}) {
  const devices = rows.map((c) => ({ addr: c.owner, n: 1, bytes: 3, in: 1, out: 2 }));
  const data = {
    rows,
    devices,
    partial: false,
    cut: 0,
    cost_ms: 0,
    total: rows.length,
    count: rows.length,
    max: 1000,
    offloaded: 0,
    family: { ipv4: rows.length, ipv6: 0 },
    proto: { udp: rows.length, tcp: 0, other: 0 },
    ...patch,
  };
  return projectSnapshot(data, { rows: 100 }, at, index, context);
}

test('comparison follows the canonical tuple across row moves before grouping changing client ports', () => {
  const next = { ...udp, lport: 46000 };
  const old = snapshot([tcp, udp, six]);
  const current = snapshot([{ ...six, remote: '2001:db8::9' }, { ...udp, in_bytes: 1000 }, tcp, next], 2000);
  const grouped = serviceGroups(current, old);
  assert.equal(grouped.length, 3);
  assert.equal(grouped[0]?.change, 'First seen in this snapshot');
  assert.equal(grouped[0].rows.length, 2);
  assert.equal(grouped[0].received, 1400);
  assert.equal(grouped[1]?.change, undefined);
  assert.equal(serviceGroups(snapshot([{ ...udp, out_bytes: 200 }], 2000), old)[0]?.change, 'More data seen');
  for (const invalid of [
    snapshot([{ ...udp, out_bytes: 10, in_bytes: 800 }], 2000),
    snapshot([udp, udp], 2000),
    snapshot([{ ...udp, lport: null }], 2000),
    snapshot([next], 2000, { cut: 1 }),
    snapshot([next], 2000, { partial: true }),
    { ...current, signature: 'another filter' },
  ])
    assert.equal(
      serviceGroups(invalid, old).some((g) => g.change !== undefined),
      false,
    );
});

test('a capped connection sample keeps selected addresses, combines frame-backed families and preserves quiet devices', () => {
  const devices = Array.from({ length: 400 }, (_, i) => ({
    addr: '10.1.' + String(Math.floor(i / 200)) + '.' + String((i % 200) + 1),
    n: 1,
    bytes: 10,
    in: 8,
    out: 2,
  }));
  devices.push({ addr: owner, n: 1, bytes: 15, in: 8, out: 7 }, { addr: v6, n: 2, bytes: 300, in: 200, out: 100 });
  const sample = snapshot([udp, six], 1000, { devices });
  assert.equal(sample.devices.length, 256);
  assert.equal(sample.limited, true);
  const console = sourcesIn(sample, index).find((d) => d.key === mac);
  assert.equal(console?.n, 3);
  assert.equal(console.sent, 107);
  assert.equal(console.received, 208);
  assert.equal(sourcesIn(snapshot([]), index)[0]?.label, 'Console');
});

test('port hints respect transport, server prefix, source range, Bedrock families and disjoint League ranges', () => {
  const clue = presetIndex([
    {
      name: 'Limited service',
      services: [{ protocol: 'udp', priority: 'video', ports: '19132', sourcePorts: '45000-45002', subnet: '203.0.113.0/24' }],
    },
  ]);
  assert.deepEqual(
    clue(udp).map((h) => h.preset.name),
    ['Minecraft Bedrock', 'Limited service'],
  );
  assert.equal(clue(six)[0]?.preset.name, 'Minecraft Bedrock');
  assert.equal(
    clue({ ...six, rport: 19132 }).some((h) => h.preset.name === 'Minecraft Bedrock'),
    false,
  );
  assert.equal(clue({ ...udp, lport: 12 })[1]?.reason, 'Remote port only');
  assert.equal(clue({ ...udp, remote: '192.0.2.50' })[1]?.reason, 'Remote port only');
  assert.equal(clue({ ...udp, l4: 'tcp' }).length, 0);
  assert.deepEqual(
    [5001, 6000, 7002].map((rport) => clue({ ...udp, rport }).filter((h) => h.preset.name === 'League of Legends').length),
    [1, 0, 1],
  );
  assert.deepEqual(
    clue({ ...udp, rport: 7002 }).map((h) => h.preset.name),
    ['League of Legends', 'Rocket League', 'VALORANT'],
  );
});

test('earlier rules are never silently reordered and disabled duplicates and both size limits block the addition', () => {
  assert.equal(reviewRules([{ ...exact, enabled: false, name: 'Older name' }], [exact], false).duplicate, 0);
  const covered = reviewRules([newRule(mac)], [exact], false);
  assert.equal(covered.earlier, 0);
  assert.equal(covered.before, true);
  assert.equal(reviewRules([{ ...exact, priority: 'video' }], [exact], false).same, 0);
  assert.match(reviewRules(Array<PriorityRule>(64).fill(newRule(owner)), [exact], false).problem ?? '', /64 rules/);
  assert.match(
    reviewRules(Array<PriorityRule>(61).fill({ ...exact, device: owner, name: '界'.repeat(64) }), [exact], false).problem ?? '',
    /16 KiB/,
  );
});

test('a reviewed console rule goes into the existing queue and policy transaction', () => {
  const data = priorityData({
    sqm: [
      section('queue', 'wan', {
        enabled: '1',
        interface: 'eth1',
        download: '800000',
        upload: '60000',
        qdisc: 'cake',
        script: 'piece_of_cake.qos',
      }),
    ],
    firewall: [section('defaults', 'cfg01')],
    milkflint: [],
    wanDevice: 'eth1',
    wanProto: 'dhcp',
    devices: ['eth1'],
  });
  const form = priorityFormSchema(data).parse({ ...data.form, custom: true, rules: [exact] });
  const changes = toChanges(form, data);
  assert.deepEqual([...new Set(changes.map((c) => c.config))].sort(), ['milkflint', 'sqm']);
  assert.ok(changes.some((c) => (c.op === 'add' || c.op === 'set') && c.values['rules'] === JSON.stringify(form.rules)));
});

test('projectSnapshot canonicalizes IPv6 owners, ignores excluded addresses for cap, and deduplicates scope signatures', () => {
  const fillers = Array.from({ length: 256 }, (_, i) => ({
    addr: '10.2.' + String(Math.floor(i / 200)) + '.' + String((i % 200) + 1),
    n: 1,
    bytes: 10,
    in: 5,
    out: 5,
  }));
  // Excluded owners past 256 must not falsely report limited.
  const notLimited = projectSnapshot(
    {
      rows: [],
      devices: [
        ...fillers,
        { addr: 'router', n: 5, bytes: 50, in: 25, out: 25 },
        { addr: '10.3.0.8', n: 1, bytes: 10, in: 5, out: 5 },
      ],
      partial: false,
      cut: 0,
      cost_ms: 0,
      total: 258,
      count: 258,
      max: 1000,
      offloaded: 0,
      family: { ipv4: 258, ipv6: 0 },
      proto: { udp: 258, tcp: 0, other: 0 },
    },
    { rows: 100 },
    1000,
    index,
    context,
  );
  assert.equal(notLimited.limited, false);
  assert.equal(notLimited.devices.length, 256);

  // Requested canonical IPv6 owner must match an uncompressed/uppercase entry past index 256.
  const v6Owner = projectSnapshot(
    {
      rows: [],
      devices: [...fillers, { addr: 'FD00:0000::50', n: 4, bytes: 400, in: 200, out: 200 }],
      partial: false,
      cut: 0,
      cost_ms: 0,
      total: 257,
      count: 257,
      max: 1000,
      offloaded: 0,
      family: { ipv4: 256, ipv6: 1 },
      proto: { udp: 257, tcp: 0, other: 0 },
    },
    { rows: 200, addrs: ['fd00::50', 'FD00:0::50'] },
    1000,
    index,
    context,
  );
  assert.equal(v6Owner.limited, true);
  assert.equal(v6Owner.devices[0]?.addr, 'fd00::50');
  const deduped = projectSnapshot(
    {
      rows: [],
      devices: [],
      partial: false,
      cut: 0,
      cost_ms: 0,
      total: 0,
      count: 0,
      max: 1000,
      offloaded: 0,
      family: { ipv4: 0, ipv6: 0 },
      proto: { udp: 0, tcp: 0, other: 0 },
    },
    { rows: 200, addrs: ['fd00::50'] },
    2000,
    index,
    context,
  );
  assert.equal(v6Owner.signature, deduped.signature);
});

test('possibleMatches handles any-device, CIDR subnets, uppercase MACs, and disabled rules, and presetIndex hints IPv6-only ports6', () => {
  const rows = [udp, { ...udp, owner: '192.168.1.99' }, six, tcp];
  assert.equal(possibleMatches(rows, [{ ...exact, device: 'any', subnet: '' }], index, context), 2);
  assert.equal(possibleMatches(rows, [{ ...exact, device: '192.168.1.0/24', subnet: '' }], index, context), 2);
  assert.equal(possibleMatches(rows, [{ ...exact, device: mac.toUpperCase() }], index, context), 1);
  assert.equal(possibleMatches(rows, [{ ...exact, enabled: false }], index, context), 0);

  const v6Hint = presetIndex([
    {
      name: 'IPv6 only game',
      services: [{ protocol: 'udp', priority: 'gaming', ports: '', ports6: '19133', subnet: '2001:db8:99::/48' }],
    },
  ]);
  const clues = v6Hint(six).filter((h) => h.preset.name === 'IPv6 only game');
  assert.equal(clues.length, 1);
  assert.equal(clues[0]?.reason, 'Remote port only');
});

test('a match count follows the worker: no rule for a policy-routed device, no gaming preset off the main LAN, no source outside the covered networks', () => {
  const open = { ...exact, subnet: '' };
  const guestOwner = '192.168.2.60';
  const guestRow = { ...udp, owner: guestOwner };
  const rows = [udp, guestRow];
  assert.equal(possibleMatches(rows, [{ ...open, device: 'any' }], index, context), 2);
  // The main LAN's chain alone runs a gaming preset.
  const gaming = { ...open, device: 'any', priority: 'gaming' as const, preset: true };
  assert.equal(possibleMatches(rows, [gaming], index, context), 1);
  assert.equal(possibleMatches([guestRow], [gaming], index, context), 0);
  // Send through a VPN names the console: the worker returns before any rule.
  const named = { ...context, routeSkips: [{ zone: 'lan', only: [mac], except: [] }] };
  assert.equal(possibleMatches(rows, [{ ...open, device: 'any' }], index, named), 1);
  assert.equal(possibleMatches([udp], [exact], index, named), 0);
  // Every device of the zone but the console.
  const others = { ...context, routeSkips: [{ zone: 'lan', only: [], except: [mac] }] };
  assert.equal(possibleMatches(rows, [{ ...open, device: 'any' }], index, others), 2);
  // A tunnel put in an inside zone by hand is tracked as local, and no chain takes its packets.
  const tunnelled = { ...udp, owner: '10.9.0.2' };
  assert.match(connectionProblem(tunnelled, context) ?? '', /outside the home, guest and VLAN networks/);
  assert.equal(possibleMatches([tunnelled], [{ ...open, device: 'any' }], index, context), 0);
  // Without the networks (an older caller) nothing is ruled out by them.
  assert.equal(connectionProblem(tunnelled, { ...context, sourceNetworks: [] }), undefined);
});
