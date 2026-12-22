import assert from 'node:assert/strict';
import { test } from 'node:test';
import { OPENWRT_QOS_MAP } from '../src/features/wifi/qos-map.ts';
import { priorityMapsOf } from '../src/features/priorities/api.ts';
import { section } from './uci-fixture.ts';
import { newRule } from '../src/features/priorities/priority-presets.ts';
import {
  markingLabel,
  matchesRule,
  priorityMap,
  shadowedRules,
  wifiPriority,
} from '../src/features/priorities/priority-match.ts';

test('wireless preview retains separate identities for each enabled access point', () => {
  const ap = { mode: 'ap', device: 'radio0' };
  assert.deepEqual(
    priorityMapsOf([
      section('wifi-device', 'radio0'),
      section('wifi-device', 'radio1', { disabled: '1' }),
      section('wifi-iface', 'off', { ...ap, disabled: '1', qos_map_set: 'inactive' }),
      section('wifi-iface', 'no-radio', { ...ap, device: 'radio1', qos_map_set: 'inactive' }),
      section('wifi-iface', 'station', { ...ap, mode: 'sta', qos_map_set: 'inactive' }),
      section('wifi-iface', 'main', ap),
      section('wifi-iface', 'guest', { ...ap, qos_map_set: OPENWRT_QOS_MAP }),
      section('wifi-iface', 'iot', { ...ap, qos_map_set: OPENWRT_QOS_MAP }),
    ]).map((ap) => [ap.iface, ap.map, ap.editable]),
    [
      ['main', '', false],
      ['guest', OPENWRT_QOS_MAP, false],
      ['iot', OPENWRT_QOS_MAP, false],
    ],
  );
});

test('preview follows Diffserv4 and per-AP user priorities, including exceptions and unknown maps', () => {
  for (const [key, code, tin, wifi] of [
    ['normal', 0, 'Best effort', 'Best effort'],
    ['background', 1, 'Bulk', 'Background'],
    ['gaming', 32, 'Voice', 'Video'],
    ['video', 34, 'Video', 'Video'],
    ['voice', 46, 'Voice', 'Voice'],
  ] as const) {
    assert.equal(priorityMap[key].dscp, code);
    assert.equal(priorityMap[key].cake, tin);
    assert.equal(wifiPriority(key, undefined), wifi);
    assert.equal(wifiPriority(key, ['']), wifi);
    assert.equal(wifiPriority(key, [OPENWRT_QOS_MAP]), wifi);
  }
  const ranges = '0,7,8,15,16,23,24,31,32,39,40,47,48,55,56,63';
  assert.equal(wifiPriority('voice', [ranges]), 'Video');
  assert.equal(wifiPriority('voice', ['46,1,' + ranges]), 'Background');
  assert.equal(wifiPriority('voice', ['', ranges, ranges]), 'Voice / Video');
  assert.equal(wifiPriority('gaming', ['invalid']), 'Custom map');
  assert.equal(markingLabel(0), 'Unmarked (0)');
  assert.equal(markingLabel(46), 'EF (46)');
  assert.equal(markingLabel(63), 'DSCP 63');
});

test('a conflict must cover source, destination, ports, protocol, family and incoming marking', () => {
  const broad = {
    ...newRule('192.168.1.0/24'),
    subnet: '203.0.113.0/24',
    sourcePorts: '1000-2000',
    ports: '3000-4000',
    matchDscp: 46,
  };
  const specific = {
    ...broad,
    device: '192.168.1.100',
    subnet: '203.0.113.128/25',
    sourcePorts: '1500',
    ports: '3500',
    protocol: 'udp' as const,
  };
  assert.deepEqual(shadowedRules([broad, specific]).get(1), [0]);
  assert.equal(shadowedRules([specific, broad]).size, 0);
  for (const patch of [
    { device: '192.168.2.1' },
    { device: '02:00:00:00:00:50' },
    { subnet: '' },
    { subnet: '203.0.112.0/23' },
    { ports: '3500-4100' },
    { sourcePorts: '999' },
    { matchDscp: 0 },
    { matchDscp: undefined },
    { enabled: false },
  ]) {
    assert.equal(shadowedRules([broad, { ...specific, ...patch }]).size, 0);
  }
  const v6 = { ...newRule('2001:db8:1::/48') };
  assert.deepEqual(shadowedRules([v6, newRule('2001:db8:1:2::1')]).get(1), [0]);
  assert.equal(shadowedRules([v6, newRule('any')]).size, 0);
  assert.equal(shadowedRules([{ ...broad, enabled: false }, specific]).size, 0);
  assert.equal(shadowedRules([newRule(), specific]).size, 0);
});

