import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  localEndpoint,
  omittedFields,
  outsideSources,
  routeSkip,
  sourceNetwork,
  unsupportedOwner,
} from '../src/features/priorities/priority-context.ts';
import { priorityData, priorityFormSchema, severalIssue, toChanges } from '../src/features/priorities/model.ts';
import { internetQueue, sqmData, type SqmSources, toChanges as smartQueueChanges } from '../src/features/sqm/model.ts';
import { newRule } from '../src/features/priorities/priority-presets.ts';
import { wanted } from '../src/features/tailscale/build.ts';
import { DEFAULTS } from '../src/features/tailscale/model.ts';
import { applied, presentOf, section } from './uci-fixture.ts';

const wan = section('queue', 'internet', {
  interface: 'pppoe-wan',
  enabled: '1',
  qdisc: 'cake',
  script: 'piece_of_cake.qos',
  download: '250000',
  upload: '30000',
  iqdisc_opts: 'nat ingress dual-dsthost rtt 85ms',
  eqdisc_opts: 'dual-srchost nat ack-filter memlimit 6000000 fwmark 0xff',
});
const other = ['wg_out', 'ovpn_out2', 'br-guest', 'br-net1', 'sld020000000001', 'slu020000000001'].map((d) =>
  section('queue', d, { interface: d, enabled: '1' }),
);
const firewall = [
  section('zone', 'home', { name: 'lan', network: ['lan', 'iot'] }),
  section('zone', 'internet', { name: 'wan', network: 'wan', masq: '1' }),
  section('rule', 'wg_out_mark_lan', {
    target: 'MARK',
    src: 'lan',
    dest: '*',
    src_mac: ['!02:00:00:00:00:50'],
    set_xmark: '0x10000000/0xf0000000',
  }),
  section('rule', 'remark', { target: 'DSCP', set_dscp: 'CS1' }),
];
const sources: SqmSources = {
  sqm: [...other, wan],
  firewall,
  milkflint: [],
  wanDevice: 'pppoe-wan',
  wanProto: 'pppoe',
  devices: ['eth1', 'pppoe-wan'],
  network: {
    config: [],
    interfaces: [
      {
        interface: 'lan',
        proto: 'static',
        'ipv4-address': [{ address: '192.168.1.1', mask: 24 }],
        'ipv6-prefix-assignment': [{ address: '2001:db8:1::', mask: 64 }],
      },
      { interface: 'iot', proto: 'static', 'ipv4-address': [{ address: '192.168.2.1', mask: 24 }] },
      { interface: 'wan', proto: 'pppoe', 'ipv4-address': [{ address: '203.0.113.60', mask: 24 }] },
      { interface: 'wg_in', proto: 'wireguard', 'ipv4-address': [{ address: '10.8.0.1', mask: 24 }] },
      { interface: 'ovpn_in', proto: 'none', 'ipv6-address': [{ address: 'fd00:12::1', mask: 64 }] },
    ],
  },
};

test('connection scope follows router addresses, inside zones and server tunnels without treating every private address as local', () => {
  const ctx = priorityData(sources).context;
  assert.equal(ctx.routeSkips.length, 1);
  assert.equal(ctx.hasDscpRules, true);
  for (const dest of [
    '127.0.0.2',
    '169.254.1.1',
    '224.0.0.251',
    '255.255.255.255',
    'fe90::2',
    '::1',
    'ff02::1',
    '192.168.1.4',
    '192.168.2.31',
    '2001:0db8:0001::22',
    '203.0.113.60',
    '10.8.0.33',
    'fd00:12::42',
  ]) {
    assert.ok(localEndpoint(dest, ctx), dest);
  }
  for (const dest of ['10.19.2.5', '203.0.113.41', '2001:db8:2::f', 'fd00:20::f']) assert.ok(!localEndpoint(dest, ctx), dest);
  for (const owner of ['10.8.0.33', 'fd00:12::42', '203.0.113.60', '192.168.1.1', 'router'])
    assert.ok(unsupportedOwner(owner, ctx));
  assert.equal(unsupportedOwner('192.168.1.4', ctx), false);
  const disabled = priorityData({
    ...sources,
    firewall: [
      section('rule', 'vpn', { target: 'MARK', src: 'lan', dest: '*', enabled: '0' }),
      section('rule', 'other', { target: 'DSCP', enabled: '0' }),
    ],
  }).context;
  assert.equal(disabled.routeSkips.length, 0);
  assert.equal(disabled.hasDscpRules, false);
});

