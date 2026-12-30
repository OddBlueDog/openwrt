import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  availableBands,
  firstBootScript,
  gateEncryptionOf,
  gateSummary,
  meshFormSchema,
  nodeTypeLabel,
  portalDetectFor,
  roleFromPortalDetect,
  toChanges,
  toForm,
} from '@/features/mesh/model';
import type { Section } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';

const sec = (type: string, name: string, opts: Record<string, string> = {}): Section => ({
  '.type': type,
  '.name': name,
  ...opts,
});

const dualBandWireless = (): Section[] => [
  sec('wifi-device', 'radio0', { band: '2g' }),
  sec('wifi-device', 'radio1', { band: '5g' }),
];

test('availableBands reflects actual radios (Flint 2 dual-band hides 6 GHz)', () => {
  assert.deepEqual(availableBands(dualBandWireless()), ['5g', '2g']);
  assert.deepEqual(availableBands([...dualBandWireless(), sec('wifi-device', 'radio2', { band: '6g' })]), ['5g', '2g', '6g']);
  assert.deepEqual(availableBands([]), ['5g', '2g']);
});

test('portalDetectFor maps main-auto and peer to 1 and main-fixed to 0', () => {
  assert.equal(portalDetectFor('main-auto'), '1');
  assert.equal(portalDetectFor('peer'), '1');
  assert.equal(portalDetectFor('main-fixed'), '0');
  assert.equal(roleFromPortalDetect('0'), 'main-fixed');
  assert.equal(roleFromPortalDetect('1'), 'main-auto');
  assert.equal(roleFromPortalDetect('5'), 'peer');
});

test('toForm starts off by default and normalises bands and role metadata', () => {
  const empty = toForm([], dualBandWireless(), []);
  assert.equal(empty.enabled, false);
  assert.equal(empty.autoConfig, false);
  assert.equal(empty.role, 'main-auto');
  assert.equal(empty.band, '5g');
  assert.equal(empty.autoMeshId, 'MilkFlintMesh');
  assert.equal(empty.gateEncryption, '2');

  // Band 6g falls back to 5g on dual-band Flint 2; 2g40 normalises to 2g; milkflint.mesh.role wins.
  const fromPeer = toForm(
    [sec('mesh11sd', 'setup', { enabled: '1', auto_config: '1', portal_detect: '1', auto_mesh_band: '6g' })],
    dualBandWireless(),
    [sec('mesh', 'mesh', { role: 'peer' })],
  );
  assert.equal(fromPeer.enabled, true);
  assert.equal(fromPeer.autoConfig, true);
  assert.equal(fromPeer.role, 'peer');
  assert.equal(fromPeer.band, '5g');

  const from2g40 = toForm([sec('mesh11sd', 'setup', { auto_mesh_band: '2g40' })], dualBandWireless());
  assert.equal(from2g40.band, '2g');
});

test('the gate starts from the home network (auto-config gives every AP its name, encryption and password)', () => {
  const wireless = [
    ...dualBandWireless(),
    sec('wifi-iface', 'guest_5g', {
      device: 'radio1',
      mode: 'ap',
      ssid: 'Visitors',
      encryption: 'psk2',
      key: 'guestpass',
      network: 'guest',
    }),
    sec('wifi-iface', 'old', {
      device: 'radio1',
      mode: 'ap',
      ssid: 'Old one',
      encryption: 'psk2',
      key: 'oldpass1',
      disabled: '1',
    }),
    sec('wifi-iface', 'default_radio1', {
      device: 'radio1',
      mode: 'ap',
      ssid: 'Our Home',
      encryption: 'sae',
      key: 'home-secret',
      network: 'lan',
    }),
  ];
  const fresh = toForm([], wireless, []);
  assert.equal(fresh.gateSsid, 'OurHome');
  assert.equal(fresh.gateEncryption, '1');
  assert.equal(fresh.gateKey, 'home-secret');
  // what mesh11sd already has wins
  const saved = toForm(
    [sec('mesh11sd', 'setup', { mesh_gate_base_ssid: 'Gate', mesh_gate_encryption: '3', mesh_gate_key: 'gatepass' })],
    wireless,
  );
  assert.deepEqual([saved.gateSsid, saved.gateEncryption, saved.gateKey], ['Gate', '3', 'gatepass']);
  // a gate encryption of its own without a key: no home password next to it
  assert.equal(toForm([sec('mesh11sd', 'setup', { mesh_gate_encryption: '3' })], wireless).gateKey, '');
  // no home network: mesh11sd's own defaults
  assert.deepEqual([toForm([], dualBandWireless()).gateSsid, toForm([], dualBandWireless()).gateEncryption], ['MilkFlint', '2']);
  assert.equal(gateEncryptionOf('sae-mixed+ccmp'), '2');
  assert.equal(gateEncryptionOf('psk-mixed'), '3');
  assert.equal(gateEncryptionOf('wpa3'), undefined);
});

