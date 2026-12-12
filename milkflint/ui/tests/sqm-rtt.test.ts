// Smart Queue's round-trip settings (More settings): how the page reads
// them, the one that needs the measurement, Automatic and the receive
// window's rule against the latency target, the choice the switch picks, what
// a save writes, and the lines beside them.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  downloadTargetMs,
  rttWan,
  type SqmData,
  type SqmErrors,
  type SqmForm,
  sqmData,
  sqmFormSchema,
  toChanges,
} from '../src/features/sqm/model.ts';
import {
  type RttLive,
  rttSwitched,
  rttTrackNow,
  RWND_MAX,
  rwndAutoMs,
  rwndLeftOut,
  rwndNow,
  rwndOptions,
} from '../src/features/sqm/rtt.ts';
import { moreSummary, rttIdle } from '../src/features/sqm/surface.ts';
import type { Change, Section } from '../src/lib/api/uci.ts';
import { formErrors } from '../src/lib/form/errors.ts';
import { applied, section } from './uci-fixture.ts';

const queue = (values: Record<string, string> = {}): Section =>
  section('queue', 'wan', {
    enabled: '1',
    interface: 'eth1',
    download: '800000',
    upload: '60000',
    qdisc: 'cake',
    script: 'piece_of_cake.qos',
    ...values,
  });

const load = (cake: Record<string, string> | undefined, q: Section = queue()): SqmData =>
  sqmData({
    sqm: [q],
    firewall: [section('defaults', 'cfg01')],
    milkflint: cake === undefined ? [] : [section('cake', 'cake', cake)],
    wanDevice: 'eth1',
    wanProto: 'dhcp',
    devices: ['eth0', 'eth1'],
  });

const save = (data: SqmData, over: Partial<SqmForm>): Change[] => toChanges({ ...data.form, ...over }, data);
const validate = (data: SqmData, over: Partial<SqmForm>): SqmErrors => formErrors(sqmFormSchema(data), { ...data.form, ...over });
const milkflintOf = (changes: Change[]): Change[] => changes.filter((c) => c.config === 'milkflint');
/** what the page loads after the save */
const reload = (data: SqmData, q: Section, changes: Change[]): SqmData => {
  const cake = applied({ milkflint: data.milkflint, sqm: [q] }, changes)['milkflint']?.find((s) => s['.name'] === 'cake');
  if (cake === undefined) return load(undefined, q);
  return load(
    Object.fromEntries(
      Object.entries(cake).filter((e): e is [string, string] => !e[0].startsWith('.') && typeof e[1] === 'string'),
    ),
    q,
  );
};

test('read as cake-shaper reads them: unset is off, Automatic and a number it takes are kept as they are', () => {
  assert.deepEqual((({ rttTrack, rwndClamp }) => ({ rttTrack, rwndClamp }))(load(undefined).form), {
    rttTrack: false,
    rwndClamp: '',
  });
  const auto = load({ rtt_track: '1', rwnd_clamp: 'auto' }).form;
  assert.deepEqual([auto.rttTrack, auto.rwndClamp], [true, 'auto']);
  const hand = load({ rtt_track: '1', rwnd_clamp: '3' }).form;
  assert.deepEqual([hand.rttTrack, hand.rwndClamp], [true, '3']);
  // one it ignores reads as off: more than sch_cake takes, or not a number
  for (const junk of ['5', '25', 'fast', '0', 'Auto']) {
    const f = load({ rtt_track: 'yes', rwnd_clamp: junk }).form;
    assert.deepEqual([f.rttTrack, f.rwndClamp], [false, ''], junk);
  }
  // a setting the page no longer has is not read
  assert.equal('rttInterval' in load({ rtt_track: '1', rtt_interval: '150' }).form, false);
});

test('the choices: off, Automatic with what it comes to here, and every time sch_cake takes', () => {
  assert.equal(RWND_MAX, 4);
  assert.deepEqual(
    rwndOptions('auto', 5).map((o) => o.label),
    ['Off', 'Automatic (2 ms)', '1 ms', '2 ms', '3 ms', '4 ms'],
  );
  assert.deepEqual(
    rwndOptions('auto', 2.5).map((o) => o.label),
    ['Off', 'Automatic (1 ms)', '1 ms', '2 ms', '3 ms', '4 ms'],
  );
  // a target that can't be told: Automatic without a figure
  assert.equal(rwndOptions('', null)[1]?.label, 'Automatic');
});