test('priorities use active inside zones, firewall switches and every mark on a shared bridge', () => {
  const fw = [
    section('zone', 'old', { name: 'stale', network: 'lan', enabled: 'off' }),
    section('zone', 'home', { name: 'home', network: 'lan', enabled: 'yes' }),
    section('zone', 'alias', { name: 'devices', network: 'alias' }),
    section('zone', 'iot', { name: 'iot', network: 'iot', masq6: 'true' }),
    section('zone', 'down', { name: 'down', network: 'other' }),
    section('rule', 'old_mark', { target: 'MARK', src: 'home', dest: '*', enabled: 'no' }),
    section('rule', 'bad', { target: 'DSCP', enabled: ['1'] }),
  ];
  const interfaces = [
    ...(sources.network?.interfaces ?? []).map((i) => ({ ...i, l3_device: 'br-' + i.interface })),
    { interface: 'alias', proto: 'static', l3_device: 'br-lan', 'ipv4-address': [{ address: '192.168.3.1', mask: 24 }] },
    {
      interface: 'other',
      up: false,
      proto: 'static',
      l3_device: 'br-down',
      'ipv4-address': [{ address: '192.168.4.1', mask: 24 }],
    },
  ];
  const read = () => priorityData({ ...sources, firewall: fw, network: { config: [], interfaces } }).context;
  const plain = read();
  assert.equal(sourceNetwork('192.168.2.3', plain), undefined);
  assert.equal(sourceNetwork('192.168.4.3', plain), undefined);
  assert.equal(plain.hasDscpRules, false);
  assert.equal(routeSkip('192.168.1.3', undefined, plain), undefined);
  fw.push(section('rule', 'vpn', { target: 'mAr', src: 'devices', dest: '*', src_mac: '02:00:00:00:00:01' }));
  fw.push(section('rule', 'qos', { target: 'dscp', enabled: 'on' }));
  const marked = read();
  assert.equal(marked.hasDscpRules, true);
  for (const ip of ['192.168.1.3', '192.168.3.3']) {
    assert.equal(routeSkip(ip, '02:00:00:00:00:01', marked), 'skipped');
    assert.equal(routeSkip(ip, '02:00:00:00:00:02', marked), undefined);
  }
});

