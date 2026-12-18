// Performance tuning's summary: which settings differ from MilkFlint's
// defaults, in the page's tiers, so the folded expert options can say what
// they hold.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { GroPort } from '../src/features/tuning/api.ts';
import { changedSettings, defaults, groNow, toChanges, tuningData } from '../src/features/tuning/model.ts';
import { applied, section } from './uci-fixture.ts';

const firewall = { firewall: { section: 'cfg01', hardware: false } };

test('the defaults change nothing', () => {
  assert.deepEqual(changedSettings(defaults, firewall), []);
});

test('each change is named in its tier', () => {
  const f = { ...defaults, steering: 'rps' as const, gro: 'plain' as const, retries: '7', wifiAll: false };
  assert.deepEqual(changedSettings(f, firewall), [
    { tier: 'essentials', label: 'Packet steering' },
    { tier: 'expert', label: 'Wi-Fi threads on every CPU' },
    { tier: 'expert', label: 'GRO' },
    { tier: 'expert', label: 'Sends per frame' },
  ]);
});

test('what the port does now: the largest group is named for fraglist GRO too', () => {
  const port: GroPort = {
    dev: 'eth1',
    mode: 'fraglist',
    auto: 'fraglist',
    udp: false,
    max: 16384,
    whole: false,
    offload: true,
    now: { gro: true, list: true, udp: false, max: 16384 },
  };
  assert.equal(groNow(port), 'Fraglist GRO, UDP forwarding off, up to 16 KB');
  assert.equal(
    groNow({ ...port, now: { gro: true, list: false, udp: true, max: 65536 } }),
    'Plain GRO, UDP forwarding on, up to 64 KB',
  );
  // ethtool or ip didn't say
  assert.equal(groNow({ ...port, now: { gro: true, list: null, udp: null, max: null } }), 'GRO');
  assert.equal(groNow({ ...port, now: { gro: false, list: true, udp: false, max: 16384 } }), 'GRO off');
});

test('software offloading counts only where the firewall has a defaults section', () => {
  const f = { ...defaults, offload: false };
  assert.deepEqual(changedSettings(f, firewall), [{ tier: 'essentials', label: 'Software flow offloading' }]);
  assert.deepEqual(changedSettings(f, { firewall: undefined }), []);
});

test('a written AQL limit or total counts, even at the default figures', () => {
  assert.deepEqual(
    changedSettings({ ...defaults, aql: 'custom', aqlLow: '2500', aqlHigh: '5000', aqlTotal: 'own' }, firewall).map(
      (c) => c.label,
    ),
    ['Wi-Fi queue limit', 'Wi-Fi radio’s total'],
  );
});

test('LAN spreading stays off after saving and reloading until the default is restored', () => {
  const base = { network: [], sqm: [], firewall: [] };
  for (const milkflint of [[], [section('steering', 'steering', { lan_rps: '1' })]]) {
    const initial = tuningData({ ...base, milkflint });
    assert.equal(initial.form.lanRps, true);
    assert.deepEqual(toChanges(initial.form, initial), []);
    const changes = toChanges({ ...initial.form, lanRps: false }, initial);
    const saved = applied({ milkflint }, changes);
    assert.deepEqual(saved['milkflint'], [section('steering', 'steering', { lan_rps: '0' })]);
    const off = tuningData({ ...base, milkflint: saved['milkflint'] });
    assert.equal(off.form.lanRps, false);
    assert.deepEqual(toChanges({ ...off.form, wifiAll: false }, off), [
      { op: 'set', config: 'milkflint', section: 'steering', values: { wifi_all: '0' } },
    ]);
    assert.deepEqual(applied(saved, toChanges(defaults, off))['milkflint'], []);
  }
});

test('the CPU settings are named in the expert tier, in the page’s order', () => {
  const f = { ...defaults, lanRps: false, pdmaStag: true, rxDimPerRing: true, qdmaTxDim: true, rxDelay: '20' };
  assert.deepEqual(changedSettings(f, firewall), [
    { tier: 'expert', label: 'Spread what the LAN ports receive' },
    { tier: 'expert', label: 'Let RSS spread what the LAN ports receive' },
    { tier: 'expert', label: 'Receive interrupt delay' },
    { tier: 'expert', label: 'Each receive ring picks its own interrupt delay' },
    { tier: 'expert', label: 'Send-complete interrupts follow sending’s own moderation' },
  ]);
});

test('one-pass LAN grouping stays hidden and untouched when saving or restoring steering settings', () => {
  const milkflint = [section('steering', 'steering', { dsa_gro: '1' })];
  const base = { network: [], sqm: [], firewall: [] };
  const data = tuningData({ ...base, milkflint });
  assert.deepEqual(changedSettings(data.form, data), []);
  const changes = toChanges({ ...data.form, pdmaStag: true }, data);
  assert.deepEqual(changes, [{ op: 'set', config: 'milkflint', section: 'steering', values: { pdma_stag: '1' } }]);
  const saved = applied({ milkflint }, changes);
  assert.ok(saved['milkflint']);
  const on = tuningData({ ...base, milkflint: saved['milkflint'] });
  assert.equal(on.form.pdmaStag, true);
  assert.deepEqual(toChanges(on.form, on), []);
  assert.deepEqual(applied(saved, toChanges(defaults, on))['milkflint'], milkflint);
});

test('the forwarding settings a first boot turns on outlast a save and Restore defaults', () => {
  // uci-defaults.sh writes them once: a section dropped here would turn them off for good.
  // indexed_tokens=1 is what an earlier first boot wrote. The driver's default is on now,
  // so the page reads it as the default and leaves it alone.
  const milkflint = [
    section('steering', 'steering', { defer_udp: '1', wifi_fdb: '1', cached_xmit: '1', upload_hash: '1' }),
    section('wifi', 'wifi', { tx_segments: '1', indexed_tokens: '1' }),
    section('gro', 'gro', { udp_fraglist: '1' }),
  ];
  const base = { network: [], sqm: [], firewall: [] };
  const data = tuningData({ ...base, milkflint });
  assert.deepEqual(changedSettings(data.form, data), []);
  assert.deepEqual(toChanges(data.form, data), []);
  const changed = { ...data.form, wifiAll: false, retries: '7', gro: 'plain' as const, groMax: '8192' };
  const saved = applied({ milkflint }, toChanges(changed, data))['milkflint'];
  assert.deepEqual(saved, [
    { ...milkflint[0], wifi_all: '0' },
    { ...milkflint[1], retries: '7' },
    { ...milkflint[2], mode: 'plain', max_size: '8192' },
  ]);
  const on = tuningData({ ...base, milkflint: saved });
  assert.deepEqual(applied({ milkflint: saved }, toChanges(defaults, on))['milkflint'], milkflint);
});
