// The Internet page's changes: the client ID (DHCP option 61) as text or hex,
// the provider's VLAN, PPPoE's IPv6 on wan6, and what going between them leaves.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { fromStored, hexToText, textToHex, toStored } from '../src/features/internet/client-id.ts';
import {
  internetConnectionsFrom,
  type InternetForm,
  internetFormSchema,
  sqmQueueTo,
  toChanges,
  wanPort,
} from '../src/features/internet/model.ts';
import { changes as multiWanChanges, newLine, planError, readPlan } from '../src/features/multi-wan/model.ts';
import { formErrors } from '../src/lib/form/errors.ts';
import { ifbOf } from '../src/features/sqm/cake.ts';
import { pppoeDevice, sqmData } from '../src/features/sqm/model.ts';
import type { Change, Section } from '../src/lib/api/uci.ts';
import { applied, section } from './uci-fixture.ts';

const validate = (f: InternetForm): Partial<Record<keyof InternetForm, string>> => formErrors(internetFormSchema, f);

const form = (over: Partial<InternetForm> = {}): InternetForm => ({
  proto: 'dhcp',
  username: '',
  password: '',
  ipaddr: '',
  netmask: '255.255.255.0',
  gateway: '',
  staticDns: '',
  ipv6: true,
  wan6Exists: true,
  wan6Device: 'eth1',
  port: 'eth1',
  vlan: '',
  vlanSection: undefined,
  clientIdMode: 'text',
  clientId: '',
  sqmQueue: undefined,
  usbBackup: false,
  multiWanKind: '',
  usbKind: '',
  usbDevice: '',
  apn: '',
  apnUser: '',
  apnPassword: '',
  apnAuth: 'pap',
  pin: '',
  ipType: 'ipv4v6',
  roaming: false,
  ...over,
});

const wanValues = (changes: readonly Change[]): Record<string, string | string[]> => {
  const c = changes.find((x) => x.op === 'set' && x.section === 'wan');
  assert.ok(c?.op === 'set');
  return c.values;
};
const wanUnset = (changes: readonly Change[]): string[] => {
  const c = changes.find((x) => x.op === 'unset' && x.section === 'wan');
  assert.ok(c?.op === 'unset');
  return c.options;
};
const wan6 = (changes: readonly Change[]): Change | undefined => changes.find((c) => c.op === 'set' && c.section === 'wan6');
const sqmChanges = (changes: readonly Change[]): Change[] => changes.filter((c) => c.config === 'sqm');

/** Smart Queue's queue as sqm-scripts ships it (section eth1), with Fibre / Ethernet */
const fibreQueue = (values: Record<string, string> = {}): Section =>
  section('queue', 'eth1', {
    enabled: '1',
    interface: 'eth1',
    download: '80000',
    upload: '20000',
    linklayer: 'ethernet',
    overhead: '44',
    tcMPU: '84',
    linklayer_advanced: '1',
    ...values,
  });

test('client ID: text goes out as hex and reads back as text', () => {
  const sky = 'username@skydsl|password';
  const stored = toStored('text', sky);
  assert.equal(stored, textToHex(sky));
  assert.deepEqual(fromStored(stored), { mode: 'text', value: sky });
  assert.equal(hexToText('61:62-63 64'), 'abcd');
});

test('client ID: bytes that aren’t text stay hex', () => {
  assert.deepEqual(fromStored('01aabbcc'), { mode: 'hex', value: '01aabbcc' });
  assert.equal(hexToText('01aabbcc'), undefined);
  assert.equal(toStored('hex', '01:AA-bb cc'), '01aabbcc');
  assert.equal(toStored('hex', 'abc'), undefined);
  assert.equal(toStored('hex', 'xy'), undefined);
});

test('client ID: not hex at all, as OpenWrt would ignore it, shows as it is', () => {
  assert.deepEqual(fromStored('not hex!'), { mode: 'text', value: 'not hex!' });
  assert.deepEqual(fromStored(''), { mode: 'text', value: '' });
});

test('client ID: 255 bytes at most, counted in bytes', () => {
  assert.equal(toStored('text', ''), '');
  assert.equal(toStored('text', 'x'.repeat(255))?.length, 510);
  assert.equal(toStored('text', 'x'.repeat(256)), undefined);
  assert.equal(toStored('text', 'é'.repeat(128)), undefined, '256 bytes in 128 characters');
  assert.equal(toStored('text', 'é'.repeat(127))?.length, 508);
  assert.equal(toStored('hex', 'ab'.repeat(256)), undefined);
  assert.equal(toStored('hex', 'ab'.repeat(255))?.length, 510);
  assert.equal(textToHex('é'), 'c3a9');
});

test('client ID: written only when edited, unset when cleared, sendclientid out of the way', () => {
  const before = form();
  const set = toChanges(form({ clientId: 'abc' }), before);
  assert.equal(wanValues(set)['clientid'], '616263');
  assert.ok(wanUnset(set).includes('sendclientid'));
  assert.ok(wanUnset(toChanges(form(), form({ clientId: 'abc' }))).includes('clientid'));
  // a value OpenWrt can't use stays until it's edited
  const odd = form({ clientId: 'not hex!' });
  assert.deepEqual(toChanges(odd, odd), []);
});

test('wan’s device as a port and a VLAN', () => {
  const vlanDev = section('device', 'wan_vlan', { type: '8021q', name: 'eth1.911', ifname: 'eth1', vid: '911' });
  assert.deepEqual(wanPort([vlanDev], 'eth1.911'), { port: 'eth1', vlan: '911', vlanSection: 'wan_vlan' });
  // netifd's own way: a name like eth1.911
  assert.deepEqual(wanPort([], 'eth1.101'), { port: 'eth1', vlan: '101', vlanSection: undefined });
  assert.deepEqual(wanPort([], 'wan'), { port: 'wan', vlan: '', vlanSection: undefined });
  // a bridge device isn't a VLAN by name
  assert.deepEqual(wanPort([section('device', 'x', { type: 'bridge', name: 'br-wan' })], 'br-wan'), {
    port: 'br-wan',
    vlan: '',
    vlanSection: undefined,
  });
});

test('adding a VLAN: an 802.1q device, wan and wan6 on it', () => {
  const before = form();
  const changes = toChanges(form({ vlan: '911' }), before);
  assert.deepEqual(changes[0], {
    op: 'add',
    config: 'network',
    type: 'device',
    name: 'wan_vlan',
    values: { type: '8021q', ifname: 'eth1', vid: '911', name: 'eth1.911' },
  });
  assert.equal(wanValues(changes)['device'], 'eth1.911');
  assert.deepEqual(wan6(changes), { op: 'set', config: 'network', section: 'wan6', values: { device: 'eth1.911' } });
});

