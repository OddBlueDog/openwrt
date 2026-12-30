// The two Wi-Fi pages share one form per band: Networks & radios writes the
// band's network and radio, the Wi-Fi driver page its driver settings, and
// neither writes the other's. Before a save, each says which band's devices
// will drop (and this browser's device with them, if it's on that band).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { airtimeBandDefaults } from '../src/features/wifi/airtime.ts';
import { MURU_DEFAULTS } from '../src/features/wifi/muru.ts';
import {
  driverChanged,
  driverChanges,
  driverImpacts,
  driverRadarSeconds,
  driverSection,
  impactLines,
  keepsRadarChecks,
  NETWORK_FIELDS,
  NETWORK_RELOAD_FIELDS,
  networkChanged,
  networkChanges,
  networkImpacts,
  networkRadarSeconds,
  networkRestart,
  RADIO_RESTART_FIELDS,
  type RadioForm,
  radarNote,
  validateDriver,
  networkErrors,
  cipherAfter,
} from '../src/features/wifi/model.ts';
import { driverFormSchema } from '@/features/wifi-driver/model';
import { twtOf } from '../src/features/wifi/twt.ts';
import type { Change } from '../src/lib/api/uci.ts';

function band(radio: string, b: string, more: Partial<RadioForm> = {}): RadioForm {
  return {
    radio,
    band: b,
    enabled: true,
    channel: b === '2g' ? 'auto' : '36',
    modePrefix: 'HE',
    width: b === '2g' ? '20' : '80',
    requireMode: '',
    force40: false,
    txpower: '',
    allowDfs: true,
    iface: `default_${radio}`,
    ssid: 'home',
    encryption: 'sae-mixed',
    cipher: '',
    key: 'correct horse',
    hidden: false,
    randomBssid: false,
    beamforming: true,
    muMimo: true,
    spr: { mode: 'auto', threshold: -72 },
    qosMap: '',
    twt: twtOf(undefined, () => undefined),
    holdBack: 'short',
    airtime: true,
    airtimeBands: { ...airtimeBandDefaults(b), auto: 'balanced' },
    multicastToUnicast: false,
    muru: { ...MURU_DEFAULTS },
    ...more,
  };
}

const two = (): RadioForm[] => [band('radio0', '2g'), band('radio1', '5g')];
/** 5 GHz's radar channels (52-64), how long each one's check takes, and the kernel's state of each */
const RADAR = [5260, 5280, 5300, 5320];
function radarOptions(state: string) {
  return {
    radio0: { dfs: [], cacMs: {}, dfsState: {} },
    radio1: { dfs: RADAR, cacMs: {}, dfsState: Object.fromEntries(RADAR.map((mhz) => [mhz, state])) },
  };
}
/** 5 GHz's radar channels not checked yet (after a boot, before the radio first starts on them) */
const options = radarOptions('usable');
/** 5 GHz's radar channels checked: the radio ran on them */
const checked = radarOptions('available');
/** the router's country follows ETSI's rules (GB): a check outlasts a restart */
const ETSI = true;

/** Every option a list of changes sets or unsets, as section.option */
function touched(changes: readonly Change[]): string[] {
  return changes.flatMap((c) =>
    c.op === 'set'
      ? Object.keys(c.values).map((o) => `${c.section}.${o}`)
      : c.op === 'unset'
        ? c.options.map((o) => `${c.section}.${o}`)
        : [],
  );
}

const DRIVER_OPTIONS = /he_spr_|he_mu_edca_|he_twt_responder|multicast_to_unicast|qos_map_set/;

test('saving an open network removes the saved key and never writes a password draft', () => {
  const before = band('radio0', '2g');
  const open = { ...before, encryption: 'none', key: 'draft' };
  assert.deepEqual(networkErrors(open), {});
  const changes = networkChanges(open, before);
  assert.deepEqual(
    changes.filter((change) => touched([change]).includes('default_radio0.key')),
    [{ op: 'unset', config: 'wireless', section: 'default_radio0', options: ['key'] }],
  );
});

test('a network save writes the band’s network and radio, never a driver option', () => {
  const [before] = two();
  assert.ok(before !== undefined);
  const after = {
    ...before,
    ssid: 'new',
    key: 'another password',
    channel: '6',
    hidden: true,
    randomBssid: true,
    beamforming: false,
    muMimo: false,
  };
  const options = touched(networkChanges(after, before));
  assert.ok(options.includes('radio0.channel'));
  assert.ok(options.includes('default_radio0.ssid'));
  assert.ok(options.includes('default_radio0.key'));
  assert.ok(options.includes('default_radio0.macaddr'));
  assert.ok(options.includes('radio0.mu_beamformee'));
  assert.deepEqual(
    options.filter((o) => DRIVER_OPTIONS.test(o)),
    [],
  );
});