test('covered networks and policy routes are read as the worker reads them', () => {
  const fw = [
    section('zone', 'home', { name: 'lan', network: ['lan', 'wg0', 'relay'] }),
    section('zone', 'visitors', { name: 'guest', network: 'guest' }),
    section('zone', 'internet', { name: 'wan', network: 'wan', masq: '1' }),
    section('rule', 'wg_out_mark_lan', {
      target: 'MARK',
      src: 'lan',
      dest: '*',
      src_mac: ['02:00:00:00:00:50', '02:00:00:00:00:51'],
    }),
    section('rule', 'wg_out2_mark_guest', { target: 'MARK', src: 'guest', dest: '*' }),
    section('rule', 'off', { target: 'MARK', src: 'lan', dest: '*', enabled: '0' }),
  ];
  const interfaces = [
    {
      interface: 'lan',
      proto: 'static',
      l3_device: 'br-lan',
      'ipv4-address': [{ address: '192.168.1.1', mask: 24 }],
      'ipv6-prefix-assignment': [{ address: '2001:db8:1::', mask: 64 }],
    },
    // shares the main LAN's bridge: the worker gives it the home chain
    { interface: 'lan2', proto: 'static', l3_device: 'br-lan', 'ipv4-address': [{ address: '192.168.5.1', mask: 24 }] },
    { interface: 'guest', proto: 'static', l3_device: 'br-guest', 'ipv4-address': [{ address: '192.168.2.1', mask: 24 }] },
    // a tunnel placed in the lan zone, and a network that isn't static: tracked as local, never hooked
    { interface: 'wg0', proto: 'wireguard', l3_device: 'wg0', 'ipv4-address': [{ address: '10.9.0.1', mask: 24 }] },
    { interface: 'relay', proto: 'dhcp', l3_device: 'eth3', 'ipv4-address': [{ address: '172.16.0.2', mask: 24 }] },
    { interface: 'wan', proto: 'dhcp', l3_device: 'eth1', 'ipv4-address': [{ address: '203.0.113.60', mask: 24 }] },
  ];
  const ctx = priorityData({
    ...sources,
    firewall: [...fw, section('zone', 'more', { name: 'lan', network: 'lan2' })],
    network: { config: [], interfaces },
  }).context;
  assert.deepEqual(
    ctx.sourceNetworks.map((n) => [n.prefix, n.main]),
    [
      ['192.168.1.1/24', true],
      ['2001:db8:1::/64', true],
      ['192.168.5.1/24', true],
      ['192.168.2.1/24', false],
    ],
  );
  assert.equal(sourceNetwork('192.168.2.9', ctx)?.network, 'guest');
  for (const covered of ['192.168.1.50', '2001:db8:1::50', '192.168.5.9', '192.168.2.9'])
    assert.ok(!outsideSources(covered, ctx));
  for (const not of ['10.9.0.2', '172.16.0.9', '203.0.113.1', '2001:db8:7::1']) assert.ok(outsideSources(not, ctx), not);
  // local all the same: a rule towards them would be a local transfer
  assert.ok(localEndpoint('10.9.0.2', ctx));

  // Named devices of the lan zone are skipped; its other devices aren't.
  assert.equal(routeSkip('192.168.1.50', '02:00:00:00:00:50', ctx), 'skipped');
  assert.equal(routeSkip('192.168.1.50', '02:00:00:00:00:50'.toUpperCase(), ctx), 'skipped');
  assert.equal(routeSkip('192.168.1.60', '02:00:00:00:00:60', ctx), undefined);
  assert.equal(routeSkip('192.168.1.70', undefined, ctx), 'unknown');
  // A rule without MACs takes its whole zone, whatever the device.
  assert.equal(routeSkip('192.168.2.9', '02:00:00:00:00:60', ctx), 'skipped');
  assert.equal(routeSkip('192.168.2.9', undefined, ctx), 'skipped');
  // The lan zone's rule doesn't reach the guest zone, and a disabled rule reaches nobody.
  const guestOnly = priorityData({
    ...sources,
    firewall: [...fw.slice(0, 4), ...fw.slice(5)],
    network: { config: [], interfaces },
  }).context;
  assert.equal(routeSkip('192.168.2.9', '02:00:00:00:00:50', guestOnly), undefined);
  // fw4's "all but": everyone in the zone except the named device.
  const allBut = priorityData({
    ...sources,
    firewall: [
      ...fw.slice(0, 1),
      section('rule', 'vpn', { target: 'MARK', src: 'lan', dest: '*', src_mac: ['!02:00:00:00:00:44'] }),
    ],
    network: { config: [], interfaces },
  }).context;
  assert.equal(routeSkip('192.168.1.50', '02:00:00:00:00:45', allBut), 'skipped');
  assert.equal(routeSkip('192.168.1.50', '02:00:00:00:00:44', allBut), undefined);
  assert.equal(routeSkip('192.168.1.50', undefined, allBut), 'unknown');
  assert.equal(routeSkip('192.168.1.50', '02:00:00:00:00:45', priorityData(sources).context), 'skipped');
});

test('only a mark rule from a zone to anywhere skips a device', () => {
  for (const [ends, skipped] of [
    [{ src: 'lan', dest: '*' }, true],
    [{ src: 'lan' }, false],
    [{ src: 'lan', dest: 'wan' }, false],
    [{ src: '*', dest: '*' }, false],
    // for what the router itself sends
    [{}, false],
    [{ dest: '*' }, false],
    [{ dest: 'wan' }, false],
  ] as const) {
    const rule = section('rule', 'mark', { target: 'MARK', ...ends });
    const { context } = priorityData({ ...sources, firewall: [...firewall.slice(0, 2), rule] });
    const skip = routeSkip('192.168.1.50', '02:00:00:00:00:45', context);
    assert.equal(skip, skipped ? 'skipped' : undefined, JSON.stringify(ends));
  }
});