test('changing a VLAN rewrites its section; taking it away deletes it and goes back to the port', () => {
  const before = form({ vlan: '911', vlanSection: 'cfg0a', wan6Device: 'eth1.911' });
  const moved = toChanges(form({ vlan: '101', vlanSection: 'cfg0a', wan6Device: 'eth1.911' }), before);
  assert.deepEqual(moved[0], {
    op: 'set',
    config: 'network',
    section: 'cfg0a',
    values: { type: '8021q', ifname: 'eth1', vid: '101', name: 'eth1.101' },
  });
  assert.equal(wanValues(moved)['device'], 'eth1.101');
  const gone = toChanges(form({ vlan: '', vlanSection: 'cfg0a', wan6Device: 'eth1.911' }), before);
  assert.deepEqual(gone[0], { op: 'delete', config: 'network', section: 'cfg0a' });
  assert.equal(wanValues(gone)['device'], 'eth1');
  assert.deepEqual(wan6(gone), { op: 'set', config: 'network', section: 'wan6', values: { device: 'eth1' } });
});

test('a VLAN by name only (netifd’s): nothing to delete when it goes', () => {
  const before = form({ vlan: '101', wan6Device: 'eth1.101' });
  const changes = toChanges(form({ wan6Device: 'eth1.101' }), before);
  assert.ok(!changes.some((c) => c.op === 'delete'));
  assert.equal(wanValues(changes)['device'], 'eth1');
});

test('the VLAN unchanged: wan’s device isn’t written', () => {
  assert.deepEqual(wanValues(toChanges(form({ clientId: 'abc' }), form())), { clientid: '616263' });
  assert.deepEqual(toChanges(form({ vlan: '911' }), form({ vlan: '911' })), []);
});

test('to PPPoE: its login, IPv6 on the link, wan6 following wan’s connection', () => {
  const changes = toChanges(form({ proto: 'pppoe', username: 'u', password: 'p' }), form());
  const v = wanValues(changes);
  assert.equal(v['proto'], 'pppoe');
  assert.equal(v['username'], 'u');
  assert.equal(v['password'], 'p');
  assert.equal(v['ipv6'], '1');
  assert.deepEqual(wan6(changes), { op: 'set', config: 'network', section: 'wan6', values: { device: '@wan' } });
});

test('PPPoE with IPv6 off asks for none, and wan6 is off', () => {
  const changes = toChanges(form({ proto: 'pppoe', username: 'u', ipv6: false }), form());
  assert.equal(wanValues(changes)['ipv6'], '0');
  assert.deepEqual(wan6(changes), { op: 'set', config: 'network', section: 'wan6', values: { device: '@wan', disabled: '1' } });
});

test('from PPPoE: wan6 goes back on the port, and the login comes out', () => {
  const before = form({ proto: 'pppoe', username: 'u', password: 'p', wan6Device: '@wan' });
  const changes = toChanges(form({ wan6Device: '@wan' }), before);
  assert.ok(wanUnset(changes).includes('username'));
  assert.ok(wanUnset(changes).includes('password'));
  assert.ok(wanUnset(changes).includes('ipv6'));
  assert.deepEqual(wan6(changes), { op: 'set', config: 'network', section: 'wan6', values: { device: 'eth1' } });
});

test('from PPPoE to a VLAN on the port: wan6 on the VLAN', () => {
  const before = form({ proto: 'pppoe', username: 'u', wan6Device: '@wan' });
  assert.deepEqual(wan6(toChanges(form({ vlan: '911', wan6Device: '@wan' }), before)), {
    op: 'set',
    config: 'network',
    section: 'wan6',
    values: { device: 'eth1.911' },
  });
});

test('wan6 on @wan set in LuCI under DHCP stays there', () => {
  const f = form({ wan6Device: '@wan' });
  assert.equal(wan6(toChanges(f, f)), undefined);
});

test('a VLAN under PPPoE: the link on the VLAN, wan6 still following it', () => {
  const before = form({ proto: 'pppoe', username: 'u', wan6Device: '@wan' });
  const changes = toChanges(form({ proto: 'pppoe', username: 'u', vlan: '101', wan6Device: '@wan' }), before);
  assert.equal(wanValues(changes)['device'], 'eth1.101');
  assert.equal(wan6(changes), undefined);
});

test('no wan6 section: one on @wan is added when IPv6 is on, none when it’s off', () => {
  assert.deepEqual(toChanges(form({ wan6Exists: false }), form({ wan6Exists: false, ipv6: false })).at(-1), {
    op: 'add',
    config: 'network',
    type: 'interface',
    name: 'wan6',
    values: { device: '@wan', proto: 'dhcpv6' },
  });
  assert.ok(
    !toChanges(form({ wan6Exists: false, ipv6: false }), form({ wan6Exists: false, ipv6: false })).some((c) => c.op === 'add'),
  );
});

test('a fixed address: its DNS servers, and the provider’s ignored; away, they all come out', () => {
  const fixed = form({
    proto: 'static',
    ipaddr: '203.0.113.2',
    netmask: '255.255.255.0',
    gateway: '203.0.113.1',
    staticDns: '1.1.1.1, 9.9.9.9',
  });
  const v = wanValues(toChanges(fixed, form()));
  assert.deepEqual(v['dns'], ['1.1.1.1', '9.9.9.9']);
  assert.equal(v['peerdns'], '0');
  assert.equal(v['ipaddr'], '203.0.113.2');
  const u = wanUnset(toChanges(form(), fixed));
  for (const option of ['ipaddr', 'netmask', 'gateway', 'dns', 'peerdns']) assert.ok(u.includes(option), option);
});

test('its checks', () => {
  assert.deepEqual(validate(form()), {});
  assert.notEqual(validate(form({ proto: 'pppoe' })).username, undefined);
  const s = validate(form({ proto: 'static', ipaddr: 'x', netmask: '', gateway: '1.2.3', staticDns: '' }));
  for (const field of ['ipaddr', 'netmask', 'gateway', 'staticDns'] as const) assert.notEqual(s[field], undefined, field);
  assert.notEqual(
    validate(form({ proto: 'static', ipaddr: '1.1.1.2', gateway: '1.1.1.1', staticDns: '1.1.1.1 fd00::1' })).staticDns,
    undefined,
  );
  for (const vlan of ['0', '4095', 'x', '12345']) assert.notEqual(validate(form({ vlan })).vlan, undefined, vlan);
  for (const vlan of ['', '1', '4094']) assert.equal(validate(form({ vlan })).vlan, undefined, vlan);
  assert.notEqual(validate(form({ clientIdMode: 'hex', clientId: 'xyz' })).clientId, undefined);
  assert.notEqual(validate(form({ clientId: 'x'.repeat(256) })).clientId, undefined);
  assert.equal(
    validate(form({ proto: 'pppoe', username: 'u', clientIdMode: 'hex', clientId: 'xyz' })).clientId,
    undefined,
    'only DHCP sends one',
  );
});

