// A line whose speed varies: what the Smart Queue page reads, checks and
// saves for it, and what it makes of milkflint-autorate's status.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { AutorateLine } from '../src/features/sqm/api.ts';
import { type SqmData, type SqmErrors, type SqmForm, sqmData, sqmFormSchema, toChanges } from '../src/features/sqm/model.ts';
import { recordQueues } from '../src/features/sqm/priority-queues.ts';
import { shapingProblems } from '../src/features/sqm/running.ts';
import { moreSummary } from '../src/features/sqm/surface.ts';
import { isMoving, varyingLine, varyingState, varyingTrail } from '../src/features/sqm/varying-status.ts';
import type { CakeQdisc } from '../src/lib/api/stats.ts';
import type { Change, Section } from '../src/lib/api/uci.ts';
import { formErrors } from '../src/lib/form/errors.ts';
import { applied, section } from './uci-fixture.ts';

const queue = (values: Record<string, string | string[]> = {}): Section =>
  section('queue', 'wan', {
    enabled: '1',
    interface: 'eth1',
    download: '80000',
    upload: '20000',
    qdisc: 'cake',
    script: 'piece_of_cake.qos',
    use_mq: '0',
    linklayer: 'ethernet',
    overhead: '44',
    tcMPU: '84',
    ...values,
  });

const limits = {
  autorate: '1',
  autorate_download_min: '20000',
  autorate_download_max: '200000',
  autorate_upload_min: '5000',
  autorate_upload_max: '40000',
  autorate_delay: '15',
};

const load = (sqm: Section[]): SqmData =>
  sqmData({
    sqm,
    firewall: [section('defaults', 'cfg01')],
    milkflint: [],
    wanDevice: 'eth1',
    wanProto: 'dhcp',
    devices: ['eth1'],
  });

const starting: Partial<SqmForm> = {
  speedMode: 'varying',
  downloadMinMbit: '20',
  downloadMaxMbit: '200',
  uploadMinMbit: '5',
  uploadMaxMbit: '40',
};

const save = (data: SqmData, over: Partial<SqmForm>): Change[] => toChanges({ ...data.form, ...over }, data);

const after = (sqm: Section[], changes: Change[]): Section => {
  const s = applied({ sqm }, changes)['sqm']?.find((x) => x['.name'] === 'wan');
  assert.ok(s !== undefined);
  return s;
};

const errors = (data: SqmData, over: Partial<SqmForm>): SqmErrors => formErrors(sqmFormSchema(data), { ...data.form, ...over });

test('a queue from before is a fixed speed, and saving something else writes none of this', () => {
  const data = load([queue()]);
  assert.equal(data.form.speedMode, 'fixed');
  assert.equal(data.form.delayMs, '15');
  assert.deepEqual(save(data, { downloadMbit: '90' }), [
    { op: 'set', config: 'sqm', section: 'wan', values: { download: '90000' } },
  ]);
});

test('turning to a varying speed writes its limits in kbit/s, and keeps the typical speeds', () => {
  const sqm = [queue()];
  const s = after(sqm, save(load(sqm), starting));
  for (const [option, value] of Object.entries(limits)) assert.equal(s[option], value, option);
  assert.equal(s['download'], '80000');
  assert.equal(s['autorate_reflector'], undefined);
});

test('a new queue can start varying, or stay without any of it', () => {
  const data = load([]);
  const fixed = save(data, { enabled: true, downloadMbit: '80', uploadMbit: '20' });
  assert.doesNotMatch(JSON.stringify(fixed), /autorate/);
  const varying = save(data, { enabled: true, downloadMbit: '80', uploadMbit: '20', ...starting });
  assert.equal(after([], varying)['autorate_upload_max'], '40000');
});

test('only what changed is written afterwards, and a fixed speed keeps the limits for next time', () => {
  const sqm = [queue(limits)];
  const data = load(sqm);
  assert.deepEqual(save(data, {}), []);
  assert.deepEqual(save(data, { uploadMaxMbit: '50' }), [
    { op: 'set', config: 'sqm', section: 'wan', values: { autorate_upload_max: '50000' } },
  ]);
  assert.deepEqual(save(data, { speedMode: 'fixed', downloadMinMbit: 'junk' }), [
    { op: 'set', config: 'sqm', section: 'wan', values: { autorate: '0' } },
  ]);
});

test('servers are saved as a list, once each, and removed when emptied', () => {
  const data = load([queue(limits)]);
  assert.deepEqual(save(data, { reflectors: '192.0.2.1, 192.0.2.2  192.0.2.1' }), [
    { op: 'set', config: 'sqm', section: 'wan', values: { autorate_reflector: ['192.0.2.1', '192.0.2.2'] } },
  ]);
  const own = load([queue({ ...limits, autorate_reflector: ['192.0.2.1', '192.0.2.2'] })]);
  assert.equal(own.form.reflectors, '192.0.2.1 192.0.2.2');
  assert.deepEqual(save(own, { reflectors: '' }), [
    { op: 'unset', config: 'sqm', section: 'wan', options: ['autorate_reflector'] },
  ]);
});

test('limits must be there, and around the typical speed', () => {
  const data = load([queue()]);
  assert.deepEqual(errors(data, starting), {});
  assert.deepEqual(Object.keys(errors(data, { speedMode: 'varying' })).sort(), [
    'downloadMaxMbit',
    'downloadMinMbit',
    'uploadMaxMbit',
    'uploadMinMbit',
  ]);
  const bad = errors(data, { ...starting, downloadMinMbit: '81', uploadMaxMbit: '19', downloadMaxMbit: '10001' });
  assert.equal(bad.downloadMinMbit, 'Use the typical speed or less.');
  assert.equal(bad.uploadMaxMbit, 'Use the typical speed or more.');
  assert.ok(bad.downloadMaxMbit !== undefined);
  // equal to the typical speed is inside
  assert.deepEqual(errors(data, { ...starting, downloadMinMbit: '80', downloadMaxMbit: '80' }), {});
});