test('a driver save writes only what changed of the driver’s options', () => {
  const [, before] = two();
  assert.ok(before !== undefined);
  const after: RadioForm = {
    ...before,
    spr: { mode: 'devices', threshold: -67 },
    holdBack: 'openwrt',
    twt: { ...before.twt, on: false },
    multicastToUnicast: true,
    qosMap: '0,0,2,16,1,1,255,255,18,22,24,38,40,40,44,46,48,56',
  };
  const options = touched(driverChanges(after, before));
  assert.deepEqual(options.sort(), [
    'default_radio1.multicast_to_unicast',
    'default_radio1.qos_map_set',
    'radio1.he_mu_edca_ac_be_timer',
    'radio1.he_mu_edca_ac_bk_timer',
    'radio1.he_mu_edca_ac_vi_timer',
    'radio1.he_mu_edca_ac_vo_timer',
    'radio1.he_spr_non_srg_obss_pd_max_offset',
    'radio1.he_spr_sr_control',
    'radio1.he_twt_responder',
  ]);
  // nothing of the network: its name, password, channel and on/off stay as LuCI or the other page left them
  assert.deepEqual(touched(driverChanges(before, before)), []);
});

test('each page sees only its own edits as unsaved', () => {
  const [before] = two();
  assert.ok(before !== undefined);
  assert.equal(networkChanged({ ...before, airtime: false, twt: { ...before.twt, maxIntervalMs: 1000 } }, before), false);
  assert.equal(driverChanged({ ...before, airtime: false }, before), true);
  assert.equal(driverChanged({ ...before, key: 'another password' }, before), false);
  assert.equal(networkChanged({ ...before, key: 'another password' }, before), true);
});

test('validation is split the same way', () => {
  const f = band('radio0', '2g', { key: 'short', airtimeBands: { ...airtimeBandDefaults('2g'), full: 'x', auto: 'manual' } });
  assert.deepEqual(Object.keys(networkErrors(f)), ['key']);
  assert.ok(Object.keys(validateDriver(f)).includes('full'));
  // with the policy off its settings aren't saved, so they can't block a save
  assert.deepEqual(validateDriver({ ...f, airtime: false }), {});
});

test('the driver’s own options for every band go to milkflint.wifi', () => {
  const forms = two().map((f) => ({
    ...f,
    spr: { mode: 'off' as const, threshold: -72 },
    airtime: false,
    muru: f.band === '5g' ? { mimoDl: false, ofdmaDl: true, mimoUl: true, ofdmaUl: false } : f.muru,
  }));
  const section = driverSection(forms);
  assert.equal(section['spr_2g'], 'off');
  assert.equal(section['spr_5g'], 'off');
  assert.equal(section['airtime_5g'], undefined);
  assert.equal(section['muru_5g_mimo_dl'], '0');
  assert.equal(section['muru_5g_ofdma_dl'], undefined);
  assert.equal(section['muru_5g_mimo_ul'], '1');
  assert.equal(section['muru_5g_ofdma_ul'], undefined);
  assert.ok('twt_5g_max_interval' in section);
});

test('a new password: that band’s devices must join again, this one too if it’s there', () => {
  const saved = two();
  const forms = saved.map((f) => (f.band === '5g' ? { ...f, key: 'another password' } : f));
  const impacts = networkImpacts(forms, saved, false, options, ETSI);
  assert.deepEqual(impacts, [{ band: '5g', kind: 'rejoin', changed: ['password'], radarS: 0 }]);
  assert.deepEqual(impactLines(impacts), [
    'Devices on 5 GHz disconnect and must join again with the new password, this one too if it’s connected there.',
  ]);
});