test('to PPPoE: Smart Queue moves onto the session, with Fibre / Ethernet’s overhead there', () => {
  const q = fibreQueue();
  const changes = toChanges(form({ proto: 'pppoe', username: 'u', sqmQueue: q }), form({ sqmQueue: q }));
  assert.deepEqual(sqmChanges(changes), [
    { op: 'set', config: 'sqm', section: 'eth1', values: { interface: 'pppoe-wan', overhead: '52' } },
  ]);
  // the Smart Queue page then has it as Fibre / Ethernet, on the session, with nothing to warn about
  const sqm = applied({ sqm: [q] }, sqmChanges(changes))['sqm'] ?? [];
  const data = sqmData({ sqm, firewall: [], milkflint: [], wanDevice: 'pppoe-wan', wanProto: 'pppoe', devices: [] });
  assert.equal(data.form.device, 'pppoe-wan');
  assert.equal(data.form.device, data.pppoe);
  assert.equal(data.form.link, 'ethernet');
});

test('from PPPoE: back onto the port, with the port’s overhead, under a VLAN too', () => {
  const q = fibreQueue({ interface: 'pppoe-wan', overhead: '52' });
  const before = form({ proto: 'pppoe', username: 'u', wan6Device: '@wan', sqmQueue: q });
  assert.deepEqual(sqmChanges(toChanges(form({ wan6Device: '@wan', sqmQueue: q }), before)), [
    { op: 'set', config: 'sqm', section: 'eth1', values: { interface: 'eth1', overhead: '44' } },
  ]);
  const vlan = form({ proto: 'pppoe', username: 'u', vlan: '911', vlanSection: 'wan_vlan', wan6Device: '@wan', sqmQueue: q });
  assert.deepEqual(sqmChanges(toChanges({ ...vlan, proto: 'dhcp' }, vlan)), [
    { op: 'set', config: 'sqm', section: 'eth1', values: { interface: 'eth1', overhead: '44' } },
  ]);
});

test('to PPPoE from a VLAN: a queue on the port or on the VLAN goes to the session', () => {
  for (const on of ['eth1', 'eth1.911']) {
    const q = fibreQueue({ interface: on });
    const before = form({ vlan: '911', vlanSection: 'wan_vlan', wan6Device: 'eth1.911', sqmQueue: q });
    assert.deepEqual(sqmChanges(toChanges({ ...before, proto: 'pppoe', username: 'u' }, before)), [
      { op: 'set', config: 'sqm', section: 'eth1', values: { interface: 'pppoe-wan', overhead: '52' } },
    ]);
  }
});

test('Smart Queue stays where it is otherwise', () => {
  const q = fibreQueue();
  // no PPPoE either side
  assert.deepEqual(
    sqmChanges(
      toChanges(
        form({ proto: 'static', ipaddr: '203.0.113.2', gateway: '203.0.113.1', staticDns: '1.1.1.1', sqmQueue: q }),
        form({ sqmQueue: q }),
      ),
    ),
    [],
  );
  assert.deepEqual(sqmChanges(toChanges(form({ vlan: '911', sqmQueue: q }), form({ sqmQueue: q }))), []);
  // PPPoE all along
  const p = form({
    proto: 'pppoe',
    username: 'u',
    wan6Device: '@wan',
    sqmQueue: fibreQueue({ interface: 'pppoe-wan', overhead: '52' }),
  });
  assert.deepEqual(sqmChanges(toChanges({ ...p, username: 'v' }, p)), []);
  // a queue put on another device
  const elsewhere = fibreQueue({ interface: 'lan4' });
  assert.deepEqual(
    sqmChanges(toChanges(form({ proto: 'pppoe', username: 'u', sqmQueue: elsewhere }), form({ sqmQueue: elsewhere }))),
    [],
  );
  // no queue, or no sqm
  assert.deepEqual(sqmChanges(toChanges(form({ proto: 'pppoe', username: 'u' }), form())), []);
});

test('custom link options move as they are', () => {
  const q = fibreQueue({ overhead: '40', tcMPU: '64' });
  assert.deepEqual(sqmChanges(toChanges(form({ proto: 'pppoe', username: 'u', sqmQueue: q }), form({ sqmQueue: q }))), [
    { op: 'set', config: 'sqm', section: 'eth1', values: { interface: 'pppoe-wan' } },
  ]);
});

test('Smart Queue on a WAN VLAN follows when that VLAN is changed or cleared', () => {
  const q = fibreQueue({ interface: 'eth1.40' });
  const before = form({ vlan: '40', vlanSection: 'wan_vlan', wan6Device: 'eth1.40', sqmQueue: q });
  assert.deepEqual(sqmChanges(toChanges({ ...before, vlan: '35' }, before)), [
    { op: 'set', config: 'sqm', section: 'eth1', values: { interface: 'eth1.35' } },
  ]);
  assert.deepEqual(sqmChanges(toChanges({ ...before, vlan: '' }, before)), [
    { op: 'set', config: 'sqm', section: 'eth1', values: { interface: 'eth1' } },
  ]);
});

test('where the page says Smart Queue goes, as its changes move it', () => {
  const q = fibreQueue();
  assert.equal(sqmQueueTo(form({ proto: 'pppoe', sqmQueue: q }), form({ sqmQueue: q })), 'pppoe-wan');
  const p = fibreQueue({ interface: 'pppoe-wan', overhead: '52' });
  assert.equal(sqmQueueTo(form({ sqmQueue: p }), form({ proto: 'pppoe', sqmQueue: p })), 'eth1');
  assert.equal(sqmQueueTo(form({ proto: 'static', sqmQueue: q }), form({ sqmQueue: q })), undefined);
  assert.equal(sqmQueueTo(form({ proto: 'pppoe' }), form()), undefined, 'no queue');
});

test('a fixed address: leading zeros in any of its fields say how to write it', () => {
  const fixed = form({ proto: 'static', ipaddr: '203.0.113.10', gateway: '203.0.113.1', staticDns: '9.9.9.9' });
  assert.deepEqual(validate(fixed), {});
  assert.equal(validate({ ...fixed, ipaddr: '203.0.113.010' }).ipaddr, 'Write it without leading zeros: 203.0.113.10.');
  assert.equal(validate({ ...fixed, netmask: '255.255.255.000' }).netmask, 'Write it without leading zeros: 255.255.255.0.');
  assert.equal(validate({ ...fixed, gateway: '203.000.113.1' }).gateway, 'Write it without leading zeros: 203.0.113.1.');
  assert.equal(validate({ ...fixed, staticDns: '9.9.9.9, 1.1.1.01' }).staticDns, 'Write it without leading zeros: 1.1.1.1.');
  assert.equal(validate({ ...fixed, staticDns: '' }).staticDns, 'Enter one or more IPv4 addresses, separated by commas.');
});

// ---- Multi-WAN / secondary WAN configuration (LuCI-compatible) ----