test('a fixed speed isn’t held up by limits, nor an untouched queue that’s off', () => {
  assert.deepEqual(errors(load([queue()]), { downloadMinMbit: 'junk' }), {});
  const off = load([queue({ enabled: '0', autorate: '1' })]);
  assert.deepEqual(errors(off, {}), {});
  assert.ok(errors(off, { uploadMaxMbit: '40' }).uploadMinMbit !== undefined);
});

test('a queue written by hand that varies in one direction alone can be saved', () => {
  const oneWay = { autorate: '1', autorate_download_min: '20000', autorate_download_max: '200000' };
  const data = load([queue(oneWay)]);
  assert.deepEqual(errors(data, { downloadMaxMbit: '150' }), {});
  assert.deepEqual(save(data, { downloadMaxMbit: '150' }), [
    { op: 'set', config: 'sqm', section: 'wan', values: { autorate_download_max: '150000' } },
  ]);
  // half a direction is still a mistake
  assert.ok(errors(data, { uploadMinMbit: '5' }).uploadMaxMbit !== undefined);
  assert.ok(errors(data, { downloadMinMbit: '' }).downloadMinMbit !== undefined);
});

test('the threshold and the servers are checked', () => {
  const data = load([queue(limits)]);
  for (const delayMs of ['', '0', '1001', '1.5', '015']) assert.notEqual(errors(data, { delayMs }).delayMs, undefined, delayMs);
  for (const delayMs of ['1', '1000']) assert.deepEqual(errors(data, { delayMs }), {});
  for (const reflectors of ['example.org 192.0.2.1', '192.0.2.1', '192.0.2.1 192.0.2.1', '192.0.2.01 192.0.2.2'])
    assert.notEqual(errors(data, { reflectors }).reflectors, undefined, reflectors);
  const many = Array.from({ length: 17 }, (_, i) => `192.0.2.${String(i + 1)}`).join(' ');
  assert.notEqual(errors(data, { reflectors: many }).reflectors, undefined);
  assert.deepEqual(errors(data, { reflectors: '192.0.2.1 192.0.2.2' }), {});
});

test('More settings names a threshold or servers of your own', () => {
  const data = load([queue(limits)]);
  assert.doesNotMatch(moreSummary(data.form, data).join(), /threshold|servers/);
  const mine = moreSummary({ ...data.form, delayMs: '40', reflectors: '192.0.2.1 192.0.2.2' }, data).join(' · ');
  assert.match(mine, /Delay threshold 40 ms/);
  assert.match(mine, /Your own servers to ping/);
});

const cake = (dev: string, kbit: number, bytes = 0): CakeQdisc => ({
  kind: 'cake',
  dev,
  handle: '8001:',
  root: true,
  bytes,
  options: { bandwidth: kbit * 125 },
});

test('a varying line shaped away from its saved speed isn’t a problem', () => {
  const qdiscs = [cake('eth1', 7000), cake('ifb4eth1', 150000)];
  assert.equal(shapingProblems(queue(), qdiscs).length, 2);
  assert.deepEqual(shapingProblems(queue(limits), qdiscs), []);
});

test('a moved limit keeps a varying line’s history going, not a fixed one’s', () => {
  const direction = (kbit: number, bytes: number) => ({
    dev: 'eth1',
    download: false,
    root: cake('eth1', kbit, bytes),
    queues: [cake('eth1', kbit, bytes)],
  });
  for (const [varying, share] of [
    [true, 0.5],
    [false, undefined],
  ] as const) {
    const first = recordQueues(undefined, 1000, direction(16000, 0), varying);
    const next = recordQueues(first, 3000, direction(8000, 1_000_000), varying);
    assert.equal(next.latest?.share, share);
  }
});

test('the daemon’s lines are matched to their CAKEs, and said in words', () => {
  const line: AutorateLine = {
    device: 'pppoe-wan',
    state: 'measuring',
    delay_ms: 4,
    download: null,
    upload: null,
  };
  assert.equal(varyingLine([line], 'ifb4pppoe-wan', true), line);
  assert.equal(varyingLine([line], 'pppoe-wan', false), line);
  assert.equal(varyingLine([line], 'eth1', false), undefined);
  assert.match(varyingState(line), /Delay added: 4/);
  assert.equal(varyingState({ ...line, delay_ms: null }), 'Measuring delay');
  for (const state of ['waiting', 'unsupported', 'idle', 'no_reply'] as const) {
    assert.notEqual(varyingState({ ...line, state }), '');
    // Home says the limits move only while the daemon can move them
    assert.equal(isMoving({ ...line, state }), state === 'idle' || state === 'no_reply', state);
  }
});

test('what went before: a direction’s speed and delay at each reading, a gap where the line was gone', () => {
  const line: AutorateLine = {
    device: 'eth1',
    state: 'measuring',
    delay_ms: 7,
    download: { shaped: 90_000, min: 20_000, typical: 80_000, max: 200_000 },
    upload: null,
  };
  const readings = [[line], [], [{ ...line, delay_ms: null }]].map((lines, i) => ({ at: i, lines }));
  assert.deepEqual(varyingTrail(readings, 'ifb4eth1', true), [
    { shaped: 90_000, delay: 7 },
    { shaped: undefined, delay: undefined },
    { shaped: 90_000, delay: undefined },
  ]);
  assert.deepEqual(varyingTrail(readings.slice(0, 1), 'eth1', false), [{ shaped: undefined, delay: 7 }]);
});