test('a new name and password on both bands are said once for both', () => {
  const saved = two();
  const forms = saved.map((f) => ({ ...f, ssid: 'other', key: 'another password' }));
  assert.deepEqual(impactLines(networkImpacts(forms, saved, false, options, ETSI)), [
    'Devices on 2.4 GHz and 5 GHz disconnect and must join again with the new name and password, this one too if it’s connected to one of them.',
  ]);
  // on Auto with radar channels allowed and none checked yet, 5 GHz's radio is
  // in its radar check: hostapd restarts it for the reload, and only it waits
  const auto = saved.map((f) => (f.band === '5g' ? { ...f, channel: 'auto' } : f));
  assert.deepEqual(
    impactLines(
      networkImpacts(
        auto.map((f) => ({ ...f, ssid: 'other' })),
        auto,
        false,
        options,
        ETSI,
      ),
    ),
    [
      'Devices on 2.4 GHz and 5 GHz disconnect and must join again with the new name, this one too if it’s connected to one of them. 5 GHz then stays off for about a minute while the router listens for radar.',
    ],
  );
  // the radio running on checked channels: the network reloads on air, no radar check
  assert.deepEqual(
    impactLines(
      networkImpacts(
        auto.map((f) => ({ ...f, ssid: 'other' })),
        auto,
        false,
        checked,
        ETSI,
      ),
    ),
    [
      'Devices on 2.4 GHz and 5 GHz disconnect and must join again with the new name, this one too if it’s connected to one of them.',
    ],
  );
});

test('a radio change restarts its band, with the radar check a radar channel needs', () => {
  const saved = two();
  const forms = saved.map((f) => (f.band === '5g' ? { ...f, channel: '52' } : f));
  const impacts = networkImpacts(forms, saved, false, options, ETSI);
  assert.deepEqual(impacts, [{ band: '5g', kind: 'restart', changed: [], radarS: 60 }]);
  assert.deepEqual(impactLines(impacts), [
    'Saving restarts 5 GHz: devices on it drop and reconnect by themselves, this one too if it’s connected there. 5 GHz then stays off for about a minute while the router listens for radar.',
  ]);
  assert.match(radarNote(60) ?? '', /about a minute/);
  assert.equal(radarNote(0), undefined);
});

test('a new country restarts every band that is on; a band that was off drops nobody', () => {
  const saved = [band('radio0', '2g'), band('radio1', '5g', { enabled: false })];
  const impacts = networkImpacts(saved, saved, true, options, ETSI);
  assert.deepEqual(
    impacts.map((i) => [i.band, i.kind]),
    [['2g', 'restart']],
  );
  // turning a band on drops nobody either
  const on = saved.map((f) => ({ ...f, enabled: true }));
  assert.deepEqual(networkImpacts(on, saved, false, options, ETSI), []);
});

test('turning a band off, or every band', () => {
  const saved = two();
  const off5 = saved.map((f) => (f.band === '5g' ? { ...f, enabled: false } : f));
  assert.deepEqual(impactLines(networkImpacts(off5, saved, false, options, ETSI)), [
    '5 GHz turns off: its devices lose Wi-Fi, this one too if it’s connected there.',
  ]);
  const allOff = saved.map((f) => ({ ...f, enabled: false }));
  assert.deepEqual(impactLines(networkImpacts(allOff, saved, false, options, ETSI), true), [
    'Wi-Fi turns off on every band: devices on it lose their connection, this one too if it’s on Wi-Fi. A cable still reaches the router.',
  ]);
});

test('a driver save restarts only bands whose wireless config it changes', () => {
  const saved = two();
  // the driver's own spatial reuse mode, live MURU flags and airtime policy apply at once, without a restart
  const atOnce = saved.map((f) => ({
    ...f,
    spr: { mode: 'off' as const, threshold: -72 },
    airtime: false,
    muru: { mimoDl: false, ofdmaDl: false, mimoUl: false, ofdmaUl: false },
  }));
  assert.deepEqual(driverImpacts(atOnce, saved, options, ETSI), []);
  const restart = saved.map((f) => (f.band === '2g' ? { ...f, holdBack: 'openwrt' as const } : f));
  assert.deepEqual(driverImpacts(restart, saved, options, ETSI), [{ band: '2g', kind: 'restart', changed: [], radarS: 0 }]);
});

test('every Networks & radios field restarts the radio, reloads the network or neither (txpower)', () => {
  const sorted = (a: readonly string[]): string[] => [...a].sort();
  assert.deepEqual(sorted([...RADIO_RESTART_FIELDS, ...NETWORK_RELOAD_FIELDS, 'txpower']), sorted(NETWORK_FIELDS));
});