test('internetConnectionsFrom discovers single-WAN, Inverted Dual-WAN, lan3/lan4 VLANs, and LuCI wan2', () => {
  const single = internetConnectionsFrom({
    network: [
      section('interface', 'wan', { device: 'eth1', proto: 'dhcp' }),
      section('interface', 'wan6', { device: 'eth1', proto: 'dhcpv6' }),
      section('interface', 'lan', { device: 'br-lan', proto: 'static' }),
    ],
    firewall: [section('zone', 'wan_z', { name: 'wan', network: ['wan', 'wan6'] })],
    mwan3: [],
    boardWanPort: 'eth1',
  });
  assert.equal(single.multiWan, false);
  assert.deepEqual(
    single.connections.map((c) => [c.iface, c.label, c.role, c.canUsb]),
    [['wan', 'WAN', undefined, true]],
  );

  // Inverted Dual-WAN + LuCI-created wan2 + USB backup (excluded from wired tabs) + IPv6 companion
  const dual = internetConnectionsFrom({
    network: [
      section('interface', 'wan', { device: 'eth1', proto: 'dhcp', metric: '20' }),
      section('interface', 'wan6', { device: 'eth1', proto: 'dhcpv6' }),
      section('device', 'mfwan_lan1_vlan', { type: '8021q', ifname: 'lan1', vid: '35', name: 'lan1.35' }),
      section('interface', 'mfwan_lan1', { device: 'lan1.35', proto: 'dhcp', metric: '10' }),
      section('interface', 'wan2', { device: 'lan3.40', proto: 'pppoe', username: 'isp2' }),
      section('interface', 'wan26', { device: '@wan2', proto: 'dhcpv6' }),
      section('interface', 'wan_usb', { device: 'usb0', proto: 'dhcp' }),
    ],
    firewall: [section('zone', 'wan_z', { name: 'wan', network: ['wan', 'wan6', 'mfwan_lan1', 'wan2', 'wan26', 'wan_usb'] })],
    mwan3: [
      section('globals', 'globals', { enabled: '1', mmx_mask: '0x3F00', mf_strategy: 'backup' }),
      section('interface', 'mfwan_lan1', { mf_managed: '1', enabled: '1', family: 'ipv4' }),
      section('interface', 'wan', { mf_managed: '1', enabled: '1', family: 'ipv4' }),
    ],
    boardWanPort: 'eth1',
  });
  assert.equal(dual.multiWan, true);
  assert.deepEqual(
    dual.connections.map((c) => [c.iface, c.label, c.role, c.canUsb, c.form.port, c.form.vlan, c.ipv6Iface]),
    [
      ['mfwan_lan1', 'LAN 1', 'primary', false, 'lan1', '35', 'mfwan_lan16'],
      ['wan', 'WAN', 'backup', true, 'eth1', '', 'wan6'],
      ['wan2', 'wan2', undefined, false, 'lan3', '40', 'wan26'],
    ],
  );
  // wan2 paired with its existing wan26 companion
  assert.equal(dual.connections[2]?.form.wan6Exists, true);
  assert.equal(dual.connections[2].form.ipv6, true);
  // mfwan_lan1 has no IPv6 companion yet -> ipv6 off by default
  assert.equal(dual.connections[0]?.form.wan6Exists, false);
  assert.equal(dual.connections[0].form.ipv6, false);
});

test('configuring VLAN, PPPoE, Static IP, Client ID, and IPv6 on secondary WAN mfwan_lan3 produces standard LuCI UCI', () => {
  const base = internetConnectionsFrom({
    network: [
      section('interface', 'wan', { device: 'eth1', proto: 'dhcp', metric: '20' }),
      section('interface', 'wan6', { device: 'eth1', proto: 'dhcpv6' }),
      section('interface', 'mfwan_lan3', { device: 'lan3', proto: 'dhcp', mf_managed: '1', mf_bridge: 'br-lan', metric: '10' }),
    ],
    firewall: [section('zone', 'wan_z', { name: 'wan', network: ['wan', 'wan6', 'mfwan_lan3'] })],
    mwan3: [
      section('globals', 'globals', { enabled: '1', mmx_mask: '0x3F00', mf_strategy: 'backup' }),
      section('interface', 'mfwan_lan3', { mf_managed: '1', enabled: '1', family: 'ipv4' }),
      section('interface', 'wan', { mf_managed: '1', enabled: '1', family: 'ipv4' }),
    ],
    sqm: [fibreQueue()],
    boardWanPort: 'eth1',
  });
  const lan3 = base.connections.find((c) => c.iface === 'mfwan_lan3');
  assert.ok(lan3 !== undefined);
  assert.equal(lan3.form.sqmQueue, undefined, 'wan SQM queue is never attached to secondary WAN');

  // 1. Add VLAN 35 + DHCP client ID while Multi-WAN is enabled (allowed because cable stays plain)
  const withVlan: InternetForm = { ...lan3.form, vlan: '35', clientId: 'user@isp' };
  assert.deepEqual(validate(withVlan), {});
  const vlanOps = toChanges(withVlan, lan3.form);
  assert.deepEqual(vlanOps[0], {
    op: 'add',
    config: 'network',
    type: 'device',
    name: 'mfwan_lan3_vlan',
    values: { type: '8021q', ifname: 'lan3', vid: '35', name: 'lan3.35' },
  });
  const setLan3 = vlanOps.find((c) => c.op === 'set' && c.section === 'mfwan_lan3');
  assert.ok(setLan3?.op === 'set');
  assert.equal(setLan3.values['device'], 'lan3.35');
  assert.equal(setLan3.values['clientid'], textToHex('user@isp'));
  assert.ok(!vlanOps.some((c) => ('section' in c && (c.section === 'wan' || c.section === 'wan6')) || c.config === 'sqm'));

  // 2. Switch to PPPoE with IPv6 enabled -> creates mfwan_lan36 on @mfwan_lan3 and adds it to wan firewall zone
  const withPppoe: InternetForm = { ...lan3.form, proto: 'pppoe', username: 'fiber2', password: 'pw', vlan: '35', ipv6: true };
  assert.deepEqual(validate(withPppoe), {});
  const pppoeOps = toChanges(withPppoe, lan3.form);
  assert.ok(
    pppoeOps.some(
      (c) =>
        c.op === 'add' &&
        c.config === 'network' &&
        c.name === 'mfwan_lan36' &&
        c.values['device'] === '@mfwan_lan3' &&
        c.values['proto'] === 'dhcpv6',
    ),
  );
  assert.ok(
    pppoeOps.some(
      (c) =>
        c.op === 'set' &&
        c.config === 'firewall' &&
        c.section === 'wan_z' &&
        Array.isArray(c.values['network']) &&
        c.values['network'].includes('mfwan_lan36'),
    ),
  );
});

