// What the Smart Queue page shows on its surface: when it asks for the
// connection type, what More settings says is folded under it, and each
// direction's rate against its shaped speed.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { type SqmData, sqmData } from '../src/features/sqm/model.ts';
import {
  backgroundRisk,
  classDelays,
  suggestedLimit,
  linkUnasked,
  moreSummary,
  queueNumber,
  shareOfLimit,
  totalRate,
} from '../src/features/sqm/surface.ts';
import type { CakeQdisc } from '../src/lib/api/stats.ts';
import type { Section } from '../src/lib/api/uci.ts';
import { section } from './uci-fixture.ts';

const load = (sqm: Section[] | undefined): SqmData =>
  sqmData({
    sqm,
    firewall: [section('defaults', 'cfg01')],
    milkflint: [],
    wanDevice: 'eth1',
    wanProto: 'dhcp',
    devices: ['eth0', 'eth1'],
  });

test('the connection type is asked for while OpenWrt’s own queue has never shaped', () => {
  // a queue as OpenWrt's default leaves it: off, with no compensation
  const fresh = load([
    section('queue', 'eth1', { enabled: '0', interface: 'eth1', download: '120000', upload: '20000', linklayer: 'none' }),
  ]);
  assert.equal(fresh.form.link, 'none');
  assert.equal(linkUnasked(fresh), true);
  // on with none: chosen (or kept), so the page says what it costs instead
  const on = load([
    section('queue', 'eth1', { enabled: '1', interface: 'eth1', download: '120000', upload: '20000', linklayer: 'none' }),
  ]);
  assert.equal(linkUnasked(on), false);
  // no queue yet: the page fills in Fibre / Ethernet
  const none = load([]);
  assert.equal(none.form.link, 'ethernet');
  assert.equal(linkUnasked(none), false);
  // a preset chosen, Smart Queue off: shown as chosen
  const docsis = load([
    section('queue', 'eth1', { enabled: '0', interface: 'eth1', linklayer: 'ethernet', overhead: '18', tcMPU: '64' }),
  ]);
  assert.equal(linkUnasked(docsis), false);
});

test('More settings names what isn’t at its usual value', () => {
  const data = load([
    section('queue', 'wan', {
      enabled: '1',
      interface: 'eth1',
      download: '300000',
      upload: '40000',
      script: 'piece_of_cake.qos',
    }),
  ]);
  assert.deepEqual(moreSummary(data.form, data), []);
  assert.deepEqual(
    moreSummary({ ...data.form, prioritise: true, latency: 'low', perDevice: true, restoreDscp: true, device: 'eth0' }, data),
    ['Low latency target', 'Shapes eth0'],
  );
  assert.deepEqual(moreSummary({ ...data.form, latency: 'custom' }, data), ['Custom latency target']);
});

test('a direction’s rate and its share of the shaped speed', () => {
  const q = (parent: string | undefined): CakeQdisc => ({
    kind: 'cake',
    dev: 'ifb4eth1',
    ...(parent === undefined ? {} : { parent }),
  });
  assert.equal(queueNumber(q('8001:a')), 10);
  assert.equal(queueNumber(q(undefined)), 0);
  assert.equal(totalRate([undefined, undefined]), undefined);
  assert.equal(totalRate([undefined, 5e6, 3e6]), 8e6);
  assert.equal(shareOfLimit(8e6, 10e6), 0.8);
  assert.equal(shareOfLimit(12e6, 10e6), 1);
  assert.equal(shareOfLimit(undefined, 10e6), undefined);
  assert.equal(shareOfLimit(5e6, undefined), undefined);
});

test('calculate limits from decimal speed tests at kbit resolution', () => {
  assert.equal(suggestedLimit(' 1000 '), '900');
  assert.equal(suggestedLimit('17,5'), '15.75');
  assert.equal(suggestedLimit('1,000'), '900');
  assert.equal(suggestedLimit('2,500'), '2250');
  assert.equal(suggestedLimit('1,25'), '1.125');
  assert.equal(suggestedLimit('0.001'), '0.001');
  assert.equal(suggestedLimit('51.123'), '46.011');
  for (const v of ['', '-1', '0.0001', '0', '15000', '12.3.4', '1e3', 'infinity']) assert.equal(suggestedLimit(v), undefined);
});

test('Background warning follows the effective draft queue, detector choices and active custom rules', () => {
  const f = { ...load([]).form, enabled: true, automatic: true, downloadMbit: '500', multiQueue: 'auto' as const };
  assert.equal(backgroundRisk(f, false), false);
  assert.equal(backgroundRisk(f, true), true);
  assert.equal(backgroundRisk({ ...f, downloadMbit: '1000' }, false), true);
  assert.equal(backgroundRisk({ ...f, multiQueue: 'off' }, true), false);
  assert.equal(backgroundRisk({ ...f, multiQueue: 'off' }, true, true), true);
  assert.equal(backgroundRisk({ ...f, automatic: false, multiQueue: 'off' }, true, true), false);
  assert.equal(backgroundRisk({ ...f, p2p: 'observe', downloads: 'off' }, true), false);
  assert.equal(backgroundRisk({ ...f, enabled: false }, true), false);
  const rule = {
    enabled: true,
    device: '192.168.1.10',
    protocol: 'any' as const,
    ports: '',
    subnet: '',
    priority: 'background' as const,
  };
  const custom = { ...f, automatic: false, custom: true, rules: [rule] };
  assert.equal(backgroundRisk(custom, true), true);
  assert.equal(backgroundRisk({ ...custom, rules: [{ ...rule, enabled: false }] }, true), false);
  assert.equal(backgroundRisk({ ...custom, custom: false }, true), false);
});

test('show a quiet priority’s highest peak, even on a different queue from its worst average', () => {
  const q = (parent: string, sent_bytes: number, avg_delay_us: number, peak_delay_us: number): CakeQdisc => ({
    kind: 'cake',
    dev: 'ifb4eth1',
    parent,
    tins: [
      { sent_bytes: 500000, avg_delay_us: 200, peak_delay_us: 400 },
      { sent_bytes, avg_delay_us, peak_delay_us },
    ],
  });
  const result = classDelays([q('1:1', 20, 7000, 12000), q('1:3', 50, 5000, 24000), q('1:4', 0, 40000, 50000)]);
  assert.deepEqual(result[1], { bytes: 70, avg: 7000, peak: 24000, queue: 3 });
  assert.deepEqual(classDelays([]), []);
});
