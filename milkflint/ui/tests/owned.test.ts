// The shared section helper pages save through: options set back, unset,
// added, as uci keeps them.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { reconcile, sectionChanges } from '../src/lib/api/owned.ts';
import { section } from './uci-fixture.ts';

const want = (values: Record<string, string | string[] | undefined>) => ({
  config: 'network',
  type: 'interface',
  name: 'x',
  values,
});

test('an empty value is no value: uci deletes an option set to an empty string', () => {
  // nothing to do when the option isn't there
  assert.deepEqual(sectionChanges(want({ private_key: '' }), section('interface', 'x')), []);
  // unset when it is
  assert.deepEqual(sectionChanges(want({ private_key: '' }), section('interface', 'x', { private_key: 'k' })), [
    { op: 'unset', config: 'network', section: 'x', options: ['private_key'] },
  ]);
  // a new section leaves it out
  assert.deepEqual(sectionChanges(want({ proto: 'wireguard', private_key: '' }), undefined), [
    { op: 'add', config: 'network', type: 'interface', name: 'x', values: { proto: 'wireguard' } },
  ]);
});

test('a firewall section’s enabled 1 is what unset means; elsewhere, and 0, it isn’t', () => {
  const rule = { config: 'firewall', type: 'rule', name: 'r', values: { target: 'DROP', enabled: undefined } };
  assert.deepEqual(sectionChanges(rule, section('rule', 'r', { target: 'DROP', enabled: '1' })), []);
  assert.deepEqual(sectionChanges(rule, section('rule', 'r', { target: 'DROP', enabled: '0' })), [
    { op: 'unset', config: 'firewall', section: 'r', options: ['enabled'] },
  ]);
  // another config's enabled can default to off (sqm's queues do)
  const queue = { config: 'sqm', type: 'queue', name: 'q', values: { enabled: undefined } };
  assert.deepEqual(sectionChanges(queue, section('queue', 'q', { enabled: '1' })), [
    { op: 'unset', config: 'sqm', section: 'q', options: ['enabled'] },
  ]);
});

test('a section owned twice is deleted once: uci refuses the second delete', () => {
  const present = { wireless: [section('wifi-iface', 'net1_radio0'), section('wifi-iface', 'net1_radio1')] };
  const owned = [
    { config: 'wireless', name: 'net1_radio0' },
    { config: 'wireless', name: 'net1_radio1' },
    { config: 'wireless', name: 'net1_radio0' },
    { config: 'wireless', name: 'net1_radio2' },
  ];
  assert.deepEqual(reconcile([], owned, present), [
    { op: 'delete', config: 'wireless', section: 'net1_radio0' },
    { op: 'delete', config: 'wireless', section: 'net1_radio1' },
  ]);
});