test('a new transmit power drops nobody and needs no radar check', () => {
  const saved = two().map((f) => (f.band === '5g' ? { ...f, channel: '52' } : f));
  const forms = saved.map((f) => ({ ...f, txpower: '20' }));
  assert.ok(forms.every((f, i) => networkChanged(f, saved[i])));
  assert.deepEqual(networkImpacts(forms, saved, false, options, ETSI), []);
  assert.equal(networkRadarSeconds(forms, saved, false, options, ETSI), 0);
});

test('a hidden name reloads the network on air: its devices reconnect, the radio stays on', () => {
  const saved = two().map((f) => (f.band === '5g' ? { ...f, channel: '52' } : f));
  const forms = saved.map((f) => (f.band === '5g' ? { ...f, hidden: true } : f));
  assert.deepEqual(networkImpacts(forms, saved, false, checked, ETSI), [
    { band: '5g', kind: 'reconnect', changed: [], radarS: 0 },
  ]);
  assert.deepEqual(impactLines(networkImpacts(forms, saved, false, checked, ETSI)), [
    'Devices on 5 GHz drop and reconnect by themselves, this one too if it’s connected there.',
  ]);
  // not under ETSI either: the radio doesn't stop, so its check holds
  assert.equal(networkRadarSeconds(forms, saved, false, checked, !ETSI), 0);
});

test('a radio restart on checked channels skips the radar check under ETSI rules only', () => {
  // 52-64 at 80 MHz: every channel of the block is a radar channel
  const saved = two().map((f) => (f.band === '5g' ? { ...f, channel: '52' } : f));
  const forms = saved.map((f) => (f.band === '5g' ? { ...f, requireMode: 'ac' } : f));
  assert.deepEqual(networkImpacts(forms, saved, false, checked, ETSI), [{ band: '5g', kind: 'restart', changed: [], radarS: 0 }]);
  assert.equal(networkRadarSeconds(forms, saved, false, checked, ETSI), 0);
  // elsewhere the kernel drops the check 2 s after the radio stops
  assert.equal(networkRadarSeconds(forms, saved, false, checked, !ETSI), 60);
  // not checked yet: the check runs
  assert.equal(networkRadarSeconds(forms, saved, false, options, ETSI), 60);
  // one channel of the block checked and another not: the check runs
  const partly = { ...checked, radio1: { ...checked.radio1, dfsState: { ...checked.radio1.dfsState, 5320: 'usable' } } };
  assert.equal(networkRadarSeconds(forms, saved, false, partly, ETSI), 60);
  // a channel with no state reported: the check is assumed
  const unknown = { ...checked, radio1: { ...checked.radio1, dfsState: {} } };
  assert.equal(networkRadarSeconds(forms, saved, false, unknown, ETSI), 60);
});

test('a move to channels not checked yet waits for their check; a band that has none needs none', () => {
  const saved = two();
  // 36-48 has no radar channel; 52-64 was checked, 100-112 never was
  const opts = {
    ...checked,
    radio1: {
      dfs: [...RADAR, 5500, 5520, 5540, 5560],
      cacMs: {},
      dfsState: { ...checked.radio1.dfsState, 5500: 'usable', 5520: 'usable', 5540: 'usable', 5560: 'usable' },
    },
  };
  const to = (channel: string): RadioForm[] => saved.map((f) => (f.band === '5g' ? { ...f, channel } : f));
  assert.equal(networkRadarSeconds(to('40'), saved, false, opts, ETSI), 0);
  assert.equal(networkRadarSeconds(to('56'), saved, false, opts, ETSI), 0);
  assert.equal(networkRadarSeconds(to('100'), saved, false, opts, ETSI), 60);
});

test('a new country, or a band turned on, waits as its channels need', () => {
  const saved = two().map((f) => (f.band === '5g' ? { ...f, channel: '52' } : f));
  // a new country re-applies the rules: the check runs, checked or not
  assert.equal(networkRadarSeconds(saved, saved, true, checked, ETSI), 60);
  // turned on: its devices are none to drop, but on channels not checked it waits
  const off = saved.map((f) => (f.band === '5g' ? { ...f, enabled: false } : f));
  const on = off.map((f) => ({ ...f, enabled: true }));
  assert.deepEqual(networkImpacts(on, off, false, options, ETSI), []);
  assert.equal(networkRadarSeconds(on, off, false, options, ETSI), 60);
  assert.equal(networkRadarSeconds(on, off, false, checked, ETSI), 0);
});