test('editing mfwan_lan3 with a VLAN stays 100% compatible with Multi-WAN and never returns lan3 to br-lan', () => {
  const ports = [
    { role: 'wan', device: 'eth1' },
    { role: 'lan', device: 'lan1' },
    { role: 'lan', device: 'lan2' },
    { role: 'lan', device: 'lan3' },
    { role: 'lan', device: 'lan4' },
    { role: 'lan', device: 'lan5' },
  ];
  const baseCfg = {
    network: [
      section('device', 'br_lan', { name: 'br-lan', type: 'bridge', ports: ['lan1', 'lan2', 'lan3', 'lan4', 'lan5'] }),
      section('interface', 'lan', { device: 'br-lan', proto: 'static' }),
      section('interface', 'wan', { device: 'eth1', proto: 'dhcp' }),
    ],
    firewall: [section('zone', 'wan_z', { name: 'wan', network: ['wan'] })],
    mwan3: [section('globals', 'globals', { enabled: '0', mmx_mask: '0x3F00' })],
    ports,
  };
  const seeded = applied(
    { network: baseCfg.network, firewall: baseCfg.firewall, mwan3: baseCfg.mwan3 },
    multiWanChanges(
      { enabled: true, strategy: 'backup', links: [newLine('mfwan_lan3', 'ipv4', 'lan3'), newLine('wan', 'ipv4')], rules: [] },
      baseCfg,
    ),
  );
  const initialNetwork = seeded['network'] ?? [];
  const firewall = seeded['firewall'] ?? [];
  const mwan3 = seeded['mwan3'] ?? [];

  // User adds VLAN 35 on mfwan_lan3 via the Internet tab
  const before = internetConnectionsFrom({ network: initialNetwork, firewall, mwan3, boardWanPort: 'eth1' });
  const lan3 = before.connections.find((c) => c.iface === 'mfwan_lan3');
  assert.ok(lan3 !== undefined);
  const afterInternet = applied({ network: initialNetwork, firewall, mwan3 }, toChanges({ ...lan3.form, vlan: '35' }, lan3.form));

  // Now Multi-WAN reads and saves its plan: valid, preserves VLAN 35, zero drift!
  const mwanCfg = {
    network: afterInternet['network'] ?? [],
    firewall: afterInternet['firewall'] ?? [],
    mwan3: afterInternet['mwan3'] ?? [],
    ports,
  };
  const plan = readPlan(mwanCfg);
  assert.equal(planError(plan, mwanCfg), undefined);
  const mwanOps = multiWanChanges(plan, mwanCfg);
  assert.deepEqual(mwanOps, []);
  const lan3Sec = mwanCfg.network.find((s) => s['.name'] === 'mfwan_lan3');
  assert.equal(lan3Sec?.['device'], 'lan3.35');
  assert.equal(lan3Sec['mf_managed'], undefined);
  assert.equal(lan3Sec['mf_bridge'], undefined);
  const brPorts = mwanCfg.network.find((s) => s['.name'] === 'br_lan')?.['ports'];
  assert.ok(Array.isArray(brPorts) && !brPorts.includes('lan3'));
  // And Multi-WAN still accepts adding a third link (lan4) alongside VLAN-tagged lan3
  const planWithLan4 = { ...plan, links: [...plan.links, newLine('mfwan_lan4', 'ipv4', 'lan4')] };
  assert.equal(planError(planWithLan4, mwanCfg), undefined);
});

test('enabling IPv6 on a Multi-WAN auto-managed port hands off mf_managed so disabling Multi-WAN never orphans @mfwan_lan3', () => {
  const ports = [
    { role: 'wan', device: 'eth1' },
    { role: 'lan', device: 'lan1' },
    { role: 'lan', device: 'lan2' },
    { role: 'lan', device: 'lan3' },
  ];
  const baseCfg = {
    network: [
      section('device', 'br_lan', { name: 'br-lan', type: 'bridge', ports: ['lan1', 'lan2', 'lan3'] }),
      section('interface', 'lan', { device: 'br-lan', proto: 'static' }),
      section('interface', 'wan', { device: 'eth1', proto: 'dhcp' }),
    ],
    firewall: [section('zone', 'wan_z', { name: 'wan', network: ['wan'] })],
    mwan3: [section('globals', 'globals', { enabled: '0', mmx_mask: '0x3F00' })],
    ports,
  };
  const seeded = applied(
    { network: baseCfg.network, firewall: baseCfg.firewall, mwan3: baseCfg.mwan3 },
    multiWanChanges(
      { enabled: true, strategy: 'backup', links: [newLine('wan', 'ipv4'), newLine('mfwan_lan3', 'ipv4', 'lan3')], rules: [] },
      baseCfg,
    ),
  );
  const before = internetConnectionsFrom({
    network: seeded['network'] ?? [],
    firewall: seeded['firewall'] ?? [],
    mwan3: seeded['mwan3'] ?? [],
    boardWanPort: 'eth1',
  });
  const lan3 = before.connections.find((c) => c.iface === 'mfwan_lan3');
  assert.ok(lan3 !== undefined);
  // Turn IPv6 ON while keeping DHCP and no VLAN
  const afterIpv6 = applied(
    { network: seeded['network'] ?? [], firewall: seeded['firewall'] ?? [], mwan3: seeded['mwan3'] ?? [] },
    toChanges({ ...lan3.form, ipv6: true }, lan3.form),
  );
  const mwanCfg = {
    network: afterIpv6['network'] ?? [],
    firewall: afterIpv6['firewall'] ?? [],
    mwan3: afterIpv6['mwan3'] ?? [],
    ports,
  };
  assert.deepEqual(multiWanChanges(readPlan(mwanCfg), mwanCfg), [], 'zero Multi-WAN drift after enabling IPv6');
  // Disabling Multi-WAN preserves both mfwan_lan3 and mfwan_lan36 (no orphaned @mfwan_lan3!)
  const disabled = applied(
    { network: mwanCfg.network, firewall: mwanCfg.firewall, mwan3: mwanCfg.mwan3 },
    multiWanChanges({ ...readPlan(mwanCfg), enabled: false }, mwanCfg),
  );
  assert.equal(
    disabled['network']?.some((s) => s['.name'] === 'mfwan_lan3'),
    true,
  );
  assert.equal(
    disabled['network'].some((s) => s['.name'] === 'mfwan_lan36' && s['device'] === '@mfwan_lan3'),
    true,
  );
});

test('clearing a shared 802.1q VLAN device does not delete it; empty port rejects VLAN ID', () => {
  const data = internetConnectionsFrom({
    network: [
      section('device', 'luci_v35', { type: '8021q', ifname: 'lan3', vid: '35', name: 'lan3.35' }),
      section('interface', 'wan', { device: 'eth1', proto: 'dhcp' }),
      section('interface', 'mfwan_lan3', { device: 'lan3.35', proto: 'dhcp' }),
      section('interface', 'iptv', { device: 'lan3.35', proto: 'dhcp' }),
      section('interface', 'wan2', { proto: 'dhcp' }),
    ],
    firewall: [section('zone', 'wan_z', { name: 'wan', network: ['wan', 'mfwan_lan3', 'wan2'] })],
    mwan3: [],
    boardWanPort: 'eth1',
  });
  const lan3 = data.connections.find((c) => c.iface === 'mfwan_lan3');
  assert.ok(lan3 !== undefined);
  assert.equal(lan3.form.sharedVlan, true);
  const cleared = toChanges({ ...lan3.form, vlan: '' }, lan3.form);
  assert.ok(!cleared.some((c) => c.op === 'delete' && c.section === 'luci_v35'));

  const wan2 = data.connections.find((c) => c.iface === 'wan2');
  assert.ok(wan2 !== undefined);
  assert.equal(wan2.form.port, '');
  assert.notEqual(validate({ ...wan2.form, vlan: '35' }).vlan, undefined);
});