test('the Tailscale page’s exit node skips only its bridge, in both families, while Smart Queue sorts', () => {
  const saved = presentOf(
    wanted(
      { ...DEFAULTS, enabled: true, useExit: true, exitNode: '100.64.0.2', exitNets: ['lan'], killSwitch: true },
      { networks: [{ id: 'lan', zone: 'lan', label: 'Home', range: '192.168.1.0/24' }], wanZone: 'wan' },
    ),
  );
  const config = saved['network'] ?? [];
  const interfaces = [
    ...(sources.network?.interfaces ?? []).map((i) => ({ ...i, l3_device: 'br-' + i.interface })),
    { interface: 'alias', l3_device: 'br-lan', proto: 'static', 'ipv4-address': [{ address: '192.168.9.1', mask: 24 }] },
  ];
  const context = (rules = config, sqm = sources.sqm) =>
    priorityData({
      ...sources,
      sqm,
      firewall: [section('zone', 'inside', { name: 'lan', network: ['lan', 'iot', 'alias'] })],
      network: { config: rules, interfaces },
    }).context;
  for (const family of ['rule', 'rule6']) {
    const ctx = context(config.filter((r) => r['.type'] === family));
    for (const owner of ['192.168.1.10', '2001:db8:1::2', '192.168.9.8'])
      assert.equal(routeSkip(owner, undefined, ctx), 'skipped');
    assert.equal(routeSkip('192.168.2.10', undefined, ctx), undefined);
  }
  const disabled = config.map((r) => Object.assign({}, r, { disabled: '1' }));
  assert.equal(routeSkip('192.168.1.10', undefined, context(disabled)), undefined);
  assert.equal(routeSkip('192.168.1.10', undefined, context(config, [])), undefined);
});

test('an imported all-but policy accepts whitespace before the exclusion and mixed case MACs', () => {
  const ctx = priorityData({
    ...sources,
    firewall: [
      section('zone', 'home', { network: 'lan', name: 'lan' }),
      section('rule', 'vpn', { target: 'MARK', src: 'lan', dest: '*', src_mac: [' ! 02:AB:cd:EF:00:50 '] }),
    ],
  }).context;
  assert.equal(routeSkip('192.168.1.50', '02:ab:cd:ef:00:50', ctx), undefined);
  assert.equal(routeSkip('192.168.1.51', '02:ab:cd:ef:00:51', ctx), 'skipped');
});

test('without a queue that sorts by mark, a device on a VPN isn’t skipped', () => {
  const vpn = {
    ...sources,
    firewall: [firewall[0] ?? {}, section('rule', 'vpn', { target: 'MARK', src: 'lan', dest: '*' })],
  } as SqmSources;
  const skip = (over: Partial<SqmSources>): unknown =>
    routeSkip('192.168.1.50', '02:00:00:00:00:45', priorityData({ ...vpn, ...over }).context);
  assert.equal(skip({}), 'skipped');
  assert.equal(skip({ sqm: [] }), undefined);
  assert.equal(skip({ sqm: [Object.assign({}, wan, { enabled: '0' })] }), undefined);
  // on, but without the settings that sort by mark: the worker restores marks itself then
  const unsorted = section('priorities', 'priorities', {
    enabled: '1',
    automatic: '1',
    queue: 'internet',
    interface: 'pppoe-wan',
  });
  assert.equal(skip({ milkflint: [unsorted] }), undefined);
});

