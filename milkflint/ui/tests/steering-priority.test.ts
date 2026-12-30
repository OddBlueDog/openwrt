// Performance Tuning's Priority (milkflint.steering.priority): what the
// router's scripts and the interface both take for Wi-Fi, and what unset is.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { priorities, priorityOf, priorityValue, savedPriority } from '../src/lib/steering-priority.ts';
import { section } from './uci-fixture.ts';

test('unset is Ethernet, and only "wifi" is Wi-Fi, as packet-steering.sh reads it', () => {
  assert.equal(priorityOf(undefined), 'wifi');
  assert.equal(priorityOf('ethernet'), 'ethernet');
  for (const v of ['', 'wifi', 'ETHERNET', 'Ethernet', 'ethernet ', '1', 'lan']) assert.equal(priorityOf(v), 'wifi', v);
});

test('each choice reads back from what it writes, the default as unset', () => {
  assert.deepEqual(priorities, ['wifi', 'ethernet']);
  assert.equal(priorityValue('wifi'), undefined);
  assert.equal(priorityValue('ethernet'), 'ethernet');
  for (const p of priorities) assert.equal(priorityOf(priorityValue(p)), p);
});

test('the saved priority: from milkflint’s steering section, Ethernet without one', () => {
  assert.equal(savedPriority(undefined), 'wifi');
  assert.equal(savedPriority([]), 'wifi');
  assert.equal(savedPriority([section('steering', 'steering', { rss: '1' })]), 'wifi');
  assert.equal(savedPriority([section('steering', 'steering', { priority: 'ethernet' })]), 'ethernet');
  // another section's option of that name isn't it
  assert.equal(savedPriority([section('wifi', 'wifi', { priority: 'ethernet' })]), 'wifi');
});
