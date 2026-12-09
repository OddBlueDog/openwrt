// The Operating Mode page's access point settings: the fixed address's
// checks (the router repeats them), the request the switch sends, and the
// form prefilled from the main router's network as the WAN port sees it.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  addressText,
  type ApForm,
  apAddress,
  firstSteps,
  initialForm,
  modeName,
  netmaskOf,
  apFormSchema,
  toRequest,
} from '../src/features/mode/model.ts';
import { formErrors } from '../src/lib/form/errors.ts';

const validate = (f: ApForm): Partial<Record<'ipaddr' | 'gateway' | 'dns', string>> => formErrors(apFormSchema, f);

const fixed = (over: Partial<ApForm> = {}): ApForm => ({
  proto: 'static',
  ipaddr: '192.168.0.2',
  prefix: '24',
  gateway: '192.168.0.1',
  dns: '',
  bridgeOffload: false,
  ...over,
});

test('a fixed address on the main router’s network is fine', () => {
  assert.deepEqual(validate(fixed()), {});
  assert.deepEqual(validate(fixed({ ipaddr: '10.0.3.200', prefix: '16', gateway: '10.0.0.1' })), {});
});

test('automatic needs nothing filled in', () => {
  assert.deepEqual(validate(fixed({ proto: 'dhcp', ipaddr: '', gateway: '' })), {});
});

test('a fixed address that isn’t one, or is the network or broadcast address, is refused', () => {
  for (const ipaddr of ['', '192.168.0', '192.168.0.256', 'router', '192.168.0.0', '192.168.0.255']) {
    assert.notEqual(validate(fixed({ ipaddr })).ipaddr, undefined, ipaddr);
  }
});

test('the main router must be on the same network, and not MilkFlint’s own address', () => {
  assert.match(validate(fixed({ gateway: '192.168.1.1' })).gateway ?? '', /same network/);
  assert.match(validate(fixed({ gateway: '192.168.0.2' })).gateway ?? '', /you picked/);
  assert.notEqual(validate(fixed({ gateway: '' })).gateway, undefined);
  assert.equal(validate(fixed({ prefix: '22', gateway: '192.168.3.1' })).gateway, undefined);
});

test('up to three DNS servers, IPv4, space or comma separated', () => {
  assert.equal(validate(fixed({ dns: '1.1.1.1, 9.9.9.9 8.8.8.8' })).dns, undefined);
  assert.equal(validate(fixed({ dns: '1.1.1.1 9.9.9.9 8.8.8.8 1.0.0.1' })).dns, 'Up to three.');
  assert.notEqual(validate(fixed({ dns: '1.1.1.1 dns.quad9.net' })).dns, undefined);
});

test('automatic sends only the mode, the protocol and the bridge fast path', () => {
  assert.deepEqual(toRequest(fixed({ proto: 'dhcp', bridgeOffload: true })), { mode: 'ap', proto: 'dhcp', bridge_offload: true });
});

test('a fixed address sends a netmask, and the main router as DNS when none is given', () => {
  assert.deepEqual(toRequest(fixed()), {
    mode: 'ap',
    proto: 'static',
    ipaddr: '192.168.0.2',
    netmask: '255.255.255.0',
    gateway: '192.168.0.1',
    dns: ['192.168.0.1'],
    bridge_offload: false,
  });
  assert.deepEqual(toRequest(fixed({ dns: '9.9.9.9,1.1.1.1' })).dns, ['9.9.9.9', '1.1.1.1']);
  assert.equal(netmaskOf(22), '255.255.252.0');
  assert.equal(netmaskOf(16), '255.255.0.0');
});

test('the form starts automatic, with the main router and its network size from the WAN port', () => {
  const f = initialForm({ ipaddr: '192.168.0.57', prefix: 22, gateway: '192.168.0.1' }, true);
  assert.equal(f.proto, 'dhcp');
  assert.equal(f.prefix, '22');
  assert.equal(f.gateway, '192.168.0.1');
  assert.equal(f.ipaddr, '');
  assert.equal(f.bridgeOffload, true);
  // without an address on the WAN port (or a strange prefix): /24, nothing filled in
  assert.deepEqual(initialForm(null, false), {
    proto: 'dhcp',
    ipaddr: '',
    prefix: '24',
    gateway: '',
    dns: '',
    bridgeOffload: false,
  });
  assert.equal(initialForm({ prefix: 31 }, false).prefix, '24');
});

test('where to open MilkFlint afterwards: its fixed address, or unknown when the main router picks', () => {
  assert.equal(apAddress(fixed({ ipaddr: ' 192.168.0.2 ' })), '192.168.0.2');
  assert.equal(apAddress(fixed({ proto: 'dhcp' })), undefined);
});

test('an address with its prefix, as the page shows it', () => {
  assert.equal(addressText({ ipaddr: '192.168.0.2', prefix: 24 }), '192.168.0.2/24');
  assert.equal(addressText({ ipaddr: '192.168.0.2', prefix: null }), '192.168.0.2');
  assert.equal(addressText({ ipaddr: null, prefix: 24 }), undefined);
  assert.equal(addressText(undefined), undefined);
  assert.equal(modeName('ap'), 'access point');
  assert.equal(modeName('router'), 'router');
});

test('what to do before access point mode: remove VLAN networks, take guest networks off their ports', () => {
  const n = (id: string, name: string): { id: string; name: string } => ({ id, name });
  assert.equal(firstSteps([n('net1', 'Cameras')]), 'On Subnets & VLANs, remove Cameras first.');
  assert.equal(
    firstSteps([n('net1', 'Cameras'), n('net2', 'IoT'), n('guest', 'Guests')]),
    'On Subnets & VLANs, remove Cameras and IoT and take Guests off its ports first.',
  );
  assert.equal(
    firstSteps([n('guest', 'Guests'), n('guest2', 'Visitors')]),
    'On Subnets & VLANs, take Guests and Visitors off their ports first.',
  );
  // a network set up in LuCI on one of br-lan's VLANs: the VLANs page can't remove it
  assert.equal(
    firstSteps([n('net1', 'Cameras'), n('iot', 'iot')]),
    'On Subnets & VLANs, remove Cameras first. In LuCI, remove iot (Network → Interfaces) first.',
  );
  assert.equal(firstSteps([n('iot', 'iot')]), 'In LuCI, remove iot (Network → Interfaces) first.');
});

test('an address, gateway or DNS server written with leading zeros says how to write it', () => {
  assert.equal(validate(fixed({ ipaddr: '192.168.0.02' })).ipaddr, 'Write it without leading zeros: 192.168.0.2.');
  assert.equal(validate(fixed({ gateway: '192.168.000.1' })).gateway, 'Write it without leading zeros: 192.168.0.1.');
  assert.equal(validate(fixed({ dns: '9.9.9.9 1.1.1.01' })).dns, 'Write it without leading zeros: 1.1.1.1.');
  assert.equal(validate(fixed({ dns: '9.9.9.9 dns.example' })).dns, 'IPv4 addresses, separated by spaces.');
});