test('Automatic follows the latency target: two fifths of it in whole ms, 1 to 4', () => {
  // Low, Standard
  assert.equal(rwndAutoMs(2.5), 1);
  assert.equal(rwndAutoMs(5), 2);
  // rtt 150ms, 200ms, 300ms (oceanic) and beyond
  assert.equal(rwndAutoMs(7.5), 3);
  assert.equal(rwndAutoMs(10), 4);
  assert.equal(rwndAutoMs(15), 4);
  assert.equal(rwndAutoMs(180000), 4);
  // short targets: never under 1 ms (sch_cake keeps it under the target itself)
  assert.equal(rwndAutoMs(1.5), 1);
  assert.equal(rwndAutoMs(0.5), 1);
  assert.equal(rwndAutoMs(null), null);
});

test('switched on, the allowance that’s off comes on at Automatic; one already set stays', () => {
  const off = { rttTrack: false, rwndClamp: '' };
  assert.deepEqual(rttSwitched(off, true), { rttTrack: true, rwndClamp: 'auto' });
  // set by hand while the measurement was off: kept
  assert.deepEqual(rttSwitched({ ...off, rwndClamp: '4' }, true), { rttTrack: true, rwndClamp: '4' });
  // switched off: the allowance goes off with it
  assert.deepEqual(rttSwitched({ rttTrack: true, rwndClamp: '4' }, false), off);
  assert.deepEqual(rttSwitched({ rttTrack: true, rwndClamp: 'auto' }, false), off);
});

test('the switch picks only when switched: a load never does, and an Off saved with it on stays Off', () => {
  const was = load({ rtt_track: '1', rwnd_clamp: 'auto' });
  // Off chosen for the receive window: only it is unset
  const changes = save(was, { rwndClamp: '' });
  assert.deepEqual(milkflintOf(changes), [{ op: 'unset', config: 'milkflint', section: 'cake', options: ['rwnd_clamp'] }]);
  const after = reload(was, queue(), changes);
  assert.deepEqual([after.form.rttTrack, after.form.rwndClamp], [true, '']);
  // and loaded again with it, nothing is picked: a save writes nothing
  assert.deepEqual(milkflintOf(toChanges(after.form, after)), []);
});

test('a save writes only what changed', () => {
  const none = load(undefined);
  assert.deepEqual(milkflintOf(save(none, {})), []);
  // on, with the switch's pick
  const on = save(none, rttSwitched(none.form, true));
  assert.deepEqual(milkflintOf(on), [
    {
      op: 'add',
      config: 'milkflint',
      type: 'cake',
      name: 'cake',
      values: { rtt_track: '1', rwnd_clamp: 'auto' },
    },
  ]);
  // the allowance changed: only it
  const was = load({ rtt_track: '1', rwnd_clamp: 'auto', dscp_restore: '1' });
  assert.deepEqual(milkflintOf(save(was, { rwndClamp: '2' })), [
    { op: 'set', config: 'milkflint', section: 'cake', values: { rwnd_clamp: '2' } },
  ]);
  // another setting of the page: none of them
  assert.deepEqual(milkflintOf(save(was, { perDevice: false })), []);
  // with another milkflint.cake setting in the same save: one change for the section
  assert.deepEqual(milkflintOf(save(was, { rwndClamp: '2', multiQueue: 'off' })), [
    { op: 'set', config: 'milkflint', section: 'cake', values: { multi_queue: '0', rwnd_clamp: '2' } },
  ]);
  // a value set by hand that nothing changed stays as it is, and so does a setting the page no longer has
  const hand = load({ rtt_track: '1', rwnd_clamp: '3', rtt_interval: '150' });
  assert.deepEqual(milkflintOf(save(hand, { prioritise: true })), []);
});

test('the measurement turned off unsets the allowance, a value it ignored too; the section goes when nothing else is in it', () => {
  const was = load({ rtt_track: '1', rwnd_clamp: 'auto', dscp_restore: '1' });
  assert.deepEqual(milkflintOf(save(was, rttSwitched(was.form, false))), [
    { op: 'unset', config: 'milkflint', section: 'cake', options: ['rtt_track', 'rwnd_clamp'] },
  ]);
  // rwnd_clamp 25: cake-shaper ignores it, the page reads it as off; still unset with the measurement
  const junk = load({ rtt_track: '1', rwnd_clamp: '25' });
  assert.deepEqual(milkflintOf(save(junk, rttSwitched(junk.form, false))), [
    { op: 'delete', config: 'milkflint', section: 'cake' },
  ]);
  // the measurement left off, a value set by hand under it: kept (cake-shaper writes 0 for it)
  const under = load({ rwnd_clamp: '3' });
  assert.deepEqual(milkflintOf(save(under, { perDevice: false })), []);
});