test('toChanges writes mesh11sd.setup + milkflint.mesh, forces auto_config=0 when off, and unsets empty keys', () => {
  const initial = toForm([], dualBandWireless(), []);
  const enabledForm = {
    ...initial,
    enabled: true,
    autoConfig: true,
    role: 'peer' as const,
    autoMeshId: 'HomeMesh',
    autoMeshKey: 'mesh-secret',
    band: '5g' as const,
    gateSsid: 'My Home',
    gateEncryption: '2' as const,
    gateKey: 'wifi-password',
  };

  const added = toChanges(enabledForm, [], []);
  assert.deepEqual(added, [
    {
      op: 'add',
      config: 'mesh11sd',
      type: 'mesh11sd',
      name: 'setup',
      values: {
        enabled: '1',
        auto_config: '1',
        portal_detect: '1',
        auto_mesh_id: 'HomeMesh',
        auto_mesh_key: 'mesh-secret',
        auto_mesh_band: '5g',
        mesh_gate_base_ssid: 'MyHome',
        mesh_gate_encryption: '2',
        mesh_gate_key: 'wifi-password',
        ssid_suffix_enable: '0',
        mesh_gate_enable: '1',
      },
    },
    {
      op: 'add',
      config: 'milkflint',
      type: 'mesh',
      name: 'mesh',
      values: { role: 'peer' },
    },
  ]);

  // Round-trip from the written UCI produces zero diff.
  const savedMesh = [
    sec('mesh11sd', 'setup', {
      enabled: '1',
      auto_config: '1',
      portal_detect: '1',
      auto_mesh_id: 'HomeMesh',
      auto_mesh_key: 'mesh-secret',
      auto_mesh_band: '5g',
      mesh_gate_base_ssid: 'MyHome',
      mesh_gate_encryption: '2',
      mesh_gate_key: 'wifi-password',
      ssid_suffix_enable: '0',
      mesh_gate_enable: '1',
    }),
  ];
  const savedMeta = [sec('mesh', 'mesh', { role: 'peer' })];
  assert.deepEqual(toChanges(toForm(savedMesh, dualBandWireless(), savedMeta), savedMesh, savedMeta), []);

  // Turning mesh off forces auto_config='0' and clearing optional keys unsets them.
  const turnedOff = {
    ...enabledForm,
    enabled: false,
    autoConfig: true,
    autoMeshKey: '',
    gateEncryption: '4' as const,
  };
  const offChanges = toChanges(turnedOff, savedMesh, savedMeta);
  assert.deepEqual(
    offChanges.find((c) => c.op === 'set' && c.config === 'mesh11sd'),
    {
      op: 'set',
      config: 'mesh11sd',
      section: 'setup',
      values: { enabled: '0', auto_config: '0', mesh_gate_encryption: '4' },
    },
  );
  assert.deepEqual(
    offChanges.find((c) => c.op === 'unset' && c.config === 'mesh11sd'),
    {
      op: 'unset',
      config: 'mesh11sd',
      section: 'setup',
      options: ['auto_mesh_key', 'mesh_gate_key'],
    },
  );
});

