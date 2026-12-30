// Editing a port forward that's there writes what changed and nothing else:
// not what the form can't hold as stored (tcpudp, a port left to fw4), not
// a reflection_zone chosen in LuCI, and nothing at all while unedited.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { type FirewallData, firewallDevices, homeNetworksOf } from '../src/features/firewall/api.ts';
import { parseFirewall } from '../src/features/firewall/model.ts';
import {
  type ForwardForm,
  forwardChanges,
  forwardFormSchema,
  formOf,
  ROUTER,
} from '../src/features/port-forwards/forward-form.ts';
import type { Change, Section } from '../src/lib/api/uci.ts';
import { formErrors } from '../src/lib/form/errors.ts';
import { fw4Check, fw4Skipped } from './fw4-mirror.ts';
import { section } from './uci-fixture.ts';

const CAMERA = '02:00:00:00:00:51';

/** The LAN may reach the camera network; the sensors' is on its own. */
const base = [
  section('defaults', 'defaults', { input: 'REJECT', output: 'ACCEPT', forward: 'REJECT' }),
  section('zone', 'lan', { name: 'lan', network: ['lan'], input: 'ACCEPT', output: 'ACCEPT', forward: 'ACCEPT' }),
  section('zone', 'cam', { name: 'cam', network: ['cam'], input: 'REJECT', output: 'ACCEPT', forward: 'REJECT' }),
  section('zone', 'iot', { name: 'iot', network: ['iot'], input: 'REJECT', output: 'ACCEPT', forward: 'REJECT' }),
  section('zone', 'wan', { name: 'wan', network: ['wan'], input: 'REJECT', output: 'ACCEPT', forward: 'REJECT', masq: '1' }),
  section('forwarding', 'lan_cam', { src: 'lan', dest: 'cam' }),
];

function dataOf(sections: Section[]): FirewallData {
  const cfg = parseFirewall(sections, []);
  const networks = [
    { name: 'lan', up: true, device: 'br-lan', ipv4: { address: '192.168.1.1', prefix: 24 } },
    { name: 'cam', up: true, device: 'br-cam', ipv4: { address: '192.168.9.1', prefix: 24 } },
    { name: 'iot', up: true, device: 'br-iot', ipv4: { address: '192.168.8.1', prefix: 24 } },
    { name: 'wan', up: true, device: 'eth1', ipv4: { address: '203.0.113.5', prefix: 24 } },
  ];
  return {
    sections,
    milkflint: [],
    cfg,
    networks,
    // the camera is on, with nothing keeping its address
    devices: firewallDevices(
      {},
      [{ macaddr: CAMERA, ipaddr: '192.168.9.50', expires: 3600 }],
      [],
      homeNetworksOf({ networks, cfg }),
    ),
    names: { byMac: new Map(), byIp: new Map() },
    routerIp: '192.168.1.1',
    wanAddress: '203.0.113.5',
    upnp: undefined,
    hosts: [],
  };
}

const NVR = { name: 'nvr', src: 'wan', dest: 'cam', proto: 'tcp', src_dport: '8443', dest_ip: '192.168.9.50', dest_port: '8443' };

/** What saving the forward stored as `values` writes, once `edit` is made to its form. */
function saved(values: Record<string, string | string[]>, edit: Partial<ForwardForm> = {}): Change[] {
  const sections = [...base, section('redirect', 'fwd', values)];
  const data = dataOf(sections);
  const forward = data.cfg.redirects[0];
  assert.ok(forward !== undefined);
  const f = { ...formOf(forward, data), ...edit };
  assert.deepEqual(formErrors(forwardFormSchema(forward, data), { ...f, routerConfirmed: true }), {});
  return forwardChanges(f, forward, data);
}
const set = (values: Record<string, string | string[]>): Change => ({ op: 'set', config: 'firewall', section: 'fwd', values });
const unset = (...options: string[]): Change => ({ op: 'unset', config: 'firewall', section: 'fwd', options });

const stored: Record<string, Record<string, string | string[]>> = {
  plain: NVR,
  'reflected into three zones by LuCI': { ...NVR, reflection_zone: ['cam', 'lan', 'iot'] },
  'reflected into another zone only': { ...NVR, reflection_zone: ['iot'] },
  'both protocols as fw3 wrote them, the same port inside': {
    name: 'game',
    src: 'wan',
    dest: 'lan',
    proto: 'tcpudp',
    src_dport: '3074',
    dest_ip: '192.168.1.60',
  },
  'its zone left to fw4': { name: 'web', src: 'wan', src_dport: '443', dest_ip: '192.168.1.60', target: 'DNAT' },
  'a protocol the form has no choice for': { ...NVR, proto: ['icmp'] },
  'to the router': { name: 'dns', src: 'wan', proto: 'udp', src_dport: '5353', dest_port: '53', target: 'DNAT' },
  'every port': { name: 'dmz', src: 'wan', dest: 'lan', proto: 'all', dest_ip: '192.168.1.60', target: 'DNAT' },
};

