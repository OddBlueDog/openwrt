// A device's speed limit (All devices): read as the router reads it, saved
// as a section of its own that goes once neither way is limited, shown in a
// few words, and the limit of the subnet the device is on.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  type DeviceLimit,
  hwOffloadOffChanges,
  hwOffloadOn,
  kbitOf,
  limitChanges,
  limitSection,
  limitText,
  mbitText,
  readLimits,
  subnetLimitOf,
} from '../src/features/clients/limits.ts';
import { deviceFormSchema, speedError } from '../src/features/clients/model.ts';
import { formErrors } from '../src/lib/form/errors.ts';
import { applied, section } from './uci-fixture.ts';

const MAC = 'aa:bb:cc:dd:ee:ff';

test('the section is named after the MAC', () => {
  assert.equal(limitSection('AA:BB:CC:DD:EE:FF'), 'sl_aabbccddeeff');
  assert.equal(limitSection('aa-bb-cc-dd-ee-ff'), 'sl_aabbccddeeff');
});

test('limits read as the router reads them: first per device, whole kbit/s in range, neither way is none', () => {
  const limits = readLimits([
    section('speed_limit', 'a', { mac: 'AA-BB-CC-DD-EE-FF', download: '20000' }),
    section('speed_limit', 'a2', { mac: MAC, download: '1000' }),
    section('speed_limit', 'b', { mac: '11:22:33:44:55:66', download: '2.5', upload: '99' }),
    section('speed_limit', 'c', { mac: '11:22:33:44:55:77', download: '10000001', upload: '5000' }),
    section('speed_limit', 'd', { mac: 'not a mac', download: '1000' }),
    section('wifi', 'wifi', { mac: '11:22:33:44:55:88', download: '1000' }),
  ]);
  assert.deepEqual(
    [...limits],
    [
      [MAC, { section: 'a', down: 20000, up: 0 }],
      ['11:22:33:44:55:77', { section: 'c', down: 0, up: 5000 }],
    ],
  );
});

test('kbit/s and the boxes’ Mbit/s', () => {
  assert.equal(mbitText(0), '');
  assert.equal(mbitText(20000), '20');
  assert.equal(mbitText(5500), '5.5');
  assert.equal(mbitText(12345), '12.3');
  assert.equal(kbitOf(''), 0);
  assert.equal(kbitOf('5.5'), 5500);
  assert.equal(kbitOf('0.5'), 500);
  assert.equal(limitText({ down: 20000, up: 5000 }), '↓ 20 · ↑ 5 Mbit/s');
  assert.equal(limitText({ down: 20000, up: 0 }), '↓ 20 Mbit/s');
  assert.equal(limitText({ down: 0, up: 500 }), '↑ 0.5 Mbit/s');
  assert.equal(limitText({ down: 0, up: 0 }), '');
});

test('saving: added, changed one way, the other way taken off, then gone', () => {
  let cfg = applied({ milkflint: [] }, limitChanges(MAC, undefined, '20', ''));
  assert.deepEqual(cfg['milkflint'], [section('speed_limit', 'sl_aabbccddeeff', { mac: MAC, download: '20000' })]);
  const read = (): DeviceLimit | undefined => readLimits(cfg['milkflint'] ?? []).get(MAC);

  cfg = applied(cfg, limitChanges(MAC, read(), '20', '5'));
  assert.deepEqual(read(), { section: 'sl_aabbccddeeff', down: 20000, up: 5000 });
  // the same again changes nothing
  assert.deepEqual(limitChanges(MAC, read(), '20', '5'), []);

  const off = limitChanges(MAC, read(), '', '5');
  assert.deepEqual(off, [{ op: 'unset', config: 'milkflint', section: 'sl_aabbccddeeff', options: ['download'] }]);
  cfg = applied(cfg, off);
  assert.deepEqual(read(), { section: 'sl_aabbccddeeff', down: 0, up: 5000 });

  cfg = applied(cfg, limitChanges(MAC, read(), '', ''));
  assert.deepEqual(cfg['milkflint'], []);
  // none before, none now: nothing
  assert.deepEqual(limitChanges(MAC, undefined, '', ''), []);
});