test('queue binding prefers the named section on PPPoE moves, excludes other shapers and detects ambiguous or stale bindings', () => {
  const bound = (queue: string, device: string) =>
    sqmData({ ...sources, milkflint: [section('priorities', 'priorities', { enabled: '1', queue, interface: device })] })
      .priorities;
  assert.equal(internetQueue(sources.sqm), wan);
  assert.equal(internetQueue(other), undefined);
  assert.equal(bound('internet', 'eth1').issue, undefined);
  assert.equal(bound('renamed', 'pppoe-wan').issue, undefined);
  assert.match(bound('wg_out', 'pppoe-wan').issue ?? '', /different/);
  assert.match(bound('renamed', 'eth1').issue ?? '', /missing/);
  // A second queue that could be the internet's: Smart Queue still edits the
  // first, and only a draft with a priority switch on is held back.
  const two = sqmData({ ...sources, sqm: [wan, section('queue', 'wan2', { interface: 'eth3' })] });
  assert.equal(two.priorities.several, true);
  assert.equal(two.priorities.issue, undefined);
  assert.equal(two.queue, wan);
  assert.equal(severalIssue(two, { automatic: false, custom: false }), undefined);
  assert.match(severalIssue(two, { automatic: true, custom: false }) ?? '', /Several/);
  assert.match(severalIssue(two, { automatic: false, custom: true }) ?? '', /Several/);
  // With none of them on, there's no queue to be wrong about.
  const resting = Object.assign({}, wan, { enabled: '0' });
  const idle = sqmData({ ...sources, sqm: [resting, section('queue', 'wan2', { interface: 'eth3' })] });
  assert.equal(severalIssue(idle, { automatic: true, custom: true }), undefined);
  const second = sqmData({ ...sources, sqm: [resting, section('queue', 'wan2', { interface: 'eth3', enabled: '1' })] });
  assert.match(severalIssue(second, { automatic: true, custom: true }) ?? '', /Several/);
  // Neither page's save picks one of them for the priorities.
  const on = [section('priorities', 'priorities', { enabled: '1' })];
  for (const [sqm, binds] of [
    [[resting], true],
    [[resting, section('queue', 'wan2', { interface: 'eth3' })], false],
  ] as const) {
    const d = priorityData({ ...sources, sqm: [...sqm], milkflint: on });
    const saves = [
      smartQueueChanges({ ...d.sqm.form, uploadMbit: '25' }, d.sqm),
      toChanges({ ...d.form, watchPriority: !d.form.watchPriority }, d),
    ];
    for (const changes of saves) {
      assert.ok(changes.length > 0);
      assert.equal(
        changes.some((c) => c.op === 'set' && 'section' in c && c.section === 'priorities' && 'queue' in c.values),
        binds,
      );
    }
  }
  // The other shapers' queues never count.
  assert.equal(sqmData(sources).priorities.several, false);
  assert.equal(severalIssue(sqmData(sources), { automatic: true, custom: true }), undefined);
  assert.match(sqmData({ ...sources, milkflint: undefined }).loadIssue ?? '', /read/);
  assert.equal(sqmData(sources).loadIssue, undefined);
});

test('a discovered rule pair only changes the intended sections and preserves VPN, firewall, custom options and later rollback', () => {
  const data = priorityData(sources);
  const v4 = {
    ...newRule('02:00:00:00:00:50'),
    name: 'Console',
    protocol: 'udp' as const,
    priority: 'gaming' as const,
    ports: '19132',
    subnet: '203.0.113.8/32',
    matchDscp: 0,
  };
  const rules = [v4, { ...v4, ports: '19133', subnet: '2001:db8::8/128' }];
  const before = { sqm: [...other, wan], firewall, milkflint: [] };
  const form = priorityFormSchema(data).parse({ ...data.form, custom: true, rules });
  const changes = toChanges(form, data);
  assert.deepEqual(
    changes.map((c) => c.config),
    ['sqm', 'milkflint', 'milkflint'],
  );
  const on = applied(before, changes);
  assert.deepEqual(on['firewall'], firewall);
  assert.deepEqual(on['sqm']?.slice(0, other.length), other);
  const active = priorityData({ ...sources, sqm: on['sqm'], milkflint: on['milkflint'] });
  assert.deepEqual(active.form.rules, rules);
  assert.equal(active.form.automatic, false);
  assert.match(active.sqm.eqdiscOpts ?? '', /memlimit 6000000 fwmark 0xff/);
  assert.deepEqual(toChanges(active.form, active), []);
  const off = applied(on, toChanges({ ...active.form, custom: false }, active));
  assert.deepEqual(off['sqm'], before.sqm);
  assert.deepEqual(priorityData({ ...sources, sqm: off['sqm'], milkflint: off['milkflint'] }).form.rules, rules);
});

test('the pause guard flags only unsaved fields the current writer would omit', () => {
  const saved = priorityData(sources).form;
  const draft = {
    ...saved,
    rules: [newRule('192.168.1.30')],
    trustDevices: false,
    p2p: 'observe' as const,
    p2pPeers: '9',
    lineMbit: '300',
  };
  assert.deepEqual([...omittedFields(draft, saved)].sort(), ['lineMbit', 'p2p', 'p2pPeers', 'rules', 'trustDevices']);
  assert.deepEqual([...omittedFields({ ...draft, custom: true }, saved)].sort(), ['p2p', 'p2pPeers']);
  assert.deepEqual(omittedFields({ ...draft, automatic: true }, saved), []);
  assert.deepEqual(omittedFields({ ...structuredClone(draft), repair: true }, draft), []);
});
