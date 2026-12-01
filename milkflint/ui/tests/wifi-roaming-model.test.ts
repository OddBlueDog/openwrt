import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  bandLabel,
  enabledStandards,
  encryptionSupportsFt,
  formatFreq,
  listApIfaces,
  moreSettingsSummary,
  roamingFormSchema,
  toChanges,
  toForm,
} from '@/features/wifi-roaming/model';
import type { Section } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';

const sec = (type: string, name: string, opts: Record<string, string | string[]> = {}): Section => ({
  '.type': type,
  '.name': name,
  ...opts,
});

const sampleWireless = (): Section[] => [
  sec('wifi-device', 'radio0', { band: '2g' }),
  sec('wifi-device', 'radio1', { band: '5g' }),
  sec('wifi-iface', 'default_radio0', { device: 'radio0', mode: 'ap', network: 'lan', ssid: 'Home', encryption: 'psk2' }),
  sec('wifi-iface', 'default_radio1', {
    device: 'radio1',
    mode: 'ap',
    network: 'lan',
    ssid: 'Home',
    encryption: 'sae-mixed',
  }),
  sec('wifi-iface', 'open_iot', { device: 'radio0', mode: 'ap', network: 'lan', ssid: 'OpenIoT', encryption: 'none' }),
  sec('wifi-iface', 'guest_2g', { device: 'radio0', mode: 'ap', network: 'guest', ssid: 'Guest', encryption: 'psk2' }),
  sec('wifi-iface', 'mesh0', { device: 'radio1', mode: 'mesh', network: 'lan', mesh_id: 'mesh' }),
];

test('encryptionSupportsFt rejects open and OWE modes and accepts keyed modes', () => {
  assert.equal(encryptionSupportsFt('psk2'), true);
  assert.equal(encryptionSupportsFt('psk2+ccmp'), true);
  assert.equal(encryptionSupportsFt('sae-mixed'), true);
  assert.equal(encryptionSupportsFt('sae'), true);
  assert.equal(encryptionSupportsFt('none'), false);
  assert.equal(encryptionSupportsFt('owe'), false);
  assert.equal(encryptionSupportsFt('OWE+ccmp'), false);
  assert.equal(encryptionSupportsFt(''), false);
});

test('listApIfaces excludes guest and non-AP interfaces and attaches radio band', () => {
  const aps = listApIfaces(sampleWireless());
  assert.deepEqual(
    aps.map((a) => ({ name: a.name, band: a.band, supportsFt: a.supportsFt })),
    [
      { name: 'default_radio0', band: '2g', supportsFt: true },
      { name: 'default_radio1', band: '5g', supportsFt: true },
      { name: 'open_iot', band: '2g', supportsFt: false },
    ],
  );
  assert.equal(bandLabel('2g'), '2.4 GHz');
  assert.equal(bandLabel('5g'), '5 GHz');
  assert.equal(bandLabel('6g'), '6 GHz');
});

test('toForm defaults off, reads usteer.@usteer[-1].enabled, and migrates legacy disabled', () => {
  const wireless = sampleWireless();
  const base = toForm(wireless, [sec('usteer', 'cfg0', { enabled: '0' })]);
  assert.equal(base.ieee80211r, false);
  assert.equal(base.ieee80211k, false);
  assert.equal(base.bssTransition, false);
  assert.equal(base.ftOverDs, false);
  assert.equal(base.mobilityDomain, '4f57');
  assert.equal(base.usteer, false);
  assert.equal(base.applyAll, true);

  // Upstream init script reads the last usteer section (@usteer[-1]).
  const multiUsteer = toForm(wireless, [sec('usteer', 'first', { enabled: '0' }), sec('usteer', 'last', { enabled: '1' })]);
  assert.equal(multiUsteer.usteer, true);

  // Legacy MilkFlint4 configs used disabled='1' instead of enabled='0'.
  assert.equal(toForm(wireless, [sec('usteer', 'legacy', { disabled: '1' })]).usteer, false);
  assert.equal(toForm(wireless, [sec('usteer', 'legacy', { disabled: '0' })]).usteer, true);

  // Samples a key-protected AP before an open AP so 802.11r isn't masked.
  const openFirst: Section[] = [
    sec('wifi-device', 'radio0', { band: '2g' }),
    sec('wifi-iface', 'open_first', { device: 'radio0', mode: 'ap', ssid: 'Open', encryption: 'none', ieee80211r: '0' }),
    sec('wifi-iface', 'wpa_second', {
      device: 'radio0',
      mode: 'ap',
      ssid: 'Home',
      encryption: 'psk2',
      ieee80211r: '1',
      mobility_domain: 'CAFE',
      ft_over_ds: '1',
      ieee80211k: '1',
      bss_transition: '1',
    }),
  ];
  const sampled = toForm(openFirst, []);
  assert.equal(sampled.ieee80211r, true);
  assert.equal(sampled.mobilityDomain, 'cafe');
  assert.equal(sampled.ftOverDs, true);
  assert.equal(sampled.ieee80211k, true);
  assert.equal(sampled.bssTransition, true);
});

