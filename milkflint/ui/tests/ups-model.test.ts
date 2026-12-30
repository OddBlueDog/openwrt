// The UPS panel's words and settings (src/features/ups/model.ts).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { Section } from '../src/lib/api/uci.ts';
import type { UpsStatus } from '../src/features/ups/api.ts';
import {
  loadText,
  timeLeft,
  toChanges,
  toForm,
  upsFigures,
  upsFormSchema,
  upsState,
  upsWarnings,
} from '../src/features/ups/model.ts';

const mains: UpsStatus = {
  source: 'usb',
  link: 'connected',
  name: 'Back-UPS ES 700G',
  serial: '5B0',
  power: 'mains',
  since: 60,
  charging: true,
  replace: false,
  overload: false,
  charge: 100,
  runtime: 1860,
  load: 12,
  watts: 48,
  input_volts: 230,
  battery_volts: 13.5,
  drives_unmounted: false,
};

test('its state in a word: the link before the power', () => {
  const label = (s: Partial<UpsStatus>): string => `${upsState({ ...mains, ...s }).tone}: ${upsState({ ...mains, ...s }).label}`;
  assert.equal(label({}), 'success: On mains');
  assert.equal(label({ power: 'battery' }), 'warning: On battery');
  assert.equal(label({ power: 'low' }), 'destructive: Low battery');
  assert.equal(label({ link: 'lost', power: 'low' }), 'warning: Disconnected');
  assert.equal(label({ link: 'unsupported' }), 'warning: Can’t be read');
});

test('time left only while it runs from the battery', () => {
  assert.equal(timeLeft(mains), undefined);
  assert.equal(timeLeft({ ...mains, power: 'battery', runtime: 1080 }), '18m left');
  assert.equal(timeLeft({ ...mains, power: 'battery', runtime: null }), undefined);
  assert.equal(timeLeft({ ...mains, link: 'lost', power: 'battery' }), undefined);
});

test('the load, over 100% too, with watts when they’re known', () => {
  assert.equal(loadText(mains), '12% (48 W)');
  assert.equal(loadText({ ...mains, watts: null }), '12%');
  assert.equal(loadText({ ...mains, load: 130, watts: null }), '130%');
  assert.equal(loadText({ ...mains, load: null, watts: null }), undefined);
});

test('only the figures the UPS gives', () => {
  assert.deepEqual(
    upsFigures(mains).map((f) => `${f.id}=${f.value}`),
    ['charge=100%', 'runtime=31m', 'load=12% (48 W)', 'input=230 V', 'battery=13.5 V'],
  );
  const silent = { ...mains, charge: null, runtime: null, load: null, watts: null, input_volts: null, battery_volts: null };
  assert.deepEqual(upsFigures(silent), []);
});

test('what needs doing', () => {
  assert.deepEqual(upsWarnings(mains), []);
  assert.equal(upsWarnings({ ...mains, link: 'lost', drives_unmounted: true, overload: true, replace: true }).length, 4);
  assert.match(upsWarnings({ ...mains, link: 'unsupported' })[0] ?? '', /nut/);
});

const section = (options: Record<string, string>): Section[] => [{ '.type': 'ups', '.name': 'ups', ...options }];

test('settings: the defaults when nothing or nonsense is saved', () => {
  const defaults = { unmount: true, flush: true, percent: 15, minutes: 3 };
  assert.deepEqual(toForm([]), defaults);
  assert.deepEqual(toForm(section({ percent: '3', minutes: 'x' })), defaults);
  assert.deepEqual(toForm(section({ unmount: '0', flush: '0', percent: '30', minutes: '10' })), {
    unmount: false,
    flush: false,
    percent: 30,
    minutes: 10,
  });
});

test('settings: only what isn’t the default is written, and the section goes with the last of it', () => {
  const defaults = toForm([]);
  assert.deepEqual(toChanges([], defaults), []);
  assert.deepEqual(toChanges([], { ...defaults, unmount: false, percent: 30 }), [
    { op: 'add', config: 'milkflint', type: 'ups', name: 'ups', values: { unmount: '0', percent: '30' } },
  ]);
  assert.deepEqual(toChanges(section({ percent: '30' }), { ...defaults, percent: 40 }), [
    { op: 'set', config: 'milkflint', section: 'ups', values: { percent: '40' } },
  ]);
  assert.deepEqual(toChanges(section({ percent: '30' }), defaults), [{ op: 'delete', config: 'milkflint', section: 'ups' }]);
});

test('settings: the limits the monitor has too', () => {
  const ok = (percent: number, minutes: number): boolean =>
    upsFormSchema.safeParse({ unmount: true, flush: true, percent, minutes }).success;
  assert.ok(ok(5, 1) && ok(95, 120));
  assert.ok(!ok(4, 3) && !ok(96, 3) && !ok(15, 0) && !ok(15, 121) && !ok(15.5, 3));
});