test('the download’s latency target: Standard’s, Low’s, or the last rtt in its options', () => {
  assert.equal(downloadTargetMs('standard', undefined), 5);
  assert.equal(downloadTargetMs('low', 'rtt 20ms'), 2.5);
  assert.equal(downloadTargetMs('custom', 'nat rtt 30ms dual-dsthost'), 1.5);
  // CAKE takes the last of the rtt keywords
  assert.equal(downloadTargetMs('custom', 'rtt 50ms metro'), 0.5);
  assert.equal(downloadTargetMs('custom', 'metro rtt 60ms'), 3);
  assert.equal(downloadTargetMs('custom', 'nat'), 5);
  assert.equal(downloadTargetMs('custom', 'rtt soon'), null);
  // as the page loads it
  assert.equal(
    downloadTargetMs(load(undefined, queue({ iqdisc_opts: 'rtt 50ms', eqdisc_opts: 'rtt 50ms' })).form.latency, undefined),
    2.5,
  );
});

test('a set time at or over the latency target can’t be picked, and says why; Automatic always can', () => {
  const at = (target: number | null): string[] =>
    rwndOptions('', target)
      .filter((o) => o.disabled)
      .map((o) => o.value);
  assert.deepEqual(at(5), []);
  assert.deepEqual(at(2.5), ['3', '4']);
  assert.deepEqual(at(2), ['2', '3', '4']);
  assert.deepEqual(at(1), ['1', '2', '3', '4']);
  assert.deepEqual(at(null), []);
  assert.equal(rwndLeftOut(5), undefined);
  assert.equal(rwndLeftOut(2.5), '3 ms and 4 ms can’t be picked: a set time works only below the latency target, 2.5 ms here.');
  assert.equal(rwndLeftOut(2), '2 ms, 3 ms and 4 ms can’t be picked: a set time works only below the latency target, 2 ms here.');
  assert.equal(rwndLeftOut(1), 'A set time works only below the latency target, 1 ms here, so only Automatic can be picked.');
  // the one set stays shown, as it is
  assert.equal(rwndOptions('4', 2.5).find((o) => o.value === '4')?.disabled, false);
});

test('a set time that doesn’t work stops a save when this save makes it so; one saved so before only gets a note', () => {
  const was = load({ rtt_track: '1', rwnd_clamp: '4' });
  // the latency target lowered under it
  assert.equal(
    validate(was, { latency: 'low' }).rwndClamp,
    '4 ms doesn’t work with a 2.5 ms latency target: only below it. Choose Automatic, 1 ms or 2 ms or Off.',
  );
  assert.equal(validate(was, { latency: 'low', rwndClamp: '2' }).rwndClamp, undefined);
  assert.equal(validate(was, { latency: 'low', rwndClamp: 'auto' }).rwndClamp, undefined);
  assert.equal(validate(was, { latency: 'low', rwndClamp: '' }).rwndClamp, undefined);
  // the measurement off: nothing to check
  assert.equal(validate(was, { latency: 'low', ...rttSwitched(was.form, false) }).rwndClamp, undefined);
  // saved so (by hand) and left alone: no error, so other settings still save
  const hand = load({ rtt_track: '1', rwnd_clamp: '4' }, queue({ iqdisc_opts: 'rtt 50ms', eqdisc_opts: 'rtt 50ms' }));
  assert.equal(hand.form.latency, 'low');
  assert.deepEqual(validate(hand, { perDevice: false }), {});
  // chosen anew at that target: stopped
  assert.match(validate(hand, { rwndClamp: '3' }).rwndClamp ?? '', /^3 ms doesn’t work/);
  // a target no set time works under: Automatic still saves
  const short = load({ rtt_track: '1' }, queue({ iqdisc_opts: 'rtt 20ms', eqdisc_opts: 'rtt 20ms' }));
  assert.equal(
    validate(short, { rwndClamp: '1' }).rwndClamp,
    '1 ms doesn’t work with a 1 ms latency target: only below it. Choose Automatic or Off.',
  );
  assert.equal(validate(short, { rwndClamp: 'auto' }).rwndClamp, undefined);
  // Automatic never stops a latency change
  const auto = load({ rtt_track: '1', rwnd_clamp: 'auto' });
  assert.equal(validate(auto, { latency: 'low' }).rwndClamp, undefined);
});