test('toChanges skips 802.11r on open/OWE APs, clears matching nasid, and writes usteer.enabled', () => {
  const wireless: Section[] = [
    sec('wifi-device', 'radio0', { band: '2g' }),
    sec('wifi-iface', 'default_radio0', {
      device: 'radio0',
      mode: 'ap',
      network: 'lan',
      ssid: 'Home',
      encryption: 'psk2',
      nasid: 'abcd',
    }),
    sec('wifi-iface', 'open_iot', {
      device: 'radio0',
      mode: 'ap',
      network: 'lan',
      ssid: 'OpenIoT',
      encryption: 'none',
    }),
  ];
  const usteer = [sec('usteer', 'cfg0', { disabled: '1' })];
  const form = {
    ...toForm(wireless, usteer),
    ieee80211r: true,
    mobilityDomain: 'ABCD',
    ftOverDs: false,
    ieee80211k: true,
    bssTransition: true,
    usteer: true,
  };

  const changes = toChanges(form, wireless, usteer);

  assert.deepEqual(
    changes.find((c) => c.op === 'set' && c.config === 'wireless' && c.section === 'default_radio0'),
    {
      op: 'set',
      config: 'wireless',
      section: 'default_radio0',
      values: {
        ieee80211r: '1',
        mobility_domain: 'abcd',
        ft_over_ds: '0',
        ieee80211k: '1',
        bss_transition: '1',
      },
    },
  );
  // Shared mobility-domain nasid is removed so hostapd keeps unique per-AP NAS IDs.
  assert.deepEqual(
    changes.find((c) => c.op === 'unset' && c.config === 'wireless' && c.section === 'default_radio0'),
    { op: 'unset', config: 'wireless', section: 'default_radio0', options: ['nasid'] },
  );
  // Open AP gets 11k/11v but NOT ieee80211r='1'.
  assert.deepEqual(
    changes.find((c) => c.op === 'set' && c.config === 'wireless' && c.section === 'open_iot'),
    {
      op: 'set',
      config: 'wireless',
      section: 'open_iot',
      values: { ieee80211r: '0', ieee80211k: '1', bss_transition: '1' },
    },
  );
  // usteer writes enabled='1' and cleans up legacy disabled option.
  assert.deepEqual(
    changes.find((c) => c.op === 'set' && c.config === 'usteer'),
    { op: 'set', config: 'usteer', section: 'cfg0', values: { enabled: '1' } },
  );
  assert.deepEqual(
    changes.find((c) => c.op === 'unset' && c.config === 'usteer'),
    { op: 'unset', config: 'usteer', section: 'cfg0', options: ['disabled'] },
  );
});

