// The Smart Queue page's connection types (link presets): which one a queue
// has, on the port or on a PPPoE session's own device, the ones an older
// version or LuCI left near a preset, and what choosing one writes.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { advancedData, cakeArgs, fillLinkPreset } from '../src/features/sqm/advanced.ts';
import {
  type LinkPreset,
  linkPresets,
  presetOf,
  presetOverhead,
  queueMove,
  type SqmData,
  type SqmForm,
  sqmData,
  toChanges,
} from '../src/features/sqm/model.ts';
import { customLinkLabel, linkNearText } from '../src/features/sqm/surface.ts';
import type { Change, Section } from '../src/lib/api/uci.ts';
import { applied, section } from './uci-fixture.ts';

const queue = (values: Record<string, string> = {}): Section =>
  section('queue', 'wan', {
    enabled: '1',
    interface: 'eth1',
    download: '80000',
    upload: '20000',
    qdisc: 'cake',
    script: 'piece_of_cake.qos',
    ...values,
  });

const ethernet = { linklayer: 'ethernet', overhead: '44', tcMPU: '84', linklayer_advanced: '1' };

/** wan as netifd reports it: DHCP on the port, or PPPoE with its session up or down */
const wans = {
  dhcp: { wanDevice: 'eth1', wanProto: 'dhcp' },
  pppoe: { wanDevice: 'pppoe-wan', wanProto: 'pppoe' },
  pppoeDown: { wanDevice: 'eth1', wanProto: 'pppoe' },
} as const;

const load = (sqm: Section[], wan: keyof typeof wans = 'dhcp'): SqmData =>
  sqmData({ sqm, firewall: [], milkflint: [], devices: ['eth1'], ...wans[wan] });

const save = (data: SqmData, over: Partial<SqmForm>): Change[] => toChanges({ ...data.form, ...over }, data);

const after = (sqm: Section[], changes: Change[]): Section => {
  const s = applied({ sqm }, changes)['sqm']?.[0];
  assert.ok(s !== undefined);
  return s;
};

test('a new queue is Fibre / Ethernet, not No compensation', () => {
  const data = load([]);
  assert.equal(data.form.link, 'ethernet');
  const q = after([], toChanges({ ...data.form, enabled: true, downloadMbit: '80', uploadMbit: '20' }, data));
  assert.equal(q['linklayer'], 'ethernet');
  assert.equal(q['overhead'], '44');
  assert.equal(q['tcMPU'], '84');
  assert.equal(load([q]).form.link, 'ethernet');
  // the shipped queue, with none: shown as it is, for the page to flag
  assert.equal(load([queue({ linklayer: 'none' })]).form.link, 'none');
  assert.equal(load([queue()]).form.link, 'none');
});

test('Fibre / Ethernet and DOCSIS count PPPoE’s header on the session’s own device; VDSL2 and ADSL already do', () => {
  // under PPPoE on the port CAKE counts the session's 8 bytes as the packet's;
  // on pppoe-wan it sees only the IP packet: the same count is 8 more there
  const extra: Record<LinkPreset, number> = { none: 0, ethernet: 8, docsis: 8, vdsl: 0, adsl: 0 };
  for (const [key, p] of Object.entries(linkPresets) as [LinkPreset, (typeof linkPresets)[LinkPreset]][]) {
    assert.equal(Number(presetOverhead(p, 'pppoe-wan')) - Number(presetOverhead(p, 'eth1')), extra[key], key);
    assert.equal(presetOverhead(p, 'eth1.911'), p.overhead, `${key} on a VLAN`);
  }
});