test('a section LuCI or a hand edit named otherwise is kept and edited in place', () => {
  const was = { section: 'cfg0a1b2c', down: 1000, up: 0 };
  assert.deepEqual(limitChanges(MAC, was, '2', ''), [
    { op: 'set', config: 'milkflint', section: 'cfg0a1b2c', values: { download: '2000' } },
  ]);
});

test('a way set by hand between the boxes’ tenths is kept when only the other is changed', () => {
  const was = { section: 'sl_aabbccddeeff', down: 1234, up: 0 };
  assert.deepEqual(limitChanges(MAC, was, '1.2', '5'), [
    { op: 'set', config: 'milkflint', section: 'sl_aabbccddeeff', values: { upload: '5000' } },
  ]);
  // changed, it's the box's
  assert.deepEqual(limitChanges(MAC, was, '1.5', ''), [
    { op: 'set', config: 'milkflint', section: 'sl_aabbccddeeff', values: { download: '1500' } },
  ]);
});

test('the subnet a device is on, with its limit (the queue’s upload is what its devices download)', () => {
  const cfg = {
    network: [
      section('interface', 'lan', { ipaddr: '192.168.1.1/24' }),
      section('interface', 'guest', { ipaddr: '192.168.2.1', netmask: '255.255.255.0' }),
      section('interface', 'net1', { ipaddr: '192.168.20.1/24' }),
      section('interface', 'net2', { ipaddr: '192.168.30.1/24' }),
    ],
    sqm: [
      section('queue', 'guest', { interface: 'br-guest', enabled: '1', upload: '50000', download: '10000' }),
      section('queue', 'net1', { interface: 'br-net1', enabled: '0', upload: '1000', download: '1000' }),
    ],
    milkflint: [section('vlan_network', 'net1', { label: 'Cameras' })],
  };
  assert.deepEqual(subnetLimitOf('192.168.2.40', cfg), { id: 'guest', label: 'Guests', down: 50000, up: 10000 });
  // a queue that's off, no queue, the main network, no address
  assert.equal(subnetLimitOf('192.168.20.5', cfg), undefined);
  assert.equal(subnetLimitOf('192.168.30.5', cfg), undefined);
  assert.equal(subnetLimitOf('192.168.1.5', cfg), undefined);
  assert.equal(subnetLimitOf(undefined, cfg), undefined);
});

test('hardware flow offloading: read, and turned off with software offloading left', () => {
  const fw = [section('defaults', 'cfg01', { flow_offloading: '1', flow_offloading_hw: '1' })];
  assert.equal(hwOffloadOn(fw), true);
  assert.equal(hwOffloadOn([section('defaults', 'cfg01', { flow_offloading: '1' })]), false);
  assert.deepEqual(hwOffloadOffChanges(fw), [
    { op: 'set', config: 'firewall', section: 'cfg01', values: { flow_offloading_hw: '0' } },
  ]);
  assert.deepEqual(hwOffloadOffChanges([]), []);
});

test('the sheet checks a limit once it differs from the router’s', () => {
  const data = {
    devices: [],
    networks: [{ name: 'lan', ip: '192.168.1.1', prefix: 24, label: 'Main network' }],
    unserved: [],
    hosts: [],
  };
  const device = { mac: MAC, now: undefined, online: false };
  const form = { name: '', reserve: false, lines: [], downMbit: '12.34', upMbit: '' };
  // as the router has it (set by hand): left alone
  assert.deepEqual(formErrors(deviceFormSchema(device, data, { downMbit: '12.34', upMbit: '' }), form), {});
  // typed: checked
  assert.deepEqual(formErrors(deviceFormSchema(device, data, { downMbit: '', upMbit: '' }), form), {
    downMbit: speedError('12.34'),
  });
  for (const ok of ['', '0.5', '25', '10000', '5.5']) assert.equal(speedError(ok), undefined, ok);
  for (const bad of ['0.4', '10001', '1.25', 'x', '-1', ' 5']) assert.notEqual(speedError(bad), undefined, bad);
});
