import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  localEndpoint,
  omittedFields,
  outsideSources,
  routeSkip,
  severalIssue,
  sourceNetwork,
  unsupportedOwner,
} from '../src/features/sqm/priority-context.ts';
import { internetQueue, sqmData, sqmFormSchema, toChanges, type SqmSources } from '../src/features/sqm/model.ts';
import { newRule } from '../src/features/sqm/priority-presets.ts';
import { applied, section } from './uci-fixture.ts';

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
  section('zone', 'home', { network: ['lan', 'iot'] }),
  section('zone', 'internet', { network: 'wan', masq: '1' }),
  section('rule', 'wg_out_mark_lan', { target: 'MARK', src_mac: ['!02:00:00:00:00:50'], set_xmark: '0x10000000/0xf0000000' }),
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
  const ctx = sqmData(sources).priorityContext;
  assert.equal(ctx.hasMarkRules, true);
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
  const disabled = sqmData({
    ...sources,
    firewall: [
      section('rule', 'vpn', { target: 'MARK', enabled: '0' }),
      section('rule', 'other', { target: 'DSCP', enabled: '0' }),
    ],
  }).priorityContext;
  assert.equal(disabled.hasMarkRules, false);
  assert.equal(disabled.hasDscpRules, false);
});

test('covered networks and policy routes are read as the worker reads them', () => {
  const fw = [
    section('zone', 'home', { name: 'lan', network: ['lan', 'wg0', 'relay'] }),
    section('zone', 'visitors', { name: 'guest', network: 'guest' }),
    section('zone', 'internet', { name: 'wan', network: 'wan', masq: '1' }),
    section('rule', 'wg_out_mark_lan', { target: 'MARK', src: 'lan', src_mac: ['02:00:00:00:00:50', '02:00:00:00:00:51'] }),
    section('rule', 'wg_out2_mark_guest', { target: 'MARK', src: 'guest' }),
    section('rule', 'off', { target: 'MARK', src: 'lan', enabled: '0' }),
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
  const ctx = sqmData({
    ...sources,
    firewall: [...fw, section('zone', 'more', { name: 'lan', network: 'lan2' })],
    network: { config: [], interfaces },
  }).priorityContext;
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
  const guestOnly = sqmData({
    ...sources,
    firewall: [...fw.slice(0, 4), ...fw.slice(5)],
    network: { config: [], interfaces },
  }).priorityContext;
  assert.equal(routeSkip('192.168.2.9', '02:00:00:00:00:50', guestOnly), undefined);
  // fw4's "all but": everyone in the zone except the named device.
  const allBut = sqmData({
    ...sources,
    firewall: [...fw.slice(0, 1), section('rule', 'vpn', { target: 'MARK', src: '*', src_mac: ['!02:00:00:00:00:44'] })],
    network: { config: [], interfaces },
  }).priorityContext;
  assert.equal(routeSkip('192.168.1.50', '02:00:00:00:00:45', allBut), 'skipped');
  assert.equal(routeSkip('192.168.1.50', '02:00:00:00:00:44', allBut), undefined);
  assert.equal(routeSkip('192.168.1.50', undefined, allBut), 'unknown');
  assert.equal(routeSkip('192.168.1.50', '02:00:00:00:00:45', sqmData(sources).priorityContext), 'skipped');
});

test('queue binding prefers the named section on PPPoE moves, excludes other shapers and detects ambiguous or stale bindings', () => {
  const bound = (queue: string, device: string) =>
    sqmData({ ...sources, milkflint: [section('priorities', 'priorities', { enabled: '1', queue, interface: device })] })
      .priorityContext;
  assert.equal(internetQueue(sources.sqm), wan);
  assert.equal(internetQueue(other), undefined);
  assert.equal(bound('internet', 'eth1').queueIssue, undefined);
  assert.equal(bound('renamed', 'pppoe-wan').queueIssue, undefined);
  assert.match(bound('wg_out', 'pppoe-wan').queueIssue ?? '', /different/);
  assert.match(bound('renamed', 'eth1').queueIssue ?? '', /missing/);
  // A second queue that could be the internet's: Your line still edits the
  // first, and only a draft with a priority switch on is held back.
  const two = sqmData({ ...sources, sqm: [wan, section('queue', 'wan2', { interface: 'eth3' })] });
  assert.equal(two.priorityContext.severalQueues, true);
  assert.equal(two.priorityContext.queueIssue, undefined);
  assert.equal(two.queue, wan);
  assert.equal(severalIssue(two.priorityContext, { automatic: false, custom: false }), undefined);
  assert.match(severalIssue(two.priorityContext, { automatic: true, custom: false }) ?? '', /Several/);
  assert.match(severalIssue(two.priorityContext, { automatic: false, custom: true }) ?? '', /Several/);
  // The other shapers' queues never count.
  assert.equal(sqmData(sources).priorityContext.severalQueues, false);
  assert.equal(severalIssue(sqmData(sources).priorityContext, { automatic: true, custom: true }), undefined);
  assert.match(sqmData({ ...sources, milkflint: undefined }).priorityContext.loadIssue ?? '', /read/);
  assert.equal(sqmData(sources).priorityContext.loadIssue, undefined);
});

test('a discovered rule pair only changes the intended sections and preserves VPN, firewall, custom options and later rollback', () => {
  const data = sqmData(sources);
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
  const form = sqmFormSchema(data).parse({ ...data.form, custom: true, rules });
  const changes = toChanges(form, data);
  assert.deepEqual(
    changes.map((c) => c.config),
    ['sqm', 'milkflint', 'milkflint'],
  );
  const on = applied(before, changes);
  assert.deepEqual(on['firewall'], firewall);
  assert.deepEqual(on['sqm']?.slice(0, other.length), other);
  const active = sqmData({ ...sources, sqm: on['sqm'], milkflint: on['milkflint'] });
  assert.deepEqual(active.form.rules, rules);
  assert.equal(active.form.automatic, false);
  assert.match(active.eqdiscOpts ?? '', /memlimit 6000000 fwmark 0xff/);
  assert.deepEqual(toChanges(active.form, active), []);
  const off = applied(on, toChanges({ ...active.form, custom: false }, active));
  assert.deepEqual(off['sqm'], before.sqm);
  assert.deepEqual(sqmData({ ...sources, sqm: off['sqm'], milkflint: off['milkflint'] }).form.rules, rules);
});

test('the pause guard flags only unsaved fields the current writer would omit', () => {
  const saved = sqmData(sources).form;
  const draft = { ...saved, rules: [newRule('192.168.1.30')], trustDevices: false, p2p: 'observe' as const, p2pPeers: '9' };
  assert.deepEqual(omittedFields(draft, saved), ['p2p', 'p2pPeers', 'rules', 'trustDevices']);
  assert.deepEqual(omittedFields({ ...draft, custom: true }, saved), ['p2p', 'p2pPeers']);
  assert.deepEqual(omittedFields({ ...draft, automatic: true }, saved), []);
  assert.deepEqual(omittedFields({ ...structuredClone(draft), uploadMbit: '20' }, draft), []);
});