test('on PPPoE a new queue goes on the session, with its overhead there, connected or not', () => {
  for (const wan of ['pppoe', 'pppoeDown'] as const) {
    const data = load([], wan);
    assert.equal(data.pppoe, 'pppoe-wan', wan);
    assert.equal(data.wanDevice, 'pppoe-wan', wan);
    assert.equal(data.form.device, 'pppoe-wan', wan);
    const q = after([], toChanges({ ...data.form, enabled: true, downloadMbit: '80', uploadMbit: '20' }, data));
    assert.equal(q['interface'], 'pppoe-wan');
    assert.equal(q['overhead'], '52');
    assert.equal(q['tcMPU'], '84');
    assert.equal(load([q], wan).form.link, 'ethernet');
  }
  assert.equal(load([]).pppoe, undefined, 'DHCP: no session');
});

test('a queue on the port under PPPoE: flagged for the page, and moving it takes the preset’s figure there', () => {
  const sqm = [queue(ethernet)];
  const data = load(sqm, 'pppoe');
  // the page warns while the device isn't the session's
  assert.equal(data.form.device, 'eth1');
  assert.equal(data.pppoe, 'pppoe-wan');
  assert.equal(data.form.link, 'ethernet');
  assert.deepEqual(save(data, { device: 'pppoe-wan' }), [
    { op: 'set', config: 'sqm', section: 'wan', values: { interface: 'pppoe-wan', overhead: '52' } },
  ]);
  const moved = after(sqm, save(data, { device: 'pppoe-wan' }));
  assert.equal(load([moved], 'pppoe').form.link, 'ethernet');
  // VDSL2's figure is the same on both; custom figures stay as they are
  const vdsl = [queue({ linklayer: 'ethernet', overhead: '34', tcMPU: '68', iqdisc_opts: 'ptm', eqdisc_opts: 'ptm' })];
  assert.deepEqual(save(load(vdsl, 'pppoe'), { device: 'pppoe-wan' }), [
    { op: 'set', config: 'sqm', section: 'wan', values: { interface: 'pppoe-wan' } },
  ]);
  const custom = [queue({ linklayer: 'ethernet', overhead: '40' })];
  assert.deepEqual(save(load(custom, 'pppoe'), { device: 'pppoe-wan' }), [
    { op: 'set', config: 'sqm', section: 'wan', values: { interface: 'pppoe-wan' } },
  ]);
  // a queue without an interface under PPPoE: shown, and saved, on the session
  const bare = load([section('queue', 'wan', { enabled: '1', download: '80000', upload: '20000', ...ethernet })], 'pppoeDown');
  assert.equal(bare.form.device, 'pppoe-wan');
  assert.equal(after([section('queue', 'wan', {})], save(bare, { uploadMbit: '21' }))['interface'], 'pppoe-wan');
});

test('a preset is told by the device it’s on: the other device’s figure is near it', () => {
  const onSession = queue({ ...ethernet, interface: 'pppoe-wan', overhead: '52' });
  assert.deepEqual(presetOf(onSession, 'pppoe-wan'), { link: 'ethernet', near: undefined });
  assert.deepEqual(presetOf(onSession, 'eth1'), {
    link: 'custom',
    near: { preset: 'ethernet', gaps: ['overhead'], overhead: '52' },
  });
  assert.deepEqual(presetOf(queue(ethernet), 'pppoe-wan'), {
    link: 'custom',
    near: { preset: 'ethernet', gaps: ['overhead'], overhead: '44' },
  });
  // choosing it again writes the figure for where it is
  const data = load([queue({ ...ethernet, interface: 'pppoe-wan' })], 'pppoe');
  assert.equal(data.form.link, 'custom');
  assert.equal(after([queue({ ...ethernet, interface: 'pppoe-wan' })], save(data, { link: 'ethernet' }))['overhead'], '52');
});