for (const [name, values] of Object.entries(stored)) {
  test(`a forward opened and saved unedited writes nothing, a new name only the name: ${name}`, () => {
    assert.deepEqual(fw4Skipped(fw4Check([...base, section('redirect', 'fwd', values)])), []);
    assert.deepEqual(saved(values), []);
    assert.deepEqual(saved(values, { name: 'Renamed' }), [set({ name: 'Renamed' })]);
  });
}

test('a custom reflection_zone goes only when where the forward leads, or reflection itself, changes', () => {
  const custom = { ...NVR, reflection_zone: ['cam', 'lan', 'iot'] };
  assert.deepEqual(saved(custom, { ip: '192.168.9.51' }), [set({ dest_ip: '192.168.9.51' })], 'another device in the same zone');
  assert.deepEqual(saved(custom, { ip: '192.168.8.20' }), [
    set({ dest: 'iot', dest_ip: '192.168.8.20' }),
    unset('reflection_zone'),
  ]);
  assert.deepEqual(saved(custom, { reflection: false }), [set({ reflection: '0' }), unset('reflection_zone')]);
  assert.deepEqual(saved({ ...NVR, reflection: '0' }, { reflection: true }), [
    set({ reflection_zone: ['cam', 'lan'] }),
    unset('reflection'),
  ]);
  assert.deepEqual(
    saved({ ...NVR, dest: 'iot', dest_ip: '192.168.8.20' }, { ip: '192.168.9.50' }),
    [set({ dest: 'cam', dest_ip: '192.168.9.50', reflection_zone: ['cam', 'lan'] })],
    'moved to a network the LAN may reach',
  );
});

test('a new internet port keeps the device’s port the form shows, which fw4 took from the old one', () => {
  const same = { name: 'game', src: 'wan', dest: 'lan', proto: 'udp', src_dport: '3074', dest_ip: '192.168.1.60' };
  assert.deepEqual(saved(same, { extPort: '3075' }), [set({ src_dport: '3075', dest_port: '3074' })]);
  assert.deepEqual(saved(same, { extPort: '3075', intPort: '3075' }), [set({ src_dport: '3075', dest_port: '3075' })]);
});

test('a new device gets its own zone, whatever zone the forward had', () => {
  assert.deepEqual(saved({ ...NVR, dest: 'lan' }, { ip: '192.168.9.51' }), [
    set({ dest: 'cam', dest_ip: '192.168.9.51', reflection_zone: ['cam', 'lan'] }),
  ]);
  assert.deepEqual(saved(NVR, { ip: ROUTER, routerConfirmed: true }), [unset('dest', 'dest_ip')]);
});

test('keeping the device’s address is offered for a forward that’s there, and written once it’s asked for', () => {
  const changes = saved(NVR, { reserve: true });
  assert.deepEqual(
    changes.map((c) => [c.op, c.config]),
    [['add', 'dhcp']],
  );
});

test('a forward with tcpudp clashes with another on the same port, by either protocol', () => {
  const data = dataOf([
    ...base,
    section('redirect', 'fwd', {
      name: 'game',
      src: 'wan',
      dest: 'lan',
      proto: 'tcpudp',
      src_dport: '3074',
      dest_ip: '192.168.1.60',
    }),
  ]);
  for (const proto of ['tcp', 'udp', 'tcp udp'] as const) {
    const f = { ...formOf(undefined, data), name: 'other', proto, extPort: '3074', ip: '192.168.1.61' };
    assert.deepEqual(Object.keys(formErrors(forwardFormSchema(undefined, data), f)), ['extPort'], proto);
  }
});

test('a forward that’s gone from the firewall is never added again by saving its editor', () => {
  const data = dataOf([...base, section('redirect', 'cfg0a1234', NVR)]);
  const forward = data.cfg.redirects[0];
  const after = dataOf([...base, section('redirect', 'cfg09abcd', NVR)]);
  assert.deepEqual(forwardChanges({ ...formOf(forward, after), name: 'Renamed', reserve: true }, forward, after), []);
});
