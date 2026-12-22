import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { priorityMapsOf } from '../src/features/priorities/api.ts';
import { diffserv4, parseMark, priorityMap, userPriority, wifiQueues } from '../src/features/priorities/priority-match.ts';
import { OPENWRT_QOS_MAP } from '../src/features/wifi/qos-map.ts';
import { section } from './uci-fixture.ts';

const file = (path: string) => readFileSync(new URL('./fixtures/' + path, import.meta.url), 'utf8');

test('the DSCP lookup follows all 64 CAKE values in exported order and the image’s hostapd map', () => {
  // The kernel indexes best effort before bulk internally. tc exports
  // them in the other order. Use the tracked source, not a local kernel tree.
  const cake = file('cake-tins.txt');
  const table = (name: string) => {
    const declaration = cake.split('static const u8 ' + name + '[] = {')[1]?.split('}')[0];
    assert.ok(declaration !== undefined, name);
    return (declaration.match(/\d+/g) ?? []).map(Number);
  };
  const tins = table('diffserv4');
  const order = table('bulk_order');
  assert.equal(tins.length, 64);
  assert.equal(order.length, 4);
  const patch = file('wifi-map.txt');
  const home = /^\+\s*set_default iw_qos_map_set ([0-9,]+)$/m.exec(patch)?.[1];
  assert.ok(home !== undefined);
  for (const [mark, tin] of tins.entries()) {
    assert.equal(diffserv4(mark), order.indexOf(tin), 'CAKE ' + String(mark));
    assert.equal(userPriority(mark, ''), userPriority(mark, home), 'Wi-Fi ' + String(mark));
    assert.equal(parseMark(String(mark)), mark);
  }
  for (const { code, dscp, up, tin } of Object.values(priorityMap)) {
    assert.equal(parseMark(' ' + code.toLowerCase() + ' '), dscp);
    assert.equal(diffserv4(dscp), tin);
    assert.equal(userPriority(dscp, home), up);
  }
  assert.equal(parseMark('NQB'), 45);
  for (const invalid of ['', '64', '1.2', '-1', 'AF43xx', '0x20']) assert.equal(parseMark(invalid), undefined);
});

test('an omitted mode is AP, duplicate names remain separate and the projection excludes wireless credentials', () => {
  const ap = { device: 'radio0', ssid: 'Home', key: 'private', network: 'lan' };
  const maps = priorityMapsOf([
    section('wifi-device', 'radio0', { band: '5g' }),
    section('wifi-device', 'radio1', { band: '2g', disabled: '1' }),
    section('wifi-iface', 'guest', { ...ap, network: ['guest'], qos_map_set: OPENWRT_QOS_MAP }),
    section('wifi-iface', 'main', ap),
    section('wifi-iface', 'other', ap),
    section('wifi-iface', 'station', { ...ap, mode: 'sta' }),
    section('wifi-iface', 'off', { ...ap, disabled: '1' }),
    section('wifi-iface', 'radio-off', { ...ap, device: 'radio1' }),
    section('wifi-iface', 'orphan', { ...ap, device: 'unknown' }),
  ]);
  assert.deepEqual(
    maps.map((m) => [m.iface, m.editable]),
    [
      ['guest', false],
      ['main', true],
      ['other', false],
      ['orphan', false],
    ],
  );
  assert.deepEqual(maps[1], {
    iface: 'main',
    radio: 'radio0',
    band: '5g',
    networks: ['lan'],
    ssid: 'Home',
    map: '',
    editable: true,
  });
  assert.equal(JSON.stringify(maps).includes('private'), false);
  assert.equal(userPriority(32, maps[3]?.map ?? ''), undefined);
  assert.equal(
    priorityMapsOf([
      section('wifi-device', 'radio0'),
      section('wifi-iface', 'first', { ...ap, disabled: '1' }),
      section('wifi-iface', 'next', ap),
    ])[0]?.editable,
    false,
  );
});

test('custom Wi-Fi maps prefer exceptions, reject overlaps and leave unspecified marks unknown', () => {
  const ranges = '0,7,8,15,16,23,24,31,32,39,40,47,48,55,56,63';
  assert.deepEqual(wifiQueues('gaming', ['', '32,6,' + ranges, ranges]), ['Video', 'Voice']);
  assert.equal(userPriority(32, ranges.replace('32,39', '255,255')), undefined);
  for (const bad of [
    '32,8,' + ranges,
    '32,6,32,7,' + ranges,
    '64,1,' + ranges,
    'xx,' + ranges,
    ranges.replace('0,7', '0,9'),
    ranges.replace('56,63', '56,64'),
  ])
    assert.equal(userPriority(32, bad), undefined, bad);
  for (const invalid of [-1, 64, 1.5, Number.NaN]) {
    assert.equal(userPriority(invalid, ''), undefined, String(invalid));
    assert.equal(userPriority(invalid, ranges), undefined, String(invalid));
  }
});