test('a rule on a device’s MAC and a rule on its address are the same device once its addresses are known', () => {
  const mac = '02:00:00:00:00:50';
  const owners = (m: string) => (m === mac ? ['192.168.1.50', 'fd00::50'] : []);
  const byAddress = { ...newRule('192.168.1.50'), protocol: 'udp' as const, ports: '3074', priority: 'normal' as const };
  const finder = { ...byAddress, device: mac, subnet: '203.0.113.9/32', priority: 'video' as const };
  // An earlier rule on the address takes the packets the MAC rule would: nft's first match returns.
  assert.equal(shadowedRules([byAddress, finder]).size, 0, 'unknown without the addresses');
  assert.deepEqual(shadowedRules([byAddress, finder], false, owners).get(1), [0]);
  assert.deepEqual(shadowedRules([{ ...byAddress, device: '192.168.1.0/24' }, finder], false, owners).get(1), [0]);
  // The other way round: the MAC first, then one of its addresses.
  assert.deepEqual(shadowedRules([{ ...finder, subnet: '' }, byAddress], false, owners).get(1), [0]);
  // Not covered: another device’s address, a subnet without it, or only one of two families.
  assert.equal(shadowedRules([{ ...byAddress, device: '192.168.1.51' }, finder], false, owners).size, 0);
  assert.equal(shadowedRules([{ ...byAddress, device: '192.168.2.0/24' }, finder], false, owners).size, 0);
  assert.equal(shadowedRules([byAddress, { ...finder, subnet: '' }], false, owners).size, 0, 'IPv6 from the MAC still matches');
  assert.deepEqual(
    shadowedRules([byAddress, { ...byAddress, device: 'fd00::/64' }, { ...finder, subnet: '' }], false, owners).get(2),
    [0, 1],
  );
  // A MAC with no known address in the family is not assumed covered.
  assert.equal(shadowedRules([byAddress, { ...finder, device: '02:00:00:00:00:99' }], false, owners).size, 0);
  // An address rule after the MAC rule is only covered for a single host.
  assert.equal(
    shadowedRules(
      [
        { ...finder, subnet: '' },
        { ...byAddress, device: '192.168.1.0/24' },
      ],
      false,
      owners,
    ).size,
    0,
  );
});

test('overrides precede main LAN presets, preserving IPv6 ports, trust resets and both transports', () => {
  const preset = newRule('02:00:00:00:00:50', true);
  const both = { ...newRule('any'), ports: '19132', ports6: '19133' };
  assert.deepEqual(shadowedRules([preset, both]).get(0), [1]);
  assert.equal(shadowedRules([preset, { ...both, ports6: '' }]).size, 0);
  assert.equal(shadowedRules([preset, { ...both, matchDscp: 46 }]).size, 0);
  assert.equal(shadowedRules([preset, { ...both, matchDscp: 0 }], true).size, 0);
  assert.deepEqual(shadowedRules([preset, { ...both, matchDscp: 0 }]).get(0), [1]);
  assert.deepEqual(shadowedRules([{ ...both, protocol: 'tcp' }, { ...both, protocol: 'udp' }, both]).get(2), [0, 1]);
  assert.equal(shadowedRules([{ ...both, protocol: 'tcp' }, both]).size, 0);
});

test('rule search combines words, known device aliases, DSCP and explicit port ranges', () => {
  const pc = { name: 'Studio PC', mac: '02:00:00:00:aa:50', ips: ['192.168.1.50', 'fd00::50'] };
  const game = { ...newRule(pc.mac, true), name: 'League of Legends', ports: '5000-5500', ports6: '7000-8000' };
  for (const query of ['  LEAGUE  pc ', '192.168.1.50 UDP', 'fd00::50', 'cs4 #3', '5000', '5201', '5500', '7001', 'main lan']) {
    assert.equal(matchesRule(game, 2, pc, query), true, query);
  }
  for (const query of ['League #2', 'league tcp', '5501', '8001', 'disabled']) {
    assert.equal(matchesRule(game, 2, pc, query), false, query);
  }
  assert.equal(matchesRule(game, 2, undefined, '00-AA-50'), true);
  assert.equal(matchesRule(game, 2, undefined, '02000000aa50'), true);
  const rule = { ...newRule('any'), sourcePorts: '30000-31000', matchDscp: 46, subnet: '10.0.0.0/8', enabled: false };
  assert.equal(matchesRule(rule, 0, undefined, '30532 ef disabled 10.0.'), true);
  assert.equal(matchesRule(rule, 0, undefined, '443'), false);
});