test('an older preset (no mpu, no ptm) is near it, and choosing it again completes it', () => {
  // VDSL2 as an older version of the page wrote it: it showed as VDSL2, and choosing
  // VDSL2 again changed nothing, so it never got its mpu or ptm
  const sqm = [queue({ linklayer: 'ethernet', overhead: '34' })];
  const data = load(sqm);
  assert.equal(data.form.link, 'custom');
  assert.deepEqual(data.linkNear, { preset: 'vdsl', gaps: ['mpu', 'ptm'], overhead: '34' });
  const done = after(sqm, save(data, { link: 'vdsl' }));
  assert.equal(done['overhead'], '34');
  assert.equal(done['tcMPU'], '68');
  assert.equal(done['linklayer_advanced'], '1');
  assert.equal(done['iqdisc_opts'], 'ptm');
  assert.equal(done['eqdisc_opts'], 'ptm');
  assert.equal(load([done]).form.link, 'vdsl');
  assert.equal(load([done]).linkNear, undefined);
  // the others
  assert.deepEqual(load([queue({ linklayer: 'ethernet', overhead: '44' })]).linkNear, {
    preset: 'ethernet',
    gaps: ['mpu'],
    overhead: '44',
  });
  assert.deepEqual(load([queue({ linklayer: 'ethernet', overhead: '18' })]).linkNear, {
    preset: 'docsis',
    gaps: ['mpu'],
    overhead: '18',
  });
  assert.deepEqual(load([queue({ linklayer: 'ethernet', overhead: '34', tcMPU: '68' })]).linkNear, {
    preset: 'vdsl',
    gaps: ['ptm'],
    overhead: '34',
  });
  // ADSL never had more: it's ADSL
  assert.equal(load([queue({ linklayer: 'atm', overhead: '44' })]).form.link, 'adsl');
});

test('what a preset wouldn’t have isn’t near it', () => {
  for (const values of [
    { linklayer: 'ethernet', overhead: '44', tcMPU: '64' },
    { linklayer: 'ethernet', overhead: '40' },
    { ...ethernet, iqdisc_opts: 'ptm', eqdisc_opts: 'ptm' },
    { linklayer: 'atm', overhead: '44', tcMPU: '53' },
    // ptm in one direction only
    { linklayer: 'ethernet', overhead: '34', tcMPU: '68', iqdisc_opts: 'ptm' },
  ]) {
    const data = load([queue(values)]);
    assert.equal(data.form.link, 'custom', JSON.stringify(values));
    assert.equal(data.linkNear, undefined, JSON.stringify(values));
  }
  assert.equal(load([queue({ linklayer: 'none', iqdisc_opts: 'ptm', eqdisc_opts: 'ptm' })]).form.link, 'custom');
});

test('a preset is CAKE’s own compensation: tc’s size table or HTB’s isn’t it, and choosing it puts CAKE’s back', () => {
  for (const llam of ['tc_stab', 'htb_private']) {
    const sqm = [queue({ ...ethernet, linklayer_adaptation_mechanism: llam })];
    const data = load(sqm);
    assert.equal(data.form.link, 'custom', llam);
    assert.deepEqual(data.linkNear, { preset: 'ethernet', gaps: ['mechanism'], overhead: '44' }, llam);
    const changes = save(data, { link: 'ethernet' });
    assert.ok(
      changes.some((c) => c.op === 'unset' && c.options.includes('linklayer_adaptation_mechanism')),
      llam,
    );
    const done = after(sqm, changes);
    assert.equal(load([done]).form.link, 'ethernet', llam);
    // what sqm-scripts then gives CAKE: its own overhead and mpu, no stab in front
    const adv = advancedData(done, [], false, 'eth1');
    assert.equal(cakeArgs(adv.form, adv, 'up').join(' '), 'cake bandwidth 20000kbit overhead 44 mpu 84 diffserv3 nat besteffort');
  }
  // before: tc's table in front of CAKE and none of CAKE's own, or with HTB's no compensation at all
  const stab = advancedData(queue({ ...ethernet, linklayer_adaptation_mechanism: 'tc_stab' }), [], false, 'eth1');
  assert.match(cakeArgs(stab.form, stab, 'up').join(' '), /^stab .* cake bandwidth 20000kbit diffserv3/);
  const htb = advancedData(queue({ ...ethernet, linklayer_adaptation_mechanism: 'htb_private' }), [], false, 'eth1');
  assert.equal(cakeArgs(htb.form, htb, 'up').join(' '), 'cake bandwidth 20000kbit diffserv3 nat besteffort');
  // CAKE's own, named: the preset, and another preset leaves it
  for (const llam of ['default', 'cake']) {
    const sqm = [queue({ ...ethernet, linklayer_adaptation_mechanism: llam })];
    const data = load(sqm);
    assert.equal(data.form.link, 'ethernet', llam);
    assert.equal(after(sqm, save(data, { link: 'docsis' }))['linklayer_adaptation_mechanism'], llam);
  }
});

