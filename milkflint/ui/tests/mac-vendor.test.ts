import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { gunzipSync } from 'node:zlib';
import { macVendor, parseVendors } from '../src/lib/mac-vendor.ts';

test('the most specific public MAC block wins, including 28-bit and 36-bit registrations', () => {
  const data = parseVendors('001122\tLarge\n001122A\tMedium\n001122ABB\tSmall\n');
  assert.equal(macVendor('00:11:22:ab:b0:01', data), 'Small');
  assert.equal(macVendor('00:11:22:AB:C0:01', data), 'Medium');
  assert.equal(macVendor('00:11:22:BC:00:01', data), 'Large');
  assert.equal(macVendor('00:11:22:BC:00:01', undefined), undefined);
});

test('no vendor guesses for private, multicast, missing or invalid addresses', () => {
  const data = parseVendors('000000\tZero\n001122\tLarge\n021122\tPrivate\n011122\tGroup\nFFFFFF\tBroadcast\n');
  for (const mac of [
    undefined,
    '00:11:22',
    '00:11:22:ab:cd:ef:00',
    '00:11:22:00:xx:11',
    '00:00:00:00:00:00',
    'ff:ff:ff:ff:ff:ff',
    '01:11:22:00:00:01',
    '02:11:22:00:00:01',
    '00:11:44:11:22:33',
  ]) {
    assert.equal(macVendor(mac, data), undefined, mac);
  }
});

test('the bundled IEEE data contains only unique public prefixes and names', () => {
  const text = gunzipSync(readFileSync(new URL('../src/lib/mac-vendors.gz', import.meta.url))).toString();
  const data = parseVendors(text);
  assert.equal(data.size, text.trim().split('\n').length);
  assert.equal(macVendor('b8:27:eb:23:45:67', data), 'Raspberry Pi Foundation');
  for (const [prefix, name] of data) {
    assert.match(prefix, /^[0-9A-F]{6}(?:[0-9A-F](?:[0-9A-F]{2})?)?$/);
    assert.equal(parseInt(prefix.slice(0, 2), 16) & 3, 0);
    assert.ok(name.trim() !== '' && !name.includes('\t'));
  }
});