test('a LuCI-named provider VLAN keeps IPv6 and its queue on the same device until the VLAN changes', () => {
  const { connections } = internetConnectionsFrom({
    network: [
      section('device', 'luci_vlan', { type: '8021q', ifname: 'lan3', vid: '35', name: 'isp-trunk' }),
      section('interface', 'wan', { device: 'isp-trunk', proto: 'dhcp' }),
      section('interface', 'wan6', { device: 'isp-trunk', proto: 'dhcpv6' }),
    ],
    firewall: [],
    mwan3: [],
    sqm: [fibreQueue({ interface: 'isp-trunk' })],
    boardWanPort: 'eth1',
  });
  const f = connections[0]?.form;
  assert.ok(f);
  assert.ok(!toChanges({ ...f, clientId: 'modem' }, f).some((c) => 'section' in c && c.section === 'wan6'));
  assert.equal(sqmQueueTo({ ...f, vlan: '40' }, f), 'lan3.40');
  assert.equal(sqmQueueTo({ ...f, vlan: '' }, f), 'lan3');
  assert.equal(sqmQueueTo({ ...f, proto: 'pppoe' }, f), 'pppoe-wan');
});

test('changing a provider tag reuses an existing LuCI device and never overwrites a shared section', () => {
  const original = section('device', 'wan_vlan', { type: '8021q', ifname: 'eth1', vid: '35', name: 'eth1.35' });
  const move = (other: Section) => {
    const network = [
      original,
      other,
      section('interface', 'wan', { device: 'eth1.35', proto: 'dhcp' }),
      section('interface', 'wan6', { device: 'eth1.35', proto: 'dhcpv6' }),
    ];
    const sqm = [fibreQueue({ interface: 'eth1.35' })];
    const f = internetConnectionsFrom({ network, sqm, firewall: [], mwan3: [], boardWanPort: 'eth1' }).connections[0]?.form;
    assert.ok(f);
    const after = applied({ network, sqm }, toChanges({ ...f, vlan: '40' }, f));
    const devices = after['network']?.filter((s) => s['.type'] === 'device') ?? [];
    assert.equal(new Set(devices.map((s) => s['.name'])).size, devices.length);
    const target = devices.filter((s) => s['vid'] === '40');
    assert.equal(target.length, 1);
    for (const id of ['wan', 'wan6'])
      assert.equal(after['network']?.find((s) => s['.name'] === id)?.['device'], target[0]?.['name']);
    assert.equal(after['sqm']?.[0]?.['interface'], target[0]?.['name']);
    return devices;
  };
  for (const name of ['eth1.40', 'isp-trunk']) {
    const existing = section('device', 'luci', { type: '8021q', ifname: 'eth1', vid: '40', name, mtu: '1492' });
    assert.deepEqual(move(existing), [existing]);
  }
  const shared = move(section('interface', 'iptv', { device: 'eth1.35', proto: 'dhcp' }));
  assert.deepEqual(
    shared.find((s) => s['.name'] === 'wan_vlan'),
    original,
  );
});

test('each secondary PPPoE line has its own session and download shaper after kernel truncation', () => {
  const sessions = ['wan', 'mfwan_lan1', 'mfwan_lan2', 'mfwan_lan3', 'mfwan_lan4', 'mfwan_lan5'].map(pppoeDevice);
  assert.equal(new Set(sessions.map(ifbOf)).size, sessions.length);
  for (const name of sessions) assert.equal(ifbOf(name), `ifb4${name}`);
});

test('SQM moves onto a unique kernel-length PPPoE session for a secondary port', () => {
  const q = fibreQueue({ interface: 'lan3' });
  const data = internetConnectionsFrom({
    network: [
      section('interface', 'wan', { device: 'eth1', proto: 'dhcp' }),
      section('interface', 'mfwan_lan3', { device: 'lan3', proto: 'dhcp' }),
    ],
    firewall: [section('zone', 'wan_z', { name: 'wan', network: ['wan', 'mfwan_lan3'] })],
    mwan3: [],
    sqm: [q],
    boardWanPort: 'eth1',
  });
  const lan3 = data.connections.find((c) => c.iface === 'mfwan_lan3');
  assert.ok(lan3 !== undefined);
  assert.equal(lan3.form.sqmQueue?.['.name'], 'eth1');
  const ops = toChanges({ ...lan3.form, proto: 'pppoe', username: 'u' }, lan3.form);
  assert.deepEqual(sqmChanges(ops), [
    { op: 'set', config: 'sqm', section: 'eth1', values: { interface: 'pppoe-mf3', overhead: '52' } },
  ]);
  assert.ok(
    ops.some(
      (c) => c.op === 'set' && c.config === 'network' && c.section === 'mfwan_lan3' && c.values['pppname'] === 'pppoe-mf3',
    ),
  );
});

test('a PPPoE name set by LuCI is preserved and its queue still follows the port back to DHCP', () => {
  const d = internetConnectionsFrom({
    network: [section('interface', 'mfwan_lan4', { device: 'lan4.40', proto: 'pppoe', pppname: 'pppoe-fibre' })],
    firewall: [],
    mwan3: [],
    sqm: [fibreQueue({ interface: 'pppoe-fibre' })],
    boardWanPort: 'eth1',
  });
  const f = d.connections.find((c) => c.iface === 'mfwan_lan4')?.form;
  assert.ok(f);
  assert.ok(!toChanges({ ...f, username: 'me' }, f).some((c) => c.op === 'set' && 'pppname' in c.values));
  assert.equal(sqmQueueTo({ ...f, proto: 'dhcp' }, f), 'lan4');
});

test('changing one of two PPPoE lines moves only its own queue, irrespective of queue order', () => {
  const backup = section('queue', 'backup', { interface: 'pppoe-mf4' });
  const primary = section('queue', 'primary', { interface: 'pppoe-wan' });
  for (const sqm of [[backup], [backup, primary], [primary, backup]]) {
    const { connections } = internetConnectionsFrom({
      network: [
        section('interface', 'wan', { device: 'eth1', proto: 'pppoe' }),
        section('interface', 'mfwan_lan4', { device: 'lan4.40', proto: 'pppoe', pppname: 'pppoe-mf4' }),
      ],
      firewall: [section('zone', 'outside', { name: 'wan', network: ['wan', 'mfwan_lan4'] })],
      sqm,
      mwan3: [],
      boardWanPort: 'eth1',
    });
    const switching = (iface: string) => {
      const f = connections.find((c) => c.iface === iface)?.form;
      assert.ok(f);
      return sqmChanges(toChanges({ ...f, proto: 'dhcp' }, f)).map((c) => ('section' in c ? c.section : undefined));
    };
    assert.deepEqual(switching('wan'), sqm.includes(primary) ? ['primary'] : []);
    assert.deepEqual(switching('mfwan_lan4'), ['backup']);
  }
});

