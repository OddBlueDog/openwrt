// A network's Wi-Fi standard (src/features/wifi/net-standard.ts): hostapd's
// per-network disable_11ax/disable_11ac lines, read and written beside other
// raw lines, and the radio's require_mode that would leave no device able
// to join one; and 2.4 GHz's Stay at 40 MHz (noscan) on Networks & radios.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { onBand, standardBlocked, standardOf, withStandard } from '../src/features/wifi/net-standard.ts';

test('the standard read from a network’s raw hostapd lines, as hostapd reads them', () => {
  assert.equal(standardOf([]), 'ax');
  assert.equal(standardOf(['disable_11ax=1']), 'ac');
  assert.equal(standardOf(['disable_11ax=1', 'disable_11ac=1']), 'n');
  assert.equal(standardOf(['disable_11ac=1']), 'n');
  assert.equal(standardOf(['disable_11ax=0']), 'ax');
  assert.equal(standardOf([' disable_11ax = 1']), 'ac');
  assert.equal(standardOf(['ap_max_inactivity=600']), 'ax');
});

test('written beside the other raw lines, in their order; Wi-Fi 6 removes only its own', () => {
  const raw = ['ap_max_inactivity=600', 'disable_11ax=1', 'bss_transition=1'];
  assert.deepEqual(withStandard(raw, 'n'), ['ap_max_inactivity=600', 'bss_transition=1', 'disable_11ax=1', 'disable_11ac=1']);
  assert.deepEqual(withStandard(raw, 'ax'), ['ap_max_inactivity=600', 'bss_transition=1']);
  assert.deepEqual(withStandard([], 'ac'), ['disable_11ax=1']);
  assert.deepEqual(withStandard(['disable_11be=1'], 'ax'), []);
});

test('a radio’s require_mode blocks a network below it: Wi-Fi 5 is Wi-Fi 4 on 2.4 GHz', () => {
  assert.equal(onBand('ac', '2g'), 'n');
  assert.equal(onBand('ac', '5g'), 'ac');
  assert.equal(standardBlocked('n', '5g', undefined), undefined);
  assert.equal(standardBlocked('n', '5g', ''), undefined);
  assert.equal(standardBlocked('n', '5g', 'n'), undefined);
  assert.equal(standardBlocked('ac', '5g', 'ac'), undefined);
  assert.match(standardBlocked('n', '5g', 'ac') ?? '', /Only Wi-Fi 5 and newer devices may join 5 GHz/);
  assert.match(standardBlocked('ac', '5g', 'ax') ?? '', /a Wi-Fi 5 network/);
  assert.match(standardBlocked('ac', '2g', 'ax') ?? '', /a Wi-Fi 4 network/);
  assert.equal(standardBlocked('ax', '2g', 'ax'), undefined);
});