test('toChanges turns roaming off on deselected APs and produces empty diff when unchanged', () => {
  const wireless: Section[] = [
    sec('wifi-device', 'radio0', { band: '2g' }),
    sec('wifi-device', 'radio1', { band: '5g' }),
    sec('wifi-iface', 'ap_2g', {
      device: 'radio0',
      mode: 'ap',
      ssid: 'Home',
      encryption: 'psk2',
      ieee80211r: '1',
      mobility_domain: '4f57',
      ft_over_ds: '0',
      ieee80211k: '1',
      bss_transition: '1',
    }),
    sec('wifi-iface', 'ap_5g', {
      device: 'radio1',
      mode: 'ap',
      ssid: 'Home',
      encryption: 'psk2',
      ieee80211r: '1',
      mobility_domain: '4f57',
      ft_over_ds: '0',
      ieee80211k: '1',
      bss_transition: '1',
    }),
  ];
  const usteer = [sec('usteer', 'usteer', { enabled: '0' })];
  const milkflint = [sec('roaming', 'roaming', { apply_all: '1' })];

  const unchanged = toForm(wireless, usteer, milkflint);
  assert.deepEqual(toChanges(unchanged, wireless, usteer, milkflint), []);

  // Narrow selection to only ap_5g -> ap_2g has roaming turned off and milkflint.roaming saves iface list.
  const narrowed = { ...unchanged, applyAll: false, selected: ['ap_5g'] };
  const changes = toChanges(narrowed, wireless, usteer, milkflint);
  assert.deepEqual(
    changes.find((c) => c.op === 'set' && c.config === 'wireless' && c.section === 'ap_2g'),
    { op: 'set', config: 'wireless', section: 'ap_2g', values: { ieee80211r: '0', ieee80211k: '0', bss_transition: '0' } },
  );
  assert.deepEqual(
    changes.find((c) => c.op === 'set' && c.config === 'milkflint'),
    { op: 'set', config: 'milkflint', section: 'roaming', values: { apply_all: '0', iface: ['ap_5g'] } },
  );
});

test('toChanges never turns 802.11v on without the full wpad (its hostapd would refuse the AP)', () => {
  const wireless = sampleWireless();
  const form = { ...toForm(wireless, []), ieee80211r: true, ieee80211k: true, bssTransition: true };
  const basic = toChanges(form, wireless, [], [], false);
  const sets = basic.filter((c) => c.op === 'set' && c.config === 'wireless');
  assert.ok(sets.length > 0);
  for (const c of sets) {
    if (c.op !== 'set') continue;
    assert.notEqual(c.values['bss_transition'], '1', `${c.section}: ${JSON.stringify(c.values)}`);
    assert.equal(c.values['ieee80211k'], '1');
  }
  // one that has it on already is turned off
  const had = [
    ...wireless.filter((s) => s['.name'] !== 'default_radio1'),
    sec('wifi-iface', 'default_radio1', {
      device: 'radio1',
      mode: 'ap',
      network: 'lan',
      ssid: 'Home',
      encryption: 'sae-mixed',
      bss_transition: '1',
    }),
  ];
  const off = toChanges(form, had, [], [], false).find((c) => c.op === 'set' && c.section === 'default_radio1');
  assert.equal(off?.op === 'set' ? off.values['bss_transition'] : undefined, '0');
  // the full wpad: on
  const full = toChanges(form, wireless, [], []).find((c) => c.op === 'set' && c.section === 'default_radio1');
  assert.equal(full?.op === 'set' ? full.values['bss_transition'] : undefined, '1');
});

test('roamingFormSchema validates mobilityDomain and network selection', () => {
  const base = toForm(sampleWireless(), []);
  assert.deepEqual(formErrors(roamingFormSchema, base), {});
  assert.deepEqual(formErrors(roamingFormSchema, { ...base, ieee80211r: true, mobilityDomain: '4F57' }), {});
  assert.notEqual(
    formErrors(roamingFormSchema, { ...base, ieee80211r: true, mobilityDomain: 'zz99' })['mobilityDomain'],
    undefined,
  );
  // Invalid mobilityDomain does not block saving when 802.11r is off.
  assert.equal(formErrors(roamingFormSchema, { ...base, ieee80211r: false, mobilityDomain: '' })['mobilityDomain'], undefined);
  assert.notEqual(
    formErrors(roamingFormSchema, { ...base, applyAll: false, selected: [], ieee80211k: true })['applyAll'],
    undefined,
  );
});

test('helpers format standards, summary and frequencies', () => {
  assert.deepEqual(enabledStandards({ ieee80211r: true, ieee80211k: false, bssTransition: true }), ['802.11r', '802.11v']);
  assert.equal(
    moreSettingsSummary({ ...toForm([], []), ieee80211r: true, ftOverDs: true, applyAll: false, selected: ['a'] }, 2),
    'FT over LAN · 1 of 2 networks',
  );
  assert.equal(moreSettingsSummary(toForm([], []), 2), 'Over the air · All home networks');
  assert.equal(formatFreq(5180), '5 GHz (5180 MHz)');
  assert.equal(formatFreq(2437), '2.4 GHz (2437 MHz)');
  assert.equal(formatFreq(6115), '6 GHz (6115 MHz)');
  assert.equal(formatFreq(null), '—');
});