/** The network config after saving `edit` on `iface`'s form, and what differs from before: "wan2.password". */
function edited(network: Section[], iface: string, edit: Partial<InternetForm>) {
  const firewall = [section('zone', 'wan_z', { name: 'wan', network: ['wan', 'wan6', 'wan2'] })];
  const f = internetConnectionsFrom({ network, firewall, mwan3: [], boardWanPort: 'eth1' }).connections.find(
    (c) => c.iface === iface,
  )?.form;
  assert.ok(f, iface);
  const next = { ...f, ...edit };
  assert.deepEqual(validate(next), {}, iface);
  const after = applied({ network, firewall }, toChanges(next, f));
  const differs = new Set<string>();
  const old = Object.entries({ network, firewall });
  for (const [config, sections] of old)
    for (const name of new Set([...sections, ...(after[config] ?? [])].map((s) => s['.name']))) {
      const a = sections.find((s) => s['.name'] === name);
      const b = after[config]?.find((s) => s['.name'] === name);
      for (const o of new Set([...Object.keys(a ?? {}), ...Object.keys(b ?? {})]))
        if (JSON.stringify(a?.[o]) !== JSON.stringify(b?.[o])) differs.add(a && b ? `${name}.${o}` : name);
    }
  return { form: f, after: after['network'] ?? [], differs: [...differs].sort() };
}

// as LuCI makes them, with options this page doesn't show
const luciLines: Record<string, Record<string, string | string[]>> = {
  dhcp: { proto: 'dhcp', device: 'lan5', peerdns: '0', dns: ['9.9.9.9'], hostname: 'router' },
  static: {
    proto: 'static',
    device: 'lan5',
    ipaddr: '203.0.113.5',
    netmask: '255.255.255.248',
    gateway: '203.0.113.1',
    dns: ['9.9.9.9'],
    ip6gw: '2001:db8::1',
  },
  pppoe: { proto: 'pppoe', device: 'lan5', username: 'u', password: 'p', peerdns: '0', dns: ['9.9.9.9'], mtu: '1492' },
  l2tp: { proto: 'l2tp', server: 'l2tp.isp.example', username: 'u', password: 'p', ipv6: 'auto', peerdns: '0', dns: ['9.9.9.9'] },
  qmi: {
    proto: 'qmi',
    device: '/dev/cdc-wdm0',
    apn: 'web',
    auth: 'both',
    username: 'u',
    password: 'p',
    pdptype: 'ipv4',
    ipv6: '0',
  },
  mbim: { proto: 'mbim', device: '/dev/cdc-wdm0', apn: 'web', username: 'u', password: 'p', peerdns: '0', dns: ['9.9.9.9'] },
};

test('a save on the Internet page writes only what was edited, whatever the connection and whoever made it', () => {
  const edits: [string, Partial<InternetForm>, (iface: string) => string[]][] = [
    ['dhcp', { clientId: 'x' }, (i) => [`${i}.clientid`]],
    ['dhcp', { vlan: '40' }, (i) => [`${i}.device`, `${i}_vlan`]],
    ['static', { gateway: '203.0.113.2' }, (i) => [`${i}.gateway`]],
    ['static', { ipaddr: '203.0.113.6' }, (i) => [`${i}.ipaddr`]],
    ['static', { staticDns: '1.1.1.1' }, (i) => [`${i}.dns`, `${i}.peerdns`]],
    ['pppoe', { password: 'new' }, (i) => [`${i}.password`]],
    ['pppoe', { username: 'new' }, (i) => [`${i}.username`]],
    ['pppoe', { ipv6: false }, (i) => [`${i}.ipv6`]],
    ['pppoe', { vlan: '40' }, (i) => [`${i}.device`, `${i}_vlan`]],
  ];
  for (const [proto, edit, want] of edits)
    for (const iface of ['wan', 'wan2']) {
      const wan = section('interface', 'wan', { proto: 'dhcp', device: 'eth1' });
      const line = section('interface', iface, luciLines[proto]);
      const { differs } = edited(iface === 'wan' ? [line] : [wan, line], iface, edit);
      assert.deepEqual(differs, want(iface), `${iface} ${proto} ${JSON.stringify(edit)}`);
    }
  // protocols without fields of their own here: IPv6 is a section beside them
  for (const proto of ['l2tp', 'qmi', 'mbim']) {
    const lines = [section('interface', 'wan', { proto: 'dhcp' }), section('interface', 'wan2', luciLines[proto])];
    assert.deepEqual(edited(lines, 'wan2', { ipv6: true }).differs, ['wan26', 'wan_z.network'], proto);
  }
  assert.deepEqual(edited([section('interface', 'wan', luciLines['l2tp'])], 'wan', { ipv6: true }).differs, ['wan6']);
  // on wan a modem has fields: LuCI's stays LuCI's, with wan6 beside it as it was
  for (const proto of ['qmi', 'mbim']) {
    const lines = [
      section('interface', 'wan', luciLines[proto]),
      section('interface', 'wan6', { proto: 'dhcpv6', device: '@wan' }),
    ];
    assert.deepEqual(edited(lines, 'wan', { apn: 'mobile' }).differs, ['wan.apn'], proto);
    // the router acts on a QMI modem's roaming only with the mark
    const roaming = proto === 'qmi' ? ['wan.allow_roaming', 'wan.mf_usb'] : ['wan.allow_roaming'];
    assert.deepEqual(edited(lines, 'wan', { roaming: true }).differs, roaming, proto);
  }
});

test('nothing edited, nothing written', () => {
  for (const proto of Object.keys(luciLines))
    for (const iface of ['wan', 'wan2'])
      for (const wan6 of ['eth1', '@wan', 'lan2'])
        assert.deepEqual(
          edited(
            [
              ...(iface === 'wan' ? [] : [section('interface', 'wan', { proto: 'dhcp', device: 'eth1' })]),
              section('interface', iface, luciLines[proto]),
              section('interface', 'wan6', { proto: 'dhcpv6', device: wan6 }),
            ],
            iface,
            {},
          ).differs,
          [],
          `${iface} ${proto} wan6 on ${wan6}`,
        );
});

