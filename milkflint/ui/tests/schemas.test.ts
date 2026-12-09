// The shared field schemas: one valid value and each kind of invalid one,
// with the caller's message.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { formErrors } from '../src/lib/form/errors.ts';
import { ipToInt, isIpv6 } from '../src/lib/api/network.ts';
import {
  addressListError,
  ipv4,
  ipv4Error,
  isIpv4,
  isPrivateIpv4,
  leadingZerosError,
  looksLikeIpv4,
  mac,
  portOrRange,
  withoutLeadingZeros,
} from '../src/lib/schemas.ts';

const one = (schema: Parameters<typeof formErrors>[0], value: unknown): string | undefined => formErrors(schema, value)[''];

test('ipv4: four numbers up to 255', () => {
  const s = ipv4('An IPv4 address.');
  assert.equal(one(s, '192.168.1.1'), undefined);
  for (const bad of ['', '192.168.1', '192.168.1.256', '1.2.3.4.5', 'a.b.c.d', '1.2.3.-1']) {
    assert.equal(one(s, bad), 'An IPv4 address.', bad);
  }
});

test('isPrivateIpv4: 10/8, 172.16/12, 192.168/16 and nothing else', () => {
  const ok = (ip: string): boolean => isPrivateIpv4(ipToInt(ip) ?? -1);
  for (const ip of ['10.0.0.1', '172.16.0.1', '172.31.255.254', '192.168.1.1']) assert.ok(ok(ip), ip);
  for (const ip of ['1.2.3.4', '172.15.0.1', '172.32.0.1', '192.169.0.1', '100.64.0.1']) assert.ok(!ok(ip), ip);
});

test('mac: six pairs with colons, either case', () => {
  const s = mac('A MAC address.');
  assert.equal(one(s, 'aa:BB:cc:00:11:22'), undefined);
  for (const bad of ['', 'aa-bb-cc-00-11-22', 'aa:bb:cc:00:11', 'aa:bb:cc:00:11:2g', 'aabbcc001122']) {
    assert.equal(one(s, bad), 'A MAC address.', bad);
  }
});

test('portOrRange: 1 to 65535, or a rising range with - or :', () => {
  const s = portOrRange('A port or a range.');
  for (const good of ['1', '443', '65535', '8000-8010', '8000:8010', '80-80']) assert.equal(one(s, good), undefined, good);
  for (const bad of ['', '0', '65536', '8010-8000', '80-', 'http', '1-70000']) {
    assert.equal(one(s, bad), 'A port or a range.', bad);
  }
});

// The router's software refuses a part with a leading zero (musl's inet_pton) or reads it as octal: every form
// takes plain dotted decimal, and says how to write an address whose only fault is its zeros.
test('isIpv4: four parts of 0 to 255, no leading zeros', () => {
  for (const good of ['0.0.0.0', '192.168.1.20', '255.255.255.255', '10.0.0.1']) assert.ok(isIpv4(good), good);
  for (const bad of ['192.168.1.020', '010.0.0.1', '192.168.1.00', '192.168.1.256', '192.168.1', '1.2.3.4.5', ' 1.2.3.4', ''])
    assert.ok(!isIpv4(bad), bad);
});

test('leading zeros: the address written without them, when they’re all that’s wrong', () => {
  assert.equal(withoutLeadingZeros('192.168.1.020'), '192.168.1.20');
  assert.equal(withoutLeadingZeros('010.000.0.01'), '10.0.0.1');
  assert.equal(withoutLeadingZeros('10.0.0.01/24'), '10.0.0.1/24');
  assert.equal(withoutLeadingZeros('10.0.0.1/024'), '10.0.0.1/24');
  for (const other of ['192.168.1.20', '10.0.0.1/24', '192.168.1.0256', '10.0.0.01/33', 'nas.lan', 'fd00::01', ''])
    assert.equal(withoutLeadingZeros(other), undefined, other);
  assert.equal(leadingZerosError('192.168.1.020'), 'Write it without leading zeros: 192.168.1.20.');
  assert.equal(leadingZerosError('192.168.1.20'), undefined);
  assert.ok(looksLikeIpv4('192.168.1.020') && looksLikeIpv4('999.1.1.1') && !looksLikeIpv4('nas.lan') && !looksLikeIpv4('1.2.3'));
});

test('ipv4Error, ipv4: fine, its leading zeros, or the caller’s message', () => {
  assert.equal(ipv4Error('192.168.1.20', 'An IPv4 address.'), undefined);
  assert.equal(ipv4Error('192.168.1.020', 'An IPv4 address.'), 'Write it without leading zeros: 192.168.1.20.');
  assert.equal(ipv4Error('192.168.1.256', 'An IPv4 address.'), 'An IPv4 address.');
  assert.equal(one(ipv4('An IPv4 address.'), '192.168.01.1'), 'Write it without leading zeros: 192.168.1.1.');
});

test('addressListError: the first entry’s leading zeros when zeros are all that’s wrong, else the caller’s message', () => {
  assert.equal(addressListError(['9.9.9.9', '1.1.1.1'], isIpv4, 'IPv4 addresses.'), undefined);
  assert.equal(addressListError([], isIpv4, 'IPv4 addresses.'), undefined);
  assert.equal(
    addressListError(['9.9.9.9', '1.1.1.01', '8.8.8.08'], isIpv4, 'IPv4 addresses.'),
    'Write it without leading zeros: 1.1.1.1.',
  );
  assert.equal(addressListError(['1.1.1.01', 'dns.example'], isIpv4, 'IPv4 addresses.'), 'IPv4 addresses.');
});

test('reading stays lenient, checking is strict: a saved 192.168.1.020 still reads as an address, to be shown with its error', () => {
  assert.equal(ipToInt('192.168.1.020'), ipToInt('192.168.1.20'));
  assert.ok(ipToInt('192.168.1.20') !== undefined);
  assert.ok(!isIpv4('192.168.1.020'));
});

test('isIpv6: an IPv4 address ending it has no leading zeros either', () => {
  assert.ok(isIpv6('::ffff:192.168.1.20'));
  assert.ok(isIpv6('64:ff9b::192.0.2.33'));
  assert.ok(!isIpv6('::ffff:192.168.1.020'));
  assert.ok(!isIpv6('::ffff:192.168.1.256'));
});