test('meshFormSchema validates mesh ID, mesh key, gate SSID length, and gate key', () => {
  const base = toForm([], dualBandWireless(), []);
  // Disabled default with empty gateKey is valid so user can keep mesh off (even if autoConfig was previously on).
  assert.deepEqual(formErrors(meshFormSchema, base), {});
  assert.deepEqual(formErrors(meshFormSchema, { ...base, enabled: false, autoConfig: true, gateKey: '' }), {});

  // Enabling with WPA2/WPA3 gate encryption requires an 8–63 char gate password.
  const on = { ...base, enabled: true, autoMeshKey: 'backhaul-pass' };
  assert.notEqual(formErrors(meshFormSchema, on)['gateKey'], undefined);
  assert.deepEqual(formErrors(meshFormSchema, { ...on, gateKey: 'longenough' }), {});
  // OWE ('4') and Open ('0') do not require a gate password.
  assert.deepEqual(formErrors(meshFormSchema, { ...on, gateEncryption: '4', gateKey: '' }), {});
  // A mesh that's on needs a mesh key of its own (mesh11sd would derive one from the Mesh ID)
  assert.notEqual(
    formErrors(meshFormSchema, { ...on, autoMeshKey: '', gateEncryption: '4', gateKey: '' })['autoMeshKey'],
    undefined,
  );
  assert.notEqual(formErrors(meshFormSchema, { ...on, autoMeshKey: '   ', gateKey: 'longenough' })['autoMeshKey'], undefined);

  assert.notEqual(formErrors(meshFormSchema, { ...base, autoMeshId: '' })['autoMeshId'], undefined);
  assert.notEqual(formErrors(meshFormSchema, { ...base, autoMeshId: 'a'.repeat(33) })['autoMeshId'], undefined);
  assert.notEqual(formErrors(meshFormSchema, { ...base, autoMeshKey: 'short' })['autoMeshKey'], undefined);
  assert.notEqual(formErrors(meshFormSchema, { ...base, ssidSuffix: true, gateSsid: 'a'.repeat(23) })['gateSsid'], undefined);
  assert.equal(formErrors(meshFormSchema, { ...base, ssidSuffix: false, gateSsid: 'a'.repeat(23) })['gateSsid'], undefined);
});

test('firstBootScript enables mesh11sd safely, escapes UCI quotes, and summarises gate config', () => {
  const form = {
    ...toForm([], dualBandWireless(), []),
    enabled: true,
    autoMeshId: "Tom's Mesh",
    autoMeshKey: 'backhaul-pass',
    band: '5g' as const,
    gateSsid: 'Home Wifi',
    gateEncryption: '2' as const,
    gateKey: "my'secret",
    ssidSuffix: true,
  };
  const script = firstBootScript(form);
  assert.match(script, /uci set mesh11sd\.setup\.enabled='1'/);
  assert.match(script, /uci set mesh11sd\.setup\.auto_config='0'/);
  assert.match(script, /uci set mesh11sd\.setup\.portal_detect='1'/);
  assert.match(script, /uci set mesh11sd\.setup\.mesh_gate_enable='1'/);
  assert.match(script, /uci set mesh11sd\.setup\.auto_mesh_id='Tom'\\''s Mesh'/);
  assert.match(script, /uci set mesh11sd\.setup\.mesh_gate_base_ssid='HomeWifi'/);
  assert.match(script, /uci set mesh11sd\.setup\.mesh_gate_key='my'\\''secret'/);
  assert.match(script, /\/etc\/init\.d\/mesh11sd enable/);

  // Open mode omits mesh_gate_key; empty mesh key omits auto_mesh_key.
  const openScript = firstBootScript({ ...form, autoMeshKey: '', gateEncryption: '4' });
  assert.ok(!openScript.includes('auto_mesh_key'));
  assert.ok(!openScript.includes('mesh_gate_key'));
  // a stock OpenWrt peer has no /etc/config/milkflint
  assert.ok(!script.includes('milkflint.'));
  assert.ok(
    script.split('\n').every((l) => l === '' || l.startsWith('#') || l.startsWith('uci ') || l.startsWith('/etc/init.d/')),
  );

  assert.equal(gateSummary(form), 'HomeWifi · WPA2/WPA3 mixed · MAC suffix');
  assert.equal(nodeTypeLabel('MRP'), 'Portal');
  assert.equal(nodeTypeLabel('MPE'), 'Peer');
  assert.equal(nodeTypeLabel('N/A'), null);
  assert.equal(nodeTypeLabel(null), null);
});