test('moving the queue for the Internet page: its interface, and a preset’s overhead there', () => {
  assert.deepEqual(queueMove(queue(ethernet), 'pppoe-wan'), { interface: 'pppoe-wan', overhead: '52' });
  assert.deepEqual(queueMove(queue({ ...ethernet, interface: 'pppoe-wan', overhead: '52' }), 'eth1'), {
    interface: 'eth1',
    overhead: '44',
  });
  assert.deepEqual(queueMove(queue({ linklayer: 'ethernet', overhead: '18', tcMPU: '64' }), 'pppoe-wan'), {
    interface: 'pppoe-wan',
    overhead: '26',
  });
  // the same figure on both, custom, near a preset, or none: only the interface
  for (const values of [
    { linklayer: 'ethernet', overhead: '34', tcMPU: '68', iqdisc_opts: 'ptm', eqdisc_opts: 'ptm' },
    { linklayer: 'ethernet', overhead: '40' },
    { linklayer: 'ethernet', overhead: '44' },
    { linklayer: 'none' },
    {},
  ]) {
    assert.deepEqual(queueMove(queue(values), 'pppoe-wan'), { interface: 'pppoe-wan' }, JSON.stringify(values));
  }
});

/** the note under Connection type for a queue with these options, as the page words it */
const note = (values: Record<string, string>, wan: keyof typeof wans = 'dhcp'): string => {
  const data = load([queue(values)], wan);
  assert.equal(data.form.link, 'custom', JSON.stringify(values));
  assert.ok(data.linkNear !== undefined, JSON.stringify(values));
  return linkNearText(data.linkNear, data.form.device);
};