test('a driver save restarts the radio for radio options and reloads the network for its own', () => {
  const saved = two().map((f) => (f.band === '5g' ? { ...f, channel: '52' } : f));
  // the MU EDCA hold-back is in the radio's part: a restart, checked channels kept under ETSI
  const holdBack = saved.map((f) => (f.band === '5g' ? { ...f, holdBack: 'openwrt' as const } : f));
  assert.deepEqual(driverImpacts(holdBack, saved, checked, ETSI), [{ band: '5g', kind: 'restart', changed: [], radarS: 0 }]);
  assert.equal(driverRadarSeconds(holdBack, saved, checked, !ETSI), 60);
  assert.equal(driverRadarSeconds(holdBack, saved, options, ETSI), 60);
  // the QoS map is the network's: it reloads on air
  const qos = saved.map((f) => (f.band === '5g' ? { ...f, qosMap: '0,7,8,15,16,23,24,31,32,39,40,47,48,55,56,63' } : f));
  assert.deepEqual(driverImpacts(qos, saved, checked, !ETSI), [{ band: '5g', kind: 'reconnect', changed: [], radarS: 0 }]);
  assert.equal(driverRadarSeconds(qos, saved, checked, !ETSI), 0);
});

test('only ETSI rules keep a check through a restart', () => {
  assert.equal(keepsRadarChecks('ETSI'), true);
  for (const region of ['FCC', 'JP', 'unset', '', undefined]) assert.equal(keepsRadarChecks(region), false);
});

test('2.4 GHz’s Stay at 40 MHz writes noscan, which restarts the radio; off removes it', () => {
  const [before] = two();
  assert.ok(before !== undefined);
  const forty = { ...before, width: '40' };
  const on = { ...forty, force40: true };
  assert.deepEqual(
    networkChanges(on, forty).filter((c) => touched([c]).includes('radio0.noscan')),
    [{ op: 'set', config: 'wireless', section: 'radio0', values: { noscan: '1' } }],
  );
  assert.deepEqual(
    networkChanges(forty, on).filter((c) => touched([c]).includes('radio0.noscan')),
    [{ op: 'unset', config: 'wireless', section: 'radio0', options: ['noscan'] }],
  );
  assert.ok(!touched(networkChanges({ ...forty, ssid: 'other' }, forty)).includes('radio0.noscan'));
  assert.equal(networkRestart(on, forty), 'radio');
});

test('another security mode keeps the cipher it can use, and CCMP alone with extra passwords', () => {
  assert.equal(cipherAfter('gcmp256', 'sae', false), 'gcmp256');
  assert.equal(cipherAfter('tkip+ccmp', 'psk2', false), '');
  assert.equal(cipherAfter('gcmp256', 'psk2', true), '');
  // CCMP as LuCI may have spelt it
  for (const cipher of ['ccmp', 'aes', '']) assert.equal(cipherAfter(cipher, 'psk2', true), cipher);
});

test('a band whose name has extra passwords stays on WPA2, with a password of its own', () => {
  const f = band('radio0', '2g', { encryption: 'psk2', cipher: 'ccmp', key: 'main password', extraKeys: ['camera password'] });
  assert.deepEqual(networkErrors(f), {});
  assert.deepEqual(Object.keys(networkErrors({ ...f, encryption: 'sae-mixed', cipher: '' })), ['encryption']);
  assert.deepEqual(Object.keys(networkErrors({ ...f, cipher: 'gcmp' })), ['encryption']);
  assert.deepEqual(Object.keys(networkErrors({ ...f, key: 'camera password' })), ['key']);
  // without extra passwords any security goes
  assert.deepEqual(networkErrors({ ...f, encryption: 'sae', cipher: '', extraKeys: [] }), {});
  // a raw key is one hostapd forgets when it reads the passwords again
  const raw = { ...f, key: '0123456789abcdef'.repeat(4) };
  assert.match(networkErrors(raw).key ?? '', /64-digit/);
  assert.deepEqual(networkErrors({ ...raw, extraKeys: [] }), {});
});

test('the driver form puts errors on the right radio and ignores a disabled policy', () => {
  const bad = band('radio1', '5g', { airtimeBands: { ...airtimeBandDefaults('5g'), auto: 'manual', full: 'bad' } });
  const good = band('radio0', '2g', { key: 'wrong' });
  const result = driverFormSchema.safeParse({ radios: [good, bad] });
  assert.ok(!result.success);
  assert.deepEqual(
    result.error.issues.map((i) => i.path),
    [['radios', 1, 'full']],
  );
  assert.ok(driverFormSchema.safeParse({ radios: [good, { ...bad, airtime: false }] }).success);
});