test('More settings’ summary names them while the measurement is on', () => {
  const data = load(undefined);
  const summary = (over: Partial<SqmForm>): string[] => moreSummary({ ...data.form, ...over }, data);
  assert.deepEqual(summary({ rttTrack: true }), ['Round trips measured']);
  assert.deepEqual(summary({ rttTrack: true, rwndClamp: 'auto' }), ['Downloads held to their share']);
  assert.deepEqual(summary({ rttTrack: true, rwndClamp: '2' }), ['Downloads held to their share (2 ms)']);
  // off: nothing, whatever was set by hand under it
  assert.deepEqual(summary({ rttTrack: false, rwndClamp: '3' }), []);
});

/** The page's data for a router whose firewall's wan zone has these networks: name to proto, device option and netifd's devices */
const routed = (
  q: Section,
  nets: Record<string, { proto: string; device?: string; l3?: string; under?: string }>,
  zone: { network: string[]; device?: string[] } = { network: Object.keys(nets) },
): SqmData =>
  sqmData({
    sqm: [q],
    firewall: [
      section('defaults', 'cfg01'),
      section('zone', 'cfg02', { name: 'lan', network: ['lan'] }),
      section('zone', 'cfg03', { name: 'wan', network: zone.network, ...(zone.device ? { device: zone.device } : {}) }),
    ],
    milkflint: [],
    wanDevice: nets['wan']?.l3 ?? nets['wan']?.under,
    wanProto: nets['wan']?.proto,
    devices: ['eth0', 'eth1', 'br-lan'],
    network: {
      config: Object.entries(nets).map(([n, x]) =>
        section('interface', n, { proto: x.proto, ...(x.device === undefined ? {} : { device: x.device }) }),
      ),
      interfaces: Object.entries(nets).map(([n, x]) => ({ interface: n, proto: x.proto, l3_device: x.l3, device: x.under })),
    },
  });

test('the devices the measurement works on: the wan zone’s, whatever its network is called, never a port under PPPoE', () => {
  assert.deepEqual(rttWan([], { config: [], interfaces: [] }), { devices: [], pppoePorts: [] });
  const dhcp = routed(queue(), {
    wan: { proto: 'dhcp', device: 'eth1', l3: 'eth1', under: 'eth1' },
    wan6: { proto: 'dhcpv6', device: '@wan' },
  });
  assert.deepEqual(dhcp.rttWan, { devices: ['eth1'], pppoePorts: [] });
  // PPPoE, down: the session's device all the same, the port out
  const pppoe = routed(queue({ interface: 'pppoe-wan' }), { wan: { proto: 'pppoe', device: 'eth1', under: 'eth1' } });
  assert.deepEqual(pppoe.rttWan, { devices: ['pppoe-wan'], pppoePorts: ['eth1'] });
  // a modem on a network of its own, and a device listed in the zone
  const modem = routed(
    queue({ interface: 'wwan0' }),
    { wan: { proto: 'dhcp', device: 'eth1' }, wwan: { proto: 'qmi', device: '/sys/bus/usb/devices/2-1:1.4', l3: 'wwan0' } },
    { network: ['wan', 'wwan'], device: ['eth2'] },
  );
  assert.deepEqual(modem.rttWan?.devices, ['eth1', 'wwan0', 'eth2']);
  // what loads without the network (tests, an older caller): not known
  assert.equal(load(undefined).rttWan, undefined);
});

