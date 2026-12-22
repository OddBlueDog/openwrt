// The Wi-Fi country on Networks & radios: OpenWrt keeps one on each radio,
// the page shows and saves one for all. What the page shows when the radios
// don't all have the same one (LuCI sets each radio's apart, a radio added
// since has none) mustn't pass for the router's setting, and mustn't be one
// that saving would put over a country chosen on purpose.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { countryHere, needsCountry, type RadioForm, radiosCountry } from '../src/features/wifi/model.ts';

const r = (band: string, code: string) => ({ band, code });

test('every radio with the same country: that country, nothing to fill in', () => {
  assert.deepEqual(radiosCountry([r('2g', 'DE'), r('5g', 'DE')]), { country: 'DE', fill: '', mixed: [] });
  assert.deepEqual(radiosCountry([r('2g', 'de'), r('5g', 'DE')]).country, 'DE');
});

test('no radio with a country (a fresh install): unset, and none made up', () => {
  const none = { country: '', fill: '', mixed: [] };
  assert.deepEqual(radiosCountry([r('2g', ''), r('5g', '')]), none);
  assert.deepEqual(radiosCountry([r('2g', '00'), r('5g', '00')]), none);
  assert.deepEqual(radiosCountry([]), none);
});

test('a band is turned on only once there’s a country; other changes don’t wait for one', () => {
  const band = (enabled: boolean) => ({ enabled }) as RadioForm;
  const [off, on] = [
    [band(false), band(false)],
    [band(false), band(true)],
  ];
  assert.equal(needsCountry('', [], on, off), true);
  assert.equal(needsCountry('NZ', [], on, off), false);
  assert.equal(needsCountry('', [], off, off), false);
  // on already, without one (LuCI): it can be changed, and turned off
  assert.equal(needsCountry('', [], on, on), false);
  assert.equal(needsCountry('', [], off, on), false);
  // each radio has its own
  assert.equal(needsCountry('', [r('2g', 'GB'), r('5g', 'DE')], on, off), false);
});

test('the country offered is the one the browser’s time zone is in, if that’s one', () => {
  const of = (...codes: string[]) => codes.map((code) => ({ code, name: code }));
  const all = of('00', 'GB', 'DE', 'NZ', 'US', 'AU');
  assert.equal(countryHere(all, 'Europe/London')?.code, 'GB');
  assert.equal(countryHere(all, 'America/Chicago')?.code, 'US');
  assert.equal(countryHere(all, 'Pacific/Auckland')?.code, 'NZ');
  // no country's, one the router has no rules for, and two that claim it
  assert.equal(countryHere(all, 'UTC'), undefined);
  assert.equal(countryHere(all, 'Asia/Tokyo'), undefined);
  assert.equal(countryHere(of('GB', 'GB'), 'Europe/London'), undefined);
});

test('a radio without one beside radios that agree: their country is filled in', () => {
  assert.deepEqual(radiosCountry([r('2g', 'NL'), r('5g', '')]), { country: '', fill: 'NL', mixed: [] });
  assert.deepEqual(radiosCountry([r('2g', '00'), r('5g', 'US')]), { country: '', fill: 'US', mixed: [] });
});

test('radios with different countries: unset, nothing filled in, each band listed once', () => {
  assert.deepEqual(radiosCountry([r('5g', 'DE'), r('2g', 'GB')]), {
    country: '',
    fill: '',
    mixed: [r('2g', 'GB'), r('5g', 'DE')],
  });
  assert.deepEqual(radiosCountry([r('2g', 'fr'), r('5g', 'DE'), r('6g', '00')]).mixed, [
    r('2g', 'FR'),
    r('5g', 'DE'),
    r('6g', ''),
  ]);
  // two radios on one band with the same country: one line
  assert.deepEqual(radiosCountry([r('2g', 'GB'), r('5g', 'DE'), r('6g', 'GB'), r('6g', 'GB')]).mixed, [
    r('2g', 'GB'),
    r('5g', 'DE'),
    r('6g', 'GB'),
  ]);
});