test('near a preset: the note says what differs and what this page would set, in whole sentences with the figures', () => {
  const close = (label: string): string => `Custom settings, close to ${label}.`;
  const leave = (label: string): string =>
    `If that’s what you want, leave it. To use this page’s values, choose ${label} again and save.`;
  // the reported one: a queue on the session with the port's figure
  assert.equal(
    note({ ...ethernet, interface: 'pppoe-wan' }, 'pppoe'),
    'Custom settings, close to Fibre / Ethernet. ' +
      'The overhead is 44 bytes; for a PPPoE connection like yours this page would set 52. ' +
      'If that’s what you want, leave it. To use this page’s values, choose Fibre / Ethernet again and save.',
  );
  // the other way: the session's figure on the port, and DOCSIS's figures
  assert.equal(
    note({ ...ethernet, overhead: '52' }),
    `${close('Fibre / Ethernet')} ` +
      'The overhead is 52 bytes, the figure for PPPoE; for this connection this page would set 44. ' +
      leave('Fibre / Ethernet'),
  );
  assert.equal(
    note({ linklayer: 'ethernet', overhead: '18', tcMPU: '64', interface: 'pppoe-wan' }, 'pppoe'),
    `${close('Cable (DOCSIS)')} ` +
      'The overhead is 18 bytes; for a PPPoE connection like yours this page would set 26. ' +
      leave('Cable (DOCSIS)'),
  );
  assert.equal(
    note({ linklayer: 'ethernet', overhead: '26', tcMPU: '64' }),
    `${close('Cable (DOCSIS)')} ` +
      'The overhead is 26 bytes, the figure for PPPoE; for this connection this page would set 18. ' +
      leave('Cable (DOCSIS)'),
  );
  // each of the others alone
  assert.equal(
    note({ linklayer: 'ethernet', overhead: '44' }),
    `${close('Fibre / Ethernet')} No smallest packet size is set; this page would set 84 bytes. ${leave('Fibre / Ethernet')}`,
  );
  assert.equal(
    note({ linklayer: 'ethernet', overhead: '34', tcMPU: '68' }),
    `${close('VDSL2 (PTM)')} PTM isn’t set; this page would set it. ${leave('VDSL2 (PTM)')}`,
  );
  assert.equal(
    note({ ...ethernet, linklayer_adaptation_mechanism: 'tc_stab' }),
    `${close('Fibre / Ethernet')} It uses tc’s size table (set in LuCI); this page would use CAKE’s own. ${leave('Fibre / Ethernet')}`,
  );
  // two together, in the order they're listed
  assert.equal(
    note({ linklayer: 'ethernet', overhead: '34' }),
    `${close('VDSL2 (PTM)')} No smallest packet size is set; this page would set 68 bytes. ` +
      `PTM isn’t set; this page would set it. ${leave('VDSL2 (PTM)')}`,
  );
  assert.equal(
    note({ linklayer: 'ethernet', overhead: '44', interface: 'pppoe-wan' }, 'pppoe'),
    `${close('Fibre / Ethernet')} ` +
      'The overhead is 44 bytes; for a PPPoE connection like yours this page would set 52. ' +
      'No smallest packet size is set; this page would set 84 bytes. ' +
      leave('Fibre / Ethernet'),
  );
  assert.equal(
    note({ ...ethernet, overhead: '52', linklayer_adaptation_mechanism: 'htb_private' }),
    `${close('Fibre / Ethernet')} ` +
      'The overhead is 52 bytes, the figure for PPPoE; for this connection this page would set 44. ' +
      'It uses tc’s size table (set in LuCI); this page would use CAKE’s own. ' +
      leave('Fibre / Ethernet'),
  );
});

test('near a preset: the dropdown’s custom item names it; custom elsewhere says where to look', () => {
  const near = load([queue({ ...ethernet, interface: 'pppoe-wan' })], 'pppoe').linkNear;
  assert.equal(customLinkLabel(near), 'Custom (close to Fibre / Ethernet)');
  assert.equal(
    customLinkLabel(load([queue({ linklayer: 'ethernet', overhead: '34', tcMPU: '68' })]).linkNear),
    'Custom (close to VDSL2 (PTM))',
  );
  assert.equal(customLinkLabel(undefined), 'Custom: see Advanced');
});

test('the Advanced sheet fills in a preset’s overhead for the device the page shows, a queue with no interface saved too', () => {
  // no interface option: the page shows the internet connection's device (a PPPoE session's on PPPoE) and saves it
  const bare = section('queue', 'wan', {
    enabled: '1',
    download: '80000',
    upload: '20000',
    qdisc: 'cake',
    script: 'piece_of_cake.qos',
  });
  const fill = (q: Section, wan: keyof typeof wans, preset: LinkPreset): { device: string; overhead: string } => {
    const data = load([q], wan);
    assert.ok(data.queue !== undefined);
    // as the page hands it to the sheet
    const sheet = advancedData(data.queue, data.milkflint, data.pppoe !== undefined, data.form.device);
    return { device: sheet.device, overhead: fillLinkPreset(sheet.form, linkPresets[preset], sheet.device).overhead };
  };
  for (const wan of ['pppoe', 'pppoeDown'] as const) {
    assert.deepEqual(fill(bare, wan, 'ethernet'), { device: 'pppoe-wan', overhead: '52' }, wan);
    assert.deepEqual(fill(bare, wan, 'docsis'), { device: 'pppoe-wan', overhead: '26' }, wan);
  }
  assert.deepEqual(fill(bare, 'dhcp', 'ethernet'), { device: 'eth1', overhead: '44' });
  assert.deepEqual(fill(bare, 'dhcp', 'docsis'), { device: 'eth1', overhead: '18' });
  // an interface that's saved is the device, whatever the line: the port under PPPoE, the session on DHCP
  assert.deepEqual(fill(queue(), 'pppoe', 'ethernet'), { device: 'eth1', overhead: '44' });
  assert.deepEqual(fill(queue({ interface: 'pppoe-wan' }), 'dhcp', 'docsis'), { device: 'pppoe-wan', overhead: '26' });
  // the figures the presets have the same on both, and the rest of the form that comes with them
  assert.equal(fill(bare, 'pppoe', 'vdsl').overhead, '34');
  const vdsl = fillLinkPreset(advancedData(bare, [], false, 'eth1').form, linkPresets.vdsl, 'eth1');
  assert.deepEqual([vdsl.linklayer, vdsl.mpu, vdsl.down.ptm, vdsl.up.ptm], ['ethernet', '68', true, true]);
  const none = fillLinkPreset(vdsl, linkPresets.none, 'eth1');
  assert.deepEqual([none.linklayer, none.overhead, none.mpu, none.down.ptm, none.up.ptm], ['none', '0', '', false, false]);
});