test('the measurement does nothing unless Smart Queue shapes a device it can read the internet’s connections on', () => {
  const nets = { wan: { proto: 'dhcp', device: 'eth1', l3: 'eth1', under: 'eth1' } };
  const data = routed(queue(), nets);
  assert.equal(rttIdle(data.form, data), undefined);
  assert.equal(rttIdle({ ...data.form, enabled: false }, data), 'Needs Smart Queue on: it measures at Smart Queue’s queues.');
  assert.equal(
    rttIdle({ ...data.form, device: 'br-lan' }, data),
    'Needs Smart Queue on your internet connection (Interface, above): br-lan isn’t one of its devices.',
  );
  // PPPoE, Smart Queue on the port under it
  const pppoe = routed(queue(), { wan: { proto: 'pppoe', device: 'eth1', l3: 'pppoe-wan', under: 'eth1' } });
  assert.equal(
    rttIdle(pppoe.form, pppoe),
    'Needs Smart Queue on the PPPoE session’s own device, pppoe-wan (Interface, above): on the port under it, CAKE can’t read the connections.',
  );
  assert.equal(rttIdle({ ...pppoe.form, device: 'pppoe-wan' }, pppoe), undefined);
  // the internet on a modem, wan on a port with nothing on it: the queue's device decides, not the network called wan
  const modem = routed(queue({ interface: 'wwan0' }), {
    wan: { proto: 'dhcp', device: 'eth1' },
    wwan: { proto: 'qmi', l3: 'wwan0' },
  });
  assert.equal(rttIdle(modem.form, modem), undefined);
  // not known: not said
  const unknown = load(undefined);
  assert.equal(rttIdle({ ...unknown.form, device: 'br-lan' }, unknown), undefined);
});

const live = (over: Partial<RttLive>): RttLive => ({
  track: true,
  wan: ['eth1'],
  rwndClamp: 2,
  conns: 23,
  held: 3,
  ...over,
});
const savedOn = { rttTrack: true, rwndClamp: '2' };
const savedAuto = { rttTrack: true, rwndClamp: 'auto' };

test('beside them while they’re on: what’s measured and held, and what sch_cake has when it isn’t what’s saved', () => {
  assert.equal(rttTrackNow(true, live({})), 'Measuring 23 connections now, at eth1.');
  assert.equal(
    rttTrackNow(true, live({ conns: 1, wan: ['pppoe-wan', 'eth1.7'] })),
    'Measuring 1 connection now, at pppoe-wan, eth1.7.',
  );
  assert.equal(rttTrackNow(true, live({ wan: [] })), 'On, but no internet device is named yet, so nothing is measured.');
  assert.equal(rttTrackNow(true, live({ track: false })), 'In use now: off.');
  assert.equal(rttTrackNow(false, live({ track: true })), 'In use now: on.');
  assert.equal(rttTrackNow(false, live({ track: false })), undefined);
  assert.equal(rwndNow(savedOn, live({}), 5), 'Holding 3 downloads now.');
  assert.equal(rwndNow(savedOn, live({ rwndClamp: 4 }), 5), 'In use now: 4 ms.');
  assert.equal(rwndNow(savedOn, live({ rwndClamp: 0 }), 5), 'In use now: off.');
  // saved with the measurement off: sch_cake should have it off, whatever it says
  assert.equal(rwndNow({ ...savedOn, rttTrack: false }, live({ rwndClamp: 0 }), 5), undefined);
});

test('Automatic beside it: what it comes to at the saved latency target is what sch_cake should have', () => {
  // Standard: 2 ms; Low: 1 ms
  assert.equal(rwndNow(savedAuto, live({ rwndClamp: 2 }), 5), 'Holding 3 downloads now.');
  assert.equal(rwndNow(savedAuto, live({ rwndClamp: 1 }), 2.5), 'Holding 3 downloads now.');
  assert.equal(rwndNow(savedAuto, live({ rwndClamp: 2 }), 2.5), 'In use now: 2 ms.');
  assert.equal(rwndNow(savedAuto, live({ rwndClamp: 0 }), 2.5), 'In use now: off.');
  // a target that can't be told: whatever is on counts as it, off doesn't
  assert.equal(rwndNow(savedAuto, live({ rwndClamp: 3 }), null), 'Holding 3 downloads now.');
  assert.equal(rwndNow(savedAuto, live({ rwndClamp: 0 }), null), 'In use now: off.');
});

test('nothing beside them where the router doesn’t say', () => {
  const none: RttLive = { track: null, wan: null, rwndClamp: null, conns: null, held: null };
  assert.equal(rttTrackNow(true, none), undefined);
  assert.equal(rwndNow(savedOn, none, 5), undefined);
  assert.equal(rttTrackNow(true, undefined), undefined);
  // the counts not read: the state alone
  assert.equal(rttTrackNow(true, live({ conns: null, wan: null })), 'On.');
  assert.equal(rwndNow(savedOn, live({ held: null }), 5), undefined);
});