test('another protocol takes the old one’s options with it, and keeps what neither has', () => {
  const wan = section('interface', 'wan', { proto: 'dhcp', device: 'eth1' });
  const to = (from: string, edit: Partial<InternetForm>): Section | undefined =>
    edited([wan, section('interface', 'wan2', luciLines[from])], 'wan2', edit).after.find((s) => s['.name'] === 'wan2');
  const line = (values: Record<string, string | string[]>) => section('interface', 'wan2', { device: 'lan5', ...values });
  assert.deepEqual(to('pppoe', { proto: 'dhcp', ipv6: false }), line({ proto: 'dhcp', mtu: '1492' }));
  assert.deepEqual(to('static', { proto: 'dhcp' }), line({ proto: 'dhcp', ip6gw: '2001:db8::1' }));
  assert.deepEqual(
    to('dhcp', { proto: 'pppoe', username: 'u', password: 'p' }),
    line({ proto: 'pppoe', username: 'u', password: 'p', ipv6: '0', hostname: 'router' }),
  );
  assert.deepEqual(to('l2tp', { proto: 'dhcp' }), section('interface', 'wan2', { proto: 'dhcp', server: 'l2tp.isp.example' }));
});

test('PPPoE left to find IPv6 by itself has it on, and stays so until it’s turned off', () => {
  for (const ipv6 of [undefined, 'auto']) {
    const line = section('interface', 'wan2', { ...luciLines['pppoe'], ...(ipv6 !== undefined && { ipv6 }) });
    const lines = [section('interface', 'wan', { proto: 'dhcp', device: 'eth1' }), line];
    const { form: f } = edited(lines, 'wan2', { password: 'new' });
    assert.equal(f.ipv6, true);
    assert.equal(edited(lines, 'wan2', { ipv6: false }).after.find((s) => s['.name'] === 'wan2')?.['ipv6'], '0');
    // a cable line has no IPv6 of its own: it gets the interface for it
    assert.ok(edited(lines, 'wan2', { proto: 'dhcp' }).after.some((s) => s['.name'] === 'wan26'));
  }
  // wan6 is there but doesn't agree: the switch says what PPPoE does, and leaving PPPoE keeps to the switch
  for (const [ipv6, wan6] of [
    ['auto', '1'],
    ['0', '0'],
  ] as const) {
    const lines = [
      section('interface', 'wan', { ...luciLines['pppoe'], ipv6 }),
      section('interface', 'wan6', { proto: 'dhcpv6', device: 'eth1', disabled: wan6 }),
    ];
    const { form: f, differs } = edited(lines, 'wan', { password: 'new' });
    assert.equal(f.ipv6, ipv6 === 'auto');
    assert.deepEqual(differs, ['wan.password']);
    const cable = edited(lines, 'wan', { proto: 'dhcp' }).after.find((s) => s['.name'] === 'wan6');
    assert.equal(cable?.['disabled'], ipv6 === 'auto' ? '0' : '1');
  }
  const off = section('interface', 'wan2', { ...luciLines['pppoe'], ipv6: '0' });
  const lines = [section('interface', 'wan', { proto: 'dhcp' }), off];
  const on = edited(lines, 'wan2', { ipv6: true });
  assert.equal(on.form.ipv6, false);
  assert.deepEqual(on.differs, ['wan2.ipv6', 'wan26', 'wan_z.network']);
});

test('LuCI’s <name>_6 is a line’s IPv6 too, and an IPv6 interface goes along only from the line’s own device', () => {
  const wan = section('interface', 'wan', { proto: 'dhcp', device: 'eth1' });
  const lines = (device: string) => [
    wan,
    section('interface', 'wan2', { proto: 'dhcp', device: 'lan5' }),
    section('interface', 'wan2_6', { proto: 'dhcpv6', device }),
  ];
  const vlan = edited(lines('lan5'), 'wan2', { vlan: '40' });
  assert.equal(vlan.form.ipv6, true);
  assert.equal(vlan.after.find((s) => s['.name'] === 'wan2_6')?.['device'], 'lan5.40');
  assert.deepEqual(edited(lines('lan5'), 'wan2', { ipv6: false }).differs, ['wan2_6.disabled']);
  assert.deepEqual(edited(lines('lan4'), 'wan2', { vlan: '40' }).differs, ['wan2.device', 'wan2_vlan']);
});

test('a setup made in LuCI: the connections in the order of the policy its default rule uses', () => {
  const data = (over: readonly Section[]) =>
    internetConnectionsFrom({
      boardWanPort: 'eth1',
      firewall: [section('zone', 'wan_z', { name: 'wan', network: ['wan', 'wan2'] })],
      network: [
        section('interface', 'wan', { proto: 'dhcp', device: 'eth1' }),
        section('interface', 'wan2', { proto: 'dhcp', device: 'lan4' }),
      ],
      mwan3: [
        section('globals', 'globals', { mmx_mask: '0x3F00' }),
        section('interface', 'wan', { enabled: '1', family: 'ipv4' }),
        section('interface', 'wan2', { enabled: '1', family: 'ipv4' }),
        section('member', 'wan_m2', { interface: 'wan', metric: '2' }),
        section('member', 'wan2_m1', { interface: 'wan2', metric: '1' }),
        section('member', 'wan_games', { interface: 'wan', metric: '1' }),
        section('policy', 'wan2_first', { use_member: ['wan_m2', 'wan2_m1'] }),
        section('policy', 'games', { use_member: ['wan_games'] }),
        ...over,
      ],
    });
  const roles = (over: readonly Section[]) => data(over).connections.map((c) => [c.iface, c.role]);
  const games = section('rule', 'games', { dest_port: '3074', proto: 'udp', use_policy: 'games' });
  const rest = section('rule', 'default_rule_v4', { dest_ip: '0.0.0.0/0', family: 'ipv4', use_policy: 'wan2_first' });
  assert.deepEqual(roles([games, rest]), [
    ['wan2', 'primary'],
    ['wan', 'backup'],
  ]);
  // no rule for everything: whichever each goes over first somewhere
  assert.deepEqual(roles([games]), [
    ['wan', 'balanced'],
    ['wan2', 'balanced'],
  ]);
});

test('a modem set up in LuCI can still be saved while Multi-WAN watches it', () => {
  const { connections } = internetConnectionsFrom({
    boardWanPort: 'eth1',
    firewall: [section('zone', 'wan_z', { name: 'wan', network: ['wan', 'wan2'] })],
    network: ['wan', 'wan2'].map((name, i) =>
      section('interface', name, { proto: 'qmi', device: `/dev/cdc-wdm${String(i)}`, apn: 'internet' }),
    ),
    mwan3: [
      section('globals', 'globals', { enabled: '1', mmx_mask: '0x3F00', mf_managed: '1' }),
      ...['wan', 'wan2'].map((name) => section('interface', name, { enabled: '1', family: 'ipv4', mf_managed: '1' })),
    ],
  });
  assert.deepEqual(
    connections.map((c) => [c.iface, c.form.proto, c.form.multiWanKind, validate(c.form).proto]),
    [
      ['wan', 'usb', 'ipv4', undefined],
      ['wan2', 'qmi', 'plain', undefined],
    ],
  );
});