test('a queue saved on a PPPoE session’s device makes the line PPPoE, wherever wan is; otherwise nothing changes', () => {
  // the line is told by the queue's saved interface too: the multi-queue rule counts the PPPoE threshold (500 Mbit/s),
  // and 'auto' is what the saved use_mq shows at 800 Mbit/s there (the Ethernet threshold, 1 Gbit/s, would show 'on')
  const speeds = { download: '800000', use_mq: '1' };
  // an internet interface made by hand under another name: wan is still DHCP on eth1
  const byHand = load([queue({ ...ethernet, ...speeds, interface: 'pppoe-WAN', overhead: '52' })], 'dhcp');
  assert.equal(byHand.pppoe, 'pppoe-WAN');
  assert.equal(byHand.form.multiQueue, 'auto');
  // the page's own picks stay: the device is the queue's, and the list's WAN is wan's
  assert.equal(byHand.form.device, 'pppoe-WAN');
  assert.equal(byHand.wanDevice, 'eth1');
  // a lower speed turns multi-queue off from 500 Mbit/s down on a PPPoE line, not on an Ethernet one
  const slower = save(byHand, { downloadMbit: '400' });
  assert.ok(slower.some((c) => c.op === 'set' && c.values['use_mq'] === '0'));
  // the same queue on the port, wan DHCP: not PPPoE, as before
  const onPort = load([queue({ ...ethernet, ...speeds })], 'dhcp');
  assert.equal(onPort.pppoe, undefined);
  assert.equal(onPort.form.multiQueue, 'on');
  assert.equal(
    save(onPort, { downloadMbit: '400' }).some((c) => c.op === 'set' && 'use_mq' in c.values),
    false,
  );
  // wan PPPoE with the queue kept on the port: wan's session, as before
  const kept = load([queue({ ...ethernet, ...speeds })], 'pppoe');
  assert.equal(kept.pppoe, 'pppoe-wan');
  assert.equal(kept.form.device, 'eth1');
  assert.equal(kept.form.multiQueue, 'auto');
  // wan PPPoE and the queue on another session's device: wan's still names the line
  assert.equal(load([queue({ ...ethernet, ...speeds, interface: 'pppoe-WAN' })], 'pppoe').pppoe, 'pppoe-wan');
  // no queue, or none with an interface: from wan only, and a new queue goes where it did
  assert.equal(load([], 'dhcp').pppoe, undefined);
  assert.equal(load([], 'dhcp').form.device, 'eth1');
  assert.equal(load([section('queue', 'wan', {})], 'dhcp').pppoe, undefined);
  assert.equal(load([], 'pppoe').form.device, 'pppoe-wan');
});
