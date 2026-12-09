// The Time and Network Quality forms' addresses: four numbers are an address,
// never a name, and one written with leading zeros says how to write it (the
// router's tools refuse it or read it as octal).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { qualityFormSchema, type QualityForm } from '../src/features/network-quality/model.ts';
import { timeFormSchema, type TimeForm } from '../src/features/time/model.ts';
import { formErrors } from '../src/lib/form/errors.ts';

const quality = (over: Partial<QualityForm> = {}): QualityForm => ({
  enabled: true,
  interval: '60',
  pingTarget: '1.1.1.1',
  customTarget: '',
  dnsDomain: 'openwrt.org',
  dnsServer: '',
  routes: false,
  ...over,
});

const time = (servers: string): TimeForm => ({ section: 'cfg01', hostname: 'MilkFlint', zonename: '', ntp: true, servers });

test('Network Quality: the ping target and the DNS server to time', () => {
  const errors = (over: Partial<QualityForm>): Partial<Record<string, string>> => formErrors(qualityFormSchema, quality(over));
  assert.deepEqual(errors({}), {});
  assert.deepEqual(errors({ pingTarget: 'custom', customTarget: '192.168.1.1' }), {});
  assert.deepEqual(errors({ pingTarget: 'custom', customTarget: 'example.com' }), {});
  assert.deepEqual(errors({ pingTarget: 'custom', customTarget: '2606:4700:4700::1111' }), {});
  assert.equal(
    errors({ pingTarget: 'custom', customTarget: '192.168.1.010' })['customTarget'],
    'Write it without leading zeros: 192.168.1.10.',
  );
  assert.equal(errors({ pingTarget: 'custom', customTarget: '192.168.1.256' })['customTarget'], 'An IP address or host name.');
  assert.deepEqual(errors({ dnsServer: '127.0.0.1#5354' }), {});
  assert.equal(errors({ dnsServer: '127.0.0.01#5354' })['dnsServer'], 'Write it without leading zeros: 127.0.0.1#5354.');
  assert.equal(errors({ dnsServer: '192.168.01.1' })['dnsServer'], 'Write it without leading zeros: 192.168.1.1.');
  const message = 'An IPv4 address, with #port when it isn’t 53, e.g. 127.0.0.1#5354.';
  for (const bad of ['dns.example', '127.0.0.1#', '127.0.0.1#53#54', '127.0.0.256'])
    assert.equal(errors({ dnsServer: bad })['dnsServer'], message, bad);
});

test('Time: NTP servers by name or address', () => {
  const error = (servers: string): string | undefined => formErrors(timeFormSchema, time(servers))['servers'];
  assert.equal(error('0.openwrt.pool.ntp.org\n192.168.1.5'), undefined);
  assert.equal(error('192.168.1.005'), 'Write it without leading zeros: 192.168.1.5.');
  assert.equal(error(''), 'One server name per line, e.g. 0.openwrt.pool.ntp.org.');
  assert.equal(error('192.168.1.5 bad_name'), 'One server name per line, e.g. 0.openwrt.pool.ntp.org.');
});
