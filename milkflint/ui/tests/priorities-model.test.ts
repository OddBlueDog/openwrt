import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  type PriorityData,
  priorityData,
  type PriorityForm,
  priorityFormSchema,
  toChanges,
} from '../src/features/priorities/model.ts';
import { backgroundRisk } from '../src/features/priorities/background-risk.ts';
import { priorityConflict } from '../src/features/sqm/managed.ts';
import { toChanges as sqmChanges } from '../src/features/sqm/model.ts';
import {
  anyDevice,
  deviceFor,
  deviceKey,
  matchesDevice,
  parseDeviceInput,
  priorityDevices,
} from '../src/features/priorities/priority-devices.ts';
import {
  bedrock,
  expandPreset,
  exportPresets,
  fromRule,
  importPresets,
  league,
  libraryProblem,
  newRule,
  portSummary,
  ruleProblem,
  rulesProblem,
} from '../src/features/priorities/priority-presets.ts';
import type { Change, Section } from '../src/lib/api/uci.ts';
import { applied, section } from './uci-fixture.ts';

const q = section('queue', 'wan', {
  interface: 'pppoe-wan',
  enabled: '1',
  qdisc: 'cake',
  script: 'piece_of_cake.qos',
  download: '250000',
  upload: '30000',
  use_mq: '1',
  overhead: '52',
  squash_ingress: '1',
  squash_dscp: '0',
  iqdisc_opts: 'nat dual-dsthost ingress diffserv8 nowash rtt 85ms',
  eqdisc_opts: 'nat dual-srchost ack-filter no-split-gso',
  custom: 'keep',
});
const milk = section('cake', 'cake', { multi_queue: 'on', rtt_track: '1' });
function load(sqm: Section[] = [q], milkflint: Section[] = [milk]): PriorityData {
  return priorityData({
    sqm,
    milkflint,
    wanDevice: 'pppoe-wan',
    wanProto: 'pppoe',
    devices: ['eth1', 'pppoe-wan'],
    firewall: [],
  });
}
function save(d: PriorityData, automatic: boolean): PriorityData {
  const changes = toChanges({ ...d.form, automatic }, d);
  const result = applied({ sqm: d.sqm.queue === undefined ? [] : [d.sqm.queue], milkflint: d.sqm.milkflint }, changes);
  return load(result['sqm'], result['milkflint']);
}

test('the single download queue shortcut keeps Background, enables priorities and leaves the upload override alone', () => {
  const original = Object.assign({}, q, { use_mq_egress: '1' });
  const data = load([original]);
  const draft = { ...data.form, automatic: true, multiQueue: 'off' as const };
  const result = applied({ sqm: [original], milkflint: data.sqm.milkflint }, toChanges(draft, data));
  const saved = load(result['sqm'], result['milkflint']);
  assert.equal(saved.sqm.queue?.['use_mq'], '0');
  assert.equal(saved.sqm.queue['use_mq_egress'], '1');
  assert.equal(saved.form.multiQueue, 'off');
  assert.equal(saved.sqm.form.restoreDscp, true);
  assert.equal(saved.sqm.form.prioritise, true);
  assert.equal(saved.form.downloads, 'background');
  assert.equal(saved.form.p2p, 'background');
  assert.equal(priorityConflict(saved.sqm), false);
  assert.deepEqual(toChanges(saved.form, saved), []);
  assert.equal(save(saved, false).form.multiQueue, 'off');
});

test('turning Fair share off survives saving priorities and later switching priorities off', () => {
  const on = save(load(), true);
  assert.equal(on.sqm.form.perDevice, true);
  const result = applied(
    { sqm: [on.sqm.queue ?? q], milkflint: on.sqm.milkflint },
    sqmChanges({ ...on.sqm.form, perDevice: false }, on.sqm),
  );
  const changed = load(result['sqm'], result['milkflint']);
  assert.equal(changed.sqm.form.perDevice, false);
  assert.equal(changed.form.automatic, true);
  assert.match(changed.sqm.iqdiscOpts ?? '', /diffserv4/);
  assert.doesNotMatch(changed.sqm.iqdiscOpts ?? '', /dual-dsthost/);
  assert.doesNotMatch(changed.sqm.eqdiscOpts ?? '', /dual-srchost/);
  assert.equal(save(changed, false).sqm.form.perDevice, false);
});

test('either switch alone installs Diffserv4 for uploads and downloads without manual queue edits', () => {
  const data = load();
  for (const automatic of [true, false]) {
    const draft = { ...data.form, automatic, custom: !automatic };
    const changes = toChanges(priorityFormSchema(data).parse(draft), data);
    const updated = applied({ sqm: [q], milkflint: [milk] }, changes);
    const active = load(updated['sqm'], updated['milkflint']);
    assert.equal(active.sqm.queue?.['script'], 'layer_cake.qos');
    assert.equal(active.sqm.iqdiscOpts, 'nat dual-dsthost ingress rtt 85ms diffserv4 wash');
    assert.equal(active.sqm.eqdiscOpts, 'nat dual-srchost ack-filter no-split-gso diffserv4');
    assert.equal(active.sqm.form.restoreDscp, true);
    assert.equal(priorityConflict(active.sqm), false);
    const off = toChanges({ ...active.form, automatic: false, custom: false }, active);
    const restored = applied(updated, off);
    assert.deepEqual(restored['sqm'], [q]);
    assert.deepEqual(
      restored['milkflint']?.find((s) => s['.name'] === 'cake'),
      milk,
    );
  }
});

test('default off, one save, no drift and exact rollback including LuCI overrides', () => {
  const d = load();
  assert.equal(d.form.automatic, false);
  assert.equal(priorityConflict(d.sqm), true);
  assert.deepEqual(toChanges(d.form, d), []);
  const on = save(d, true);
  assert.equal(on.form.p2p, 'background');
  assert.equal(on.form.downloads, 'background');
  assert.equal(on.sqm.form.prioritise, true);
  assert.equal(on.sqm.form.restoreDscp, true);
  assert.equal(priorityConflict(on.sqm), false);
  assert.equal(on.sqm.iqdiscOpts, 'nat dual-dsthost ingress rtt 85ms diffserv4 wash');
  assert.equal(on.sqm.eqdiscOpts, 'nat dual-srchost ack-filter no-split-gso diffserv4');
  assert.equal(on.sqm.squash.squash_ingress, '0');
  assert.equal(on.sqm.squash.squash_dscp, '1');
  assert.deepEqual(toChanges(on.form, on), []);
  const off = save(on, false);
  assert.deepEqual(off.sqm.queue, q);
  assert.deepEqual(
    off.sqm.milkflint.find((s) => s['.name'] === 'cake'),
    milk,
  );
  assert.deepEqual(toChanges(off.form, off), []);
});
test('intervening LuCI changes survive disabling and both detectors save independently', () => {
  const on = save(load(), true);
  const result = applied(
    { milkflint: on.sqm.milkflint },
    toChanges({ ...on.form, p2p: 'off', downloads: 'background', rules: [newRule('192.168.1.25')] }, on),
  );
  const changed = load(
    [
      Object.assign({}, on.sqm.queue ?? q, {
        iqdisc_opts: 'besteffort nowash',
        eqdisc_opts: 'nat dual-srchost diffserv4 rtt 25ms',
        squash_ingress: '1',
        upload: '15000',
      }),
    ],
    result['milkflint'],
  );
  assert.equal(changed.form.p2p, 'off');
  assert.equal(changed.form.downloads, 'background');
  const off = save(changed, false);
  assert.equal(off.sqm.iqdiscOpts, 'besteffort nowash');
  assert.equal(off.sqm.eqdiscOpts, 'nat dual-srchost rtt 25ms');
  assert.equal(off.sqm.squash.squash_ingress, '1');
  assert.equal(off.sqm.form.uploadMbit, '15');
  assert.deepEqual(off.form.rules, [newRule('192.168.1.25')]);
});
test('preset and exceptions validate ports, address families and service requirements', () => {
  const preset = newRule('02:00:00:00:00:25', true);
  assert.equal(preset.ports6, '19133');
  assert.equal(ruleProblem(preset), undefined);
  assert.notEqual(ruleProblem({ ...preset, protocol: 'tcp' }), undefined);
  assert.notEqual(ruleProblem({ ...preset, ports: '1-65535' }), undefined);
  assert.notEqual(ruleProblem({ ...preset, ports6: '65536' }), undefined);
  const normal = newRule('2001:db8::1');
  assert.notEqual(ruleProblem({ ...normal, subnet: '192.168.1.1/24' }), undefined);
  assert.equal(ruleProblem({ ...normal, priority: 'background' }), undefined);
  assert.notEqual(ruleProblem({ ...normal, priority: 'video' }), undefined);
  const d = load();
  assert.equal(priorityFormSchema(d).safeParse({ ...d.form, automatic: true, rules: [newRule()] }).success, false);
});
test('invalid settings are never silently replaced by a blank rule list', () => {
  const d = load([q], [milk, section('priorities', 'priorities', { enabled: '1', rules: 'broken' })]);
  assert.equal(priorityFormSchema(d).safeParse(d.form).success, false);
  assert.equal(priorityFormSchema(d).safeParse({ ...d.form, automatic: false, custom: false }).success, true);
});

test('malformed priority options cannot be applied as if absent, and pausing both remains possible', () => {
  for (const option of [
    'automatic',
    'custom',
    'trust_devices',
    'trust_exceptions',
    'watch_priority',
    'rules',
    'p2p',
    'downloads',
    'p2p_min_peers',
    'p2p_min_kbit',
  ]) {
    const s = section('priorities', 'priorities', { enabled: '1', automatic: '1', custom: '1', [option]: ['0'] });
    const data = load([q], [milk, s]);
    const schema = priorityFormSchema(data);
    assert.equal(schema.safeParse({ ...data.form, automatic: true, custom: true }).success, false, option);
    assert.equal(schema.safeParse({ ...data.form, automatic: false, custom: false }).success, true, option);
  }
});

test('saved rule and trust JSON must fit the worker limits before any whitespace is removed', () => {
  for (const [key, limit] of [
    ['rules', 16384],
    ['trust_exceptions', 4096],
  ] as const) {
    for (const excess of [0, 1]) {
      const raw = '[]'.padEnd(limit + excess);
      const s = section('priorities', 'priorities', { enabled: '1', automatic: '1', custom: '1', [key]: raw });
      const data = load([q], [milk, s]);
      assert.equal(priorityFormSchema(data).safeParse(data.form).success, excess === 0, key);
    }
  }
});

test('source addresses and ports are independent filters with explicit Any device selection', () => {
  const r = { ...newRule(anyDevice, true), ports: '', ports6: '', sourcePorts: '30000-30010' };
  assert.equal(ruleProblem(r), undefined);
  assert.equal(portSummary(r), 'from 30000-30010 to any port');
  assert.equal(ruleProblem({ ...r, device: '192.168.1.0/24', subnet: '198.51.100.0/24', ports: '443' }), undefined);
  assert.equal(ruleProblem({ ...r, device: '2001:db8:1::/64', subnet: '2001:db8:2::/64' }), undefined);
  assert.equal(ruleProblem({ ...r, device: '02:00:00:00:00:42', subnet: '2001:db8::/48' }), undefined);
  for (const device of ['', '*', '192.168.1.0/33', '2001:db8::/129', '192.168.1.5/xx']) {
    assert.notEqual(ruleProblem({ ...r, device }), undefined, device);
  }
  for (const sourcePorts of ['', '1-65535', '0', '65536', '12-1', '1-2-3', '44; return']) {
    assert.notEqual(ruleProblem({ ...r, sourcePorts }), undefined, sourcePorts);
  }
  assert.notEqual(ruleProblem({ ...newRule(anyDevice), priority: 'voice', sourcePorts: '123' }), undefined);
  assert.match(ruleProblem({ ...r, device: '192.168.1.0/24', subnet: '2001:db8::/64' }) ?? '', /IP version/);
  assert.match(ruleProblem({ ...r, device: '2001:db8::/64', subnet: '198.51.100.0/24' }) ?? '', /IP version/);
  assert.equal(ruleProblem({ ...newRule(anyDevice), sourcePorts: '65535' }), undefined);
});

test('subnet selection masks host bits and deduplicates equivalent CIDRs without accepting a blank wildcard', () => {
  assert.deepEqual(parseDeviceInput('192.168.1.89/26,192.168.1.64/26 FD00:0::12/64 fd00::/64', []).add, [
    '192.168.1.64/26',
    'fd00::/64',
  ]);
  assert.equal(deviceKey('2001:db8:1:ffff::1/57'), '2001:db8:1:ff80::/57');
  assert.equal(deviceKey('2001:db8::1/128'), '2001:db8::1');
  assert.equal(deviceKey('192.0.2.33/32'), '192.0.2.33');
  assert.deepEqual(parseDeviceInput('192.168.1.0/24,invalid', []).add, []);
  assert.notEqual(parseDeviceInput('any', []).error, undefined);
  assert.notEqual(expandPreset(league, [anyDevice, '192.168.1.1'], []).error, undefined);
  const rules = expandPreset(league, [anyDevice], []).value;
  assert.ok(rules);
  assert.deepEqual(
    rules.map((r) => [r.device, r.ports, r.preset]),
    [
      ['any', '5000-5500', true],
      ['any', '7000-8000', true],
    ],
  );
  assert.notEqual(expandPreset(league, [anyDevice], rules).error, undefined);
});

test('source ports travel with a preset while source addresses only travel with saved rules', () => {
  const original = {
    ...newRule('192.168.1.0/24'),
    name: 'Calls',
    protocol: 'udp' as const,
    priority: 'voice' as const,
    sourcePorts: '50000-50019',
    ports: '3478-3481',
  };
  const preset = fromRule(original);
  const file = exportPresets([preset]);
  assert.ok(!file.includes(original.device));
  assert.deepEqual(importPresets(file, []).value, [preset]);
  assert.notEqual(importPresets(file.replace('50000-50019', '50000-65536'), []).error, undefined);
  const additions = expandPreset(preset, ['192.168.1.12/24', '2001:db8::/64'], [original]).value;
  assert.ok(additions);
  assert.deepEqual(
    additions.map((r) => [r.device, r.sourcePorts]),
    [['2001:db8::/64', '50000-50019']],
  );
  const second = fromRule({ ...original, sourcePorts: '50020-50039' });
  assert.equal(libraryProblem([{ ...preset, services: [...preset.services, ...second.services] }]), undefined);
  assert.equal(expandPreset(second, [original.device], [original]).value?.length, 1);
  const rules = [original, ...additions, { ...original, device: anyDevice }];
  const d = load();
  const form = { ...d.form, custom: true, presets: [preset], rules };
  assert.equal(priorityFormSchema(d).safeParse(form).success, true);
  const saved = applied({ sqm: [q], milkflint: [milk] }, toChanges(form, d));
  const reloaded = load(saved['sqm'], saved['milkflint']);
  assert.deepEqual(reloaded.form.rules, rules);
  assert.deepEqual(reloaded.form.presets, [preset]);
  assert.deepEqual(toChanges(reloaded.form, reloaded), []);
});

const newQueue = { enabled: true, downloadMbit: '100', uploadMbit: '20' };

test('a queue made while priorities are on sorts by mark, and goes back to a usable Simple setup', () => {
  const alone = save(load([], []), true);
  // on without Smart Queue: nothing of sqm's is written, and no queue is named
  assert.equal(alone.sqm.queue, undefined);
  const options = alone.sqm.milkflint.find((x) => x['.name'] === 'priorities');
  assert.deepEqual([options?.['enabled'], options?.['queue'], options?.['restore']], ['1', undefined, undefined]);
  assert.deepEqual(toChanges(alone.form, alone), []);
  // then Smart Queue, from its own page
  const made = applied({ sqm: [], milkflint: alone.sqm.milkflint }, sqmChanges({ ...alone.sqm.form, ...newQueue }, alone.sqm));
  const data = load(made['sqm'], made['milkflint']);
  assert.equal(data.sqm.queue?.['script'], 'layer_cake.qos');
  assert.match(data.sqm.iqdiscOpts ?? '', /diffserv4 wash$/);
  assert.equal(data.sqm.form.restoreDscp, true);
  assert.equal(priorityConflict(data.sqm), false);
  assert.equal(data.sqm.priorities.attached, true);
  assert.deepEqual(toChanges(data.form, data), []);
  assert.deepEqual(sqmChanges(data.sqm.form, data.sqm), []);
  const off = save(data, false);
  assert.equal(off.sqm.queue?.['qdisc'], 'cake');
  assert.equal(off.sqm.queue['script'], 'piece_of_cake.qos');
  assert.equal(off.sqm.form.restoreDscp, false);
  assert.equal(off.sqm.form.downloadMbit, '100');
  assert.equal(off.sqm.form.uploadMbit, '20');
  assert.equal(off.sqm.form.ackFilter, 'on');
  assert.equal(off.sqm.form.perDevice, true);
});

test('whichever page is saved first, the queue and its settings end up the same', () => {
  const both = (first: 'priorities' | 'queue'): PriorityData => {
    const queue = (d: PriorityData): PriorityData => {
      const r = applied({ sqm: [], milkflint: d.sqm.milkflint }, sqmChanges({ ...d.sqm.form, ...newQueue }, d.sqm));
      return load(r['sqm'], r['milkflint']);
    };
    return first === 'queue' ? save(queue(load([], [])), true) : queue(save(load([], []), true));
  };
  const a = both('priorities');
  const b = both('queue');
  assert.deepEqual(a.sqm.queue, b.sqm.queue);
  for (const d of [a, b]) {
    assert.equal(priorityConflict(d.sqm), false);
    assert.equal(d.sqm.form.restoreDscp, true);
    assert.equal(d.sqm.priorities.issue, undefined);
  }
  // and turning priorities off leaves the same plain queue
  assert.deepEqual(save(a, false).sqm.queue, save(b, false).sqm.queue);
});

test('turning Smart Queue off and on again keeps both features’ settings', () => {
  const on = save(load(), true);
  const flip = (d: PriorityData, enabled: boolean): PriorityData => {
    const r = applied({ sqm: [d.sqm.queue ?? q], milkflint: d.sqm.milkflint }, sqmChanges({ ...d.sqm.form, enabled }, d.sqm));
    return load(r['sqm'], r['milkflint']);
  };
  const off = flip(on, false);
  assert.equal(off.form.automatic, true);
  assert.equal(off.sqm.form.enabled, false);
  // priorities switched off meanwhile puts the resting queue back as it was
  const rested = save(off, false);
  assert.equal(rested.sqm.queue?.['script'], 'piece_of_cake.qos');
  assert.equal(rested.sqm.queue['enabled'], '0');
  const again = flip(off, true);
  assert.deepEqual(again.sqm.queue, on.sqm.queue);
  assert.equal(priorityConflict(again.sqm), false);
  // saved the other way round
  const back = save(flip(rested, true), true);
  assert.deepEqual(back.sqm.queue, on.sqm.queue);
});

test('a queue removed in LuCI doesn’t stop priorities, and what named it goes with the next save', () => {
  const on = save(load(), true);
  const gone = load([], on.sqm.milkflint);
  assert.equal(gone.sqm.priorities.issue, undefined);
  assert.equal(gone.form.automatic, true);
  const edited = applied({ sqm: [], milkflint: gone.sqm.milkflint }, toChanges({ ...gone.form, p2p: 'off' }, gone));
  const saved = edited['milkflint']?.find((x) => x['.name'] === 'priorities');
  assert.deepEqual([saved?.['queue'], saved?.['interface'], saved?.['restore']], [undefined, undefined, undefined]);
  assert.equal(saved?.['p2p'], 'off');
});

test('the line speed for large downloads: saved in kbit/s, read back, checked and taken out again', () => {
  const on = save(load([], []), true);
  const line = (d: PriorityData): unknown => d.sqm.milkflint.find((x) => x['.name'] === 'priorities')?.['line_down'];
  assert.equal(on.form.lineMbit, '');
  assert.equal(line(on), undefined);
  const step = (d: PriorityData, lineMbit: string): PriorityData => {
    const r = applied({ sqm: [], milkflint: d.sqm.milkflint }, toChanges({ ...d.form, lineMbit }, d));
    return load([], r['milkflint']);
  };
  const set = step(on, '452.5');
  assert.equal(line(set), '452500');
  assert.equal(set.form.lineMbit, '452.5');
  assert.deepEqual(toChanges(set.form, set), []);
  assert.equal(line(step(set, '')), undefined);
  const schema = priorityFormSchema(on);
  for (const bad of ['0', 'fast', '-5', '10001', '1,5'])
    assert.deepEqual(
      schema.safeParse({ ...on.form, lineMbit: bad }).error?.issues.map((i) => i.path[0]),
      ['lineMbit'],
      bad,
    );
  assert.equal(schema.safeParse({ ...on.form, lineMbit: '10000' }).success, true);
  // nothing is checked while both switches are off
  assert.equal(schema.safeParse({ ...on.form, automatic: false, custom: false, lineMbit: 'fast' }).success, true);
});

test('repair and rollback treat wash, Diffserv and RTT as independent LuCI choices', () => {
  const on = save(load(), true);
  const changed = load(
    [Object.assign({}, on.sqm.queue ?? q, { iqdisc_opts: 'nat rtt 70ms diffserv4 nowash' })],
    on.sqm.milkflint,
  );
  assert.equal(priorityConflict(changed.sqm), true);
  assert.equal(save(changed, false).sqm.iqdiscOpts, 'nat rtt 70ms nowash diffserv8');
  const repaired = applied(
    { sqm: [changed.sqm.queue ?? q], milkflint: changed.sqm.milkflint },
    toChanges({ ...changed.form, repair: true }, changed),
  );
  const repairedData = load(repaired['sqm'], repaired['milkflint']);
  assert.equal(repairedData.sqm.iqdiscOpts, 'nat rtt 70ms diffserv4 wash');
  assert.equal(save(repairedData, false).sqm.iqdiscOpts, 'nat rtt 70ms nowash diffserv8');
});

test('named rules and multi-service presets persist separately through save, disable, re-enable and deletion', () => {
  const on = save(load(), true);
  const named = { ...newRule('192.168.1.10', true), name: 'Desk 🎮' };
  const rules = [named];
  const presets = [fromRule(named), { ...league, name: 'Two ranges' }];
  const result = applied(
    { sqm: [on.sqm.queue ?? q], milkflint: on.sqm.milkflint },
    toChanges({ ...on.form, rules, presets }, on),
  );
  const data = load(result['sqm'], result['milkflint']);
  assert.deepEqual(data.form.rules, rules);
  assert.deepEqual(data.form.presets, presets);
  assert.deepEqual(toChanges(data.form, data), []);
  const again = save(save(data, false), true);
  assert.deepEqual(again.form.presets, presets);
  const deleted = applied({ milkflint: again.sqm.milkflint }, toChanges({ ...again.form, presets: [] }, again));
  const after = load([again.sqm.queue ?? q], deleted['milkflint']);
  assert.deepEqual(after.form.presets, []);
  assert.deepEqual(after.form.rules, rules);
});

test('League uses the two documented game ranges for each selected device', () => {
  const devices = ['192.168.1.3', '02:00:00:00:aa:bb', '02:00:00:00:AA:BB'];
  const rules = expandPreset(league, devices, []).value;
  assert.ok(rules);
  assert.deepEqual(
    rules.map((r) => [r.device, r.ports]),
    devices.slice(0, 2).flatMap((d) => [
      [d, '5000-5500'],
      [d, '7000-8000'],
    ]),
  );
  assert.ok(
    rules.every(
      (r) => r.preset === true && r.protocol === 'udp' && r.priority === 'gaming' && r.enabled && r.name === league.name,
    ),
  );
  assert.ok(
    expandPreset(
      league,
      devices,
      rules.map((r) => ({ ...r, enabled: false })),
    ).error !== undefined,
  );
  assert.equal(expandPreset(league, ['192.168.1.3', 'invalid'], []).value, undefined);
  assert.ok(expandPreset(league, [], []).error !== undefined);
  assert.ok(
    expandPreset(
      league,
      ['192.168.1.10'],
      Array.from({ length: 63 }, () => newRule('192.168.1.11')),
    ).error !== undefined,
  );
  const added = expandPreset(bedrock, ['2001:db8::1'], rules).value;
  assert.equal(added?.[0]?.ports6, '19133');
});

test('export and import keep service settings and leave the device, enable state and applied rules behind', () => {
  const original = { ...newRule('02:00:00:00:00:88', true), enabled: false, name: 'Home game' };
  const preset = fromRule(original);
  const file = exportPresets([preset]);
  for (const key of [original.device, 'enabled', 'device', 'hits']) assert.ok(!file.includes(key));
  const imported = importPresets(file, []);
  assert.deepEqual(imported.value, [preset]);
  assert.ok(importPresets(file, [preset]).error !== undefined);
  const other = { ...league, name: 'HOME GAME' };
  const merged = importPresets(file, [other]);
  assert.equal(merged.value?.[0]?.name, 'Home game (2)');
  assert.equal(other.name, 'HOME GAME');
  const applied = expandPreset(preset, ['192.168.1.80', '192.168.1.81'], []).value;
  assert.ok(applied);
  preset.name = 'Renamed';
  for (const service of preset.services) service.ports = '321';
  assert.ok(applied.every((r) => r.name === 'Home game' && r.ports === '19132' && r.enabled));
});

test('import rejects oversized files, invalid or unsafe service shapes and duplicate names atomically', () => {
  const preset = fromRule({ ...newRule('', true), name: 'Play' });
  const invalid: unknown[] = [
    { ...preset, name: '  ' },
    { ...preset, name: 'a'.repeat(65) },
    { ...preset, name: 'A\nB' },
    { ...preset, name: league.name },
    { ...preset, services: [] },
    { ...preset, services: [...preset.services, ...preset.services] },
    ...[
      { priority: 'bad' },
      { ports: '' },
      { ports: '0' },
      { ports: '1-65535' },
      { ports: '65536' },
      { ports6: '12-1' },
      { sourcePorts: '80-20' },
      { sourcePorts: 80 },
      { subnet: '2001:db8::/129' },
      { protocol: 'tcp' },
      { device: '192.168.1.1' },
      { enabled: true },
    ].map((patch) => ({ ...preset, services: [{ ...preset.services[0], ...patch }] })),
  ];
  const existing = [{ ...bedrock, name: 'Mine' }];
  const source = (items: unknown[], version = 1): string =>
    JSON.stringify({ format: 'milkflint-priorities', version, presets: items });
  for (const s of [
    'invalid',
    ' '.repeat(65537),
    source([preset], 2),
    source([preset, { ...preset, name: 'play' }]),
    ...invalid.map((x) => source([{ ...preset, name: 'Good' }, x])),
  ]) {
    assert.ok(importPresets(s, existing).error !== undefined, s.slice(0, 200));
  }
  assert.equal(existing.length, 1);
  assert.ok(
    libraryProblem([
      { ...preset, services: Array.from({ length: 17 }, (_, i) => ({ ...newRule('', true), ports: String(i + 1) })) },
    ]) !== undefined,
  );
});

test('invalid saved libraries cannot be silently overwritten and rule limits count UTF-8 bytes', () => {
  for (const presets of ['bad', '{}', ['[]']]) {
    const d = load([q], [milk, section('priorities', 'priorities', { enabled: '1', presets })]);
    assert.equal(priorityFormSchema(d).safeParse(d.form).success, false);
    assert.equal(priorityFormSchema(d).safeParse({ ...d.form, automatic: false, custom: false }).success, true);
  }
  const rules = Array.from({ length: 64 }, () => ({ ...newRule('192.168.1.1'), name: '音'.repeat(64) }));
  assert.ok(JSON.stringify(rules).length < 16384);
  assert.ok(rulesProblem(rules)?.includes('16 KiB') === true);
});

test('known device selection groups IPv4 and IPv6, finds names and retains a fallback for unnamed devices', () => {
  const devices = priorityDevices(
    new Map([
      ['192.168.1.10', { mac: '02:00:00:00:00:01' }],
      ['fd00:0::10', { mac: '02:00:00:00:00:AA', name: 'Game PC' }],
      ['192.168.1.33', { mac: '02:00:00:00:00:aa' }],
      ['192.168.1.99', { mac: '' }],
    ]),
  );
  assert.equal(devices.length, 2);
  const pc = devices[0];
  assert.ok(pc);
  assert.deepEqual(pc.ips, ['192.168.1.33', 'fd00::10']);
  assert.equal(pc.name, 'Game PC');
  assert.equal(deviceFor(devices, 'FD00::10'), pc);
  assert.equal(deviceFor(devices, '02-00-00-00-00-AA'), pc);
  assert.equal(devices[1]?.name, undefined);
  for (const s of ['game', '00-00-aa', '168.1.33', 'fd00::10']) assert.equal(matchesDevice(pc, s), true);
  assert.equal(matchesDevice(pc, 'office'), false);
});

test('a rule on an address behind a repeater is called by the device there, not by the repeater', () => {
  const repeater = '02:aa:00:00:00:01';
  const devices = priorityDevices(
    new Map([
      ['192.168.1.50', { mac: repeater, name: 'Hall' }],
      ['192.168.1.60', { mac: repeater, name: 'Hall', leasedTo: { mac: '02:bb:00:00:00:02', name: 'Server' } }],
      // one that gave no name isn't given the repeater's
      ['192.168.1.61', { mac: repeater, name: 'Hall', leasedTo: { mac: '02:bb:00:00:00:03' } }],
    ]),
  );
  assert.deepEqual(
    [repeater, '192.168.1.50', '192.168.1.60', '192.168.1.61'].map((a) => deviceFor(devices, a)?.name),
    ['Hall', 'Hall', 'Server', undefined],
  );
});

test('manual additions deduplicate, reject invalid batches intact and accept pasted lists', () => {
  const selected = ['02:00:00:00:00:aa'];
  assert.deepEqual(parseDeviceInput('02-00-00-00-00-AA,192.168.1.34\nFD00:0::1,fd00::1', selected).add, [
    '192.168.1.34',
    'fd00::1',
  ]);
  assert.match(parseDeviceInput('02:00:00:00:00:AA', selected).error ?? '', /already/);
  assert.deepEqual(parseDeviceInput('192.168.1.34,broken', selected).add, []);
  assert.match(parseDeviceInput('192.168.1.34,broken', selected).error ?? '', /broken/);
  assert.deepEqual(parseDeviceInput('02-00-00-00-00-BB', selected).add, ['02:00:00:00:00:bb']);
});

test('custom only, both, automatic only, custom only again and final rollback share one queue snapshot', () => {
  const switchTo = (data: PriorityData, custom: boolean, automatic: boolean, first = false): PriorityData => {
    const f = {
      ...data.form,
      custom,
      automatic,
      ...(first
        ? {
            rules: [newRule('192.168.1.52', true)],
            presets: [{ ...league, name: 'My preset' }],
          }
        : {}),
    };
    assert.equal(priorityFormSchema(data).safeParse(f).success, true);
    const updated = applied({ sqm: [data.sqm.queue ?? q], milkflint: data.sqm.milkflint }, toChanges(f, data));
    const next = load(updated['sqm'], updated['milkflint']);
    assert.equal(next.form.custom, custom);
    assert.equal(next.form.automatic, automatic);
    assert.equal(next.form.rules[0]?.device, '192.168.1.52');
    assert.equal(next.form.presets[0]?.name, 'My preset');
    assert.deepEqual(toChanges(next.form, next), []);
    return next;
  };
  const manual = switchTo(load(), true, false, true);
  const sectionOf = (d: PriorityData) => d.sqm.milkflint.find((s) => s['.name'] === 'priorities');
  assert.equal(sectionOf(manual)?.['automatic'], '0');
  assert.equal(sectionOf(manual)?.['enabled'], '1');
  const both = switchTo(manual, true, true);
  const auto = switchTo(both, false, true);
  assert.equal(sectionOf(auto)?.['custom'], '0');
  const again = switchTo(auto, true, false);
  assert.equal(sectionOf(again)?.['restore'], sectionOf(manual)?.['restore']);
  assert.deepEqual(manual.sqm.queue, again.sqm.queue);
  const off = switchTo(again, false, false);
  assert.equal(sectionOf(off)?.['enabled'], '0');
  assert.deepEqual(off.sqm.queue, q);
  assert.deepEqual(
    off.sqm.milkflint.find((s) => s['.name'] === 'cake'),
    milk,
  );
});

test('legacy enabled configurations keep their previous automatic and manual behaviour', () => {
  const d = load(
    [q],
    [milk, section('priorities', 'priorities', { enabled: '1', rules: JSON.stringify([newRule('192.168.1.50')]) })],
  );
  assert.equal(d.form.automatic, true);
  assert.equal(d.form.custom, true);
  assert.equal(d.form.rules.length, 1);
});

test('an inactive switch ignores and preserves invalid settings belonging to it', () => {
  for (const automatic of [true, false]) {
    const bad = automatic ? { rules: 'bad' } : { downloads: 'bad' };
    const data = load([q], [milk, section('priorities', 'priorities', { enabled: '1', custom: '1', automatic: '1', ...bad })]);
    const f = { ...data.form, automatic, custom: !automatic };
    assert.equal(priorityFormSchema(data).safeParse(data.form).success, false);
    assert.equal(priorityFormSchema(data).safeParse(f).success, true);
    const saved = applied({ sqm: [q], milkflint: data.sqm.milkflint }, toChanges(f, data));
    const options = saved['milkflint']?.find((s) => s['.name'] === 'priorities');
    assert.equal(options?.[automatic ? 'rules' : 'downloads'], 'bad');
  }
});

test('both detectors default to Background on first use and respect saved options independently', () => {
  const fresh = load();
  assert.equal(fresh.form.automatic, false);
  const saved = save(fresh, true).sqm.milkflint.find((x) => x['.name'] === 'priorities');
  assert.ok(saved);
  assert.equal(saved['p2p'], 'background');
  assert.equal(saved['downloads'], 'background');
  for (const values of [{ p2p: 'observe', downloads: 'off' }, { downloads: 'observe' }, { p2p: 'off' }]) {
    const initial = load([q], [milk, section('priorities', 'priorities', { enabled: '0', ...values })]);
    const reactivated = save(initial, true);
    assert.equal(reactivated.form.p2p, values.p2p ?? 'background');
    assert.equal(reactivated.form.downloads, values.downloads ?? 'background');
  }
});

test('trust exceptions, alert preference and marked services survive save, disable and re-enable', () => {
  const d = load();
  assert.equal(d.form.trustDevices, true);
  assert.equal(d.form.watchPriority, true);
  const trustExceptions = ['02:00:00:00:00:11', '192.168.1.70', 'fd12::77'];
  const rules = [0, 46, 63].map((matchDscp) => ({ ...newRule('any'), matchDscp }));
  const values = {
    ...d.form,
    automatic: true,
    custom: true,
    watchPriority: false,
    trustDevices: false,
    trustExceptions,
    rules,
  };
  assert.equal(priorityFormSchema(d).safeParse(values).success, true);
  const next = applied({ sqm: [q], milkflint: [milk] }, toChanges(values, d));
  const saved = load(next['sqm'], next['milkflint']);
  assert.deepEqual(toChanges(saved.form, saved), []);
  const changed = applied(next, toChanges({ ...saved.form, automatic: false, custom: false }, saved));
  const disabled = load(changed['sqm'], changed['milkflint']);
  for (const entry of [saved, disabled, save(disabled, true)]) {
    assert.equal(entry.form.trustDevices, false);
    assert.equal(entry.form.watchPriority, false);
    assert.deepEqual(entry.form.trustExceptions, trustExceptions);
    assert.deepEqual(entry.form.rules, rules);
  }
  for (const invalid of [
    ['any'],
    ['192.168.0.0/24'],
    ['fd12::1', 'fd12:0::1'],
    ['bad'],
    Array.from({ length: 65 }, (_, i) => '192.168.1.' + String(i)),
  ]) {
    assert.equal(priorityFormSchema(d).safeParse({ ...values, trustExceptions: invalid }).success, false);
  }
  for (const options of [{ trust_exceptions: '{}' }, { trust_devices: 'yes' }, { watch_priority: '-1' }]) {
    const broken = load([q], [milk, section('priorities', 'priorities', options)]);
    assert.equal(priorityFormSchema(broken).safeParse(values).success, false);
  }
});

test('all 64 DSCP values are distinct preset filters and round-trip without a device', () => {
  for (let matchDscp = 0; matchDscp < 64; matchDscp++) {
    const r = { ...newRule('192.168.1.10'), name: 'Existing mark', matchDscp };
    const preset = fromRule(r);
    const raw = exportPresets([preset]);
    assert.equal(raw.includes(r.device), false);
    assert.deepEqual(importPresets(raw, []).value, [preset]);
    assert.equal(expandPreset(preset, [r.device], [newRule(r.device)]).value?.[0]?.matchDscp, matchDscp);
    assert.notEqual(expandPreset(preset, [r.device], [r]).error, undefined);
  }
  for (const matchDscp of [-1, 64, 0.5, NaN]) assert.notEqual(ruleProblem({ ...newRule('any'), matchDscp }), undefined);
  assert.notEqual(ruleProblem({ ...newRule('any', true), matchDscp: 46 }), undefined);
});
test('marks kept for Wi-Fi by hand, in Simple mode, are still kept after trying the priorities', () => {
  const plain = section('queue', 'wan', {
    interface: 'pppoe-wan',
    enabled: '1',
    qdisc: 'cake',
    script: 'piece_of_cake.qos',
    download: '250000',
    upload: '30000',
    iqdisc_opts: 'nat dual-dsthost ingress',
    eqdisc_opts: 'nat dual-srchost',
  });
  const step = (d: PriorityData, changes: Change[]): PriorityData => {
    const result = applied({ sqm: [d.sqm.queue ?? plain], milkflint: d.sqm.milkflint }, changes);
    return load(result['sqm'], result['milkflint']);
  };
  const before = load([plain]);
  const kept = step(before, sqmChanges({ ...before.sqm.form, restoreDscp: true }, before.sqm));
  assert.deepEqual([kept.sqm.form.prioritise, kept.sqm.form.restoreDscp], [false, true]);
  const on = step(kept, toChanges({ ...kept.form, automatic: true }, kept));
  assert.deepEqual([on.sqm.form.prioritise, on.sqm.form.restoreDscp], [true, true]);
  const off = step(on, toChanges({ ...on.form, automatic: false }, on));
  assert.deepEqual([off.sqm.form.prioritise, off.sqm.form.restoreDscp], [false, true]);
  assert.deepEqual(off.sqm.queue, kept.sqm.queue);
});

test('a Simple queue that already keeps devices’ priorities, with Diffserv4 set in LuCI, comes back as it was', () => {
  const simple = section('queue', 'eth1', {
    enabled: '1',
    interface: 'eth1',
    download: '500000',
    upload: '50000',
    qdisc: 'cake',
    script: 'piece_of_cake.qos',
    qdisc_advanced: '1',
    qdisc_really_really_advanced: '1',
    linklayer: 'ethernet',
    overhead: '44',
    tcMPU: '84',
    iqdisc_opts: 'nat dual-dsthost ingress rtt 50ms diffserv4',
    eqdisc_opts: 'nat dual-srchost ack-filter rtt 50ms diffserv4',
  });
  const cake = section('cake', 'cake', { dscp_restore: '1', rtt_track: '1', rwnd_clamp: '1' });
  const read = (sqm: Section[], milkflint: Section[]): PriorityData =>
    priorityData({ sqm, milkflint, wanDevice: 'eth1', wanProto: 'dhcp', devices: ['eth0', 'eth1'], firewall: [] });
  const step = (d: PriorityData, form: PriorityForm): PriorityData => {
    const result = applied(
      { sqm: d.sqm.queue === undefined ? [] : [d.sqm.queue], milkflint: d.sqm.milkflint },
      toChanges(form, d),
    );
    return read(result['sqm'] ?? [], result['milkflint'] ?? []);
  };
  const d = read([simple], [cake]);
  assert.equal(d.sqm.form.prioritise, false);
  assert.equal(d.sqm.form.restoreDscp, true);
  // untouched, and with an unrelated setting changed: nothing of priorities is written
  assert.deepEqual(toChanges(d.form, d), []);
  assert.equal(
    sqmChanges({ ...d.sqm.form, uploadMbit: '40' }, d.sqm).some((c) => 'section' in c && c.section === 'priorities'),
    false,
  );
  const on = step(d, { ...d.form, custom: true });
  assert.equal(on.sqm.queue?.['script'], 'layer_cake.qos');
  assert.equal(on.sqm.squash.squash_ingress, '0');
  assert.equal(priorityConflict(on.sqm), false);
  assert.deepEqual(toChanges(on.form, on), []);
  const off = step(on, { ...on.form, custom: false });
  assert.deepEqual(off.sqm.queue, simple);
  assert.deepEqual(
    off.sqm.milkflint.find((s) => s['.name'] === 'cake'),
    cake,
  );
  assert.equal(off.sqm.form.restoreDscp, true);
  assert.deepEqual(toChanges(off.form, off), []);
});
test('sqm’s stock queue is no conflict before the first save; an option chosen in LuCI is, and so is the stock one once on', () => {
  const stock = (values: Record<string, string> = {}): Section =>
    section('queue', 'eth1', {
      enabled: '1',
      interface: 'eth1',
      download: '170000',
      upload: '20000',
      qdisc: 'cake',
      script: 'piece_of_cake.qos',
      qdisc_advanced: '0',
      squash_dscp: '1',
      squash_ingress: '1',
      ...values,
    });
  assert.equal(priorityConflict(load([stock()], []).sqm), false);
  assert.equal(priorityConflict(load([stock({ squash_dscp: '0' })], []).sqm), true);
  assert.equal(priorityConflict(load([stock({ iqdisc_opts: 'diffserv3' })], []).sqm), true);
  const on = save(load([stock()], []), true);
  assert.equal(priorityConflict(on.sqm), false);
  assert.equal(priorityConflict(load([Object.assign({}, on.sqm.queue, { squash_ingress: '1' })], on.sqm.milkflint).sqm), true);
});
test('switching off puts back what was there, and keeps LuCI’s advanced switches for options changed while on', () => {
  const plain = section('queue', 'eth1', {
    enabled: '1',
    interface: 'eth1',
    download: '170000',
    upload: '20000',
    qdisc: 'cake',
    script: 'piece_of_cake.qos',
  });
  const d = load([plain], []);
  const on = save(d, true);
  assert.equal(on.sqm.queue?.['qdisc_advanced'], '1');
  const provider = load([Object.assign({}, plain, { script: 'layer_cake.qos', squash_ingress: '0' })], []);
  const managed = save(provider, true);
  const kept = save(managed, false).sqm;
  assert.deepEqual([kept.form.prioritise, kept.form.restoreDscp], [true, false]);
  assert.equal(kept.squash.squash_ingress, '0');
  // off with nothing else changed: the queue exactly as it was, advanced switches gone again
  assert.deepEqual(save(on, false).sqm.queue, plain);
  // an option set while on (as the page's latency target, or LuCI): it stays, and so do the switches that show it
  const edited = load(
    [Object.assign({}, on.sqm.queue, { iqdisc_opts: `${String(on.sqm.queue['iqdisc_opts'])} rtt 30ms` })],
    on.sqm.milkflint,
  );
  const off = save(edited, false);
  assert.equal(off.sqm.queue?.['script'], 'piece_of_cake.qos');
  assert.equal(off.sqm.iqdiscOpts, 'rtt 30ms');
  assert.equal(off.sqm.queue['qdisc_advanced'], '1');
  assert.equal(off.sqm.queue['qdisc_really_really_advanced'], '1');
  // a script chosen in LuCI since stays as chosen
  const luci = load([Object.assign({}, on.sqm.queue, { script: 'simplest.qos' })], on.sqm.milkflint);
  assert.equal(save(luci, false).sqm.form.prioritise, false);
  assert.equal(save(luci, false).sqm.queue?.['script'], 'simplest.qos');
  // a queue that prioritised and kept priorities before: both stay on
  const was = load([Object.assign({}, plain, { script: 'layer_cake.qos' })], [section('cake', 'cake', { dscp_restore: '1' })]);
  const stays = save(save(was, true), false).sqm.form;
  assert.deepEqual([stays.prioritise, stays.restoreDscp], [true, true]);
  // the worker wants qdisc cake by name: taken away since, it's a conflict to repair
  const unnamed: Section = { ...on.sqm.queue };
  Reflect.deleteProperty(unnamed, 'qdisc');
  assert.equal(priorityConflict(load([unnamed], on.sqm.milkflint).sqm), true);
});
test('a swarm’s size and pace: the usual ones unwritten, others saved in the worker’s units, and checked', () => {
  const on = save(load(), true);
  assert.equal(on.form.p2pPeers, '10');
  assert.equal(on.form.p2pMinMbit, '2');
  const s = (d: PriorityData): Section | undefined => d.sqm.milkflint.find((x) => x['.name'] === 'priorities');
  assert.equal(s(on)?.['p2p_min_peers'], undefined);
  assert.equal(s(on)?.['p2p_min_kbit'], undefined);
  const step = (d: PriorityData, form: PriorityForm): PriorityData => {
    const result = applied(
      { sqm: d.sqm.queue === undefined ? [] : [d.sqm.queue], milkflint: d.sqm.milkflint },
      toChanges(form, d),
    );
    return load(result['sqm'], result['milkflint']);
  };
  const changed = step(on, { ...on.form, p2pPeers: '16', p2pMinMbit: '0.5' });
  assert.equal(s(changed)?.['p2p_min_peers'], '16');
  assert.equal(s(changed)?.['p2p_min_kbit'], '500');
  assert.equal(changed.form.p2pPeers, '16');
  assert.equal(changed.form.p2pMinMbit, '0.5');
  assert.deepEqual(toChanges(changed.form, changed), []);
  // back to the usual: the options go
  const usual = step(changed, { ...changed.form, p2pPeers: '10', p2pMinMbit: '2' });
  assert.equal(s(usual)?.['p2p_min_peers'], undefined);
  assert.equal(s(usual)?.['p2p_min_kbit'], undefined);
  // out of range, or not a number: the field says so and nothing saves
  const errors = (form: PriorityForm): string[] =>
    priorityFormSchema(on)
      .safeParse(form)
      .error?.issues.map((i) => String(i.path[0])) ?? [];
  assert.deepEqual(errors({ ...on.form, p2pPeers: '2' }), ['p2pPeers']);
  assert.deepEqual(errors({ ...on.form, p2pPeers: '10.5' }), ['p2pPeers']);
  assert.deepEqual(errors({ ...on.form, p2pMinMbit: '0' }), ['p2pMinMbit']);
  assert.deepEqual(errors({ ...on.form, p2pMinMbit: 'fast' }), ['p2pMinMbit']);
  const paused = { ...on.form, p2p: 'off' as const, p2pPeers: '2', p2pMinMbit: 'fast' };
  assert.deepEqual(errors(paused), []);
  assert.equal(step(on, paused).form.p2pPeers, on.form.p2pPeers);
  assert.equal(step(on, paused).form.p2pMinMbit, on.form.p2pMinMbit);
  assert.deepEqual(errors({ ...on.form, p2pPeers: '100', p2pMinMbit: '1000' }), []);
  // a value put in the config by hand that the worker would refuse: said, not replaced
  const broken = load(
    on.sqm.queue === undefined ? [] : [on.sqm.queue],
    on.sqm.milkflint.map((x) => (x['.name'] === 'priorities' ? Object.assign({}, x, { p2p_min_peers: 'many' }) : x)),
  );
  assert.equal(
    priorityFormSchema(broken)
      .safeParse(broken.form)
      .error?.issues.some((i) => i.path[0] === 'rules'),
    true,
  );
});
test('Background warning follows the queue, detector choices and active custom rules', () => {
  const data = load();
  const queue = (over: Partial<PriorityData['sqm']['form']>, pppoe = false): PriorityData['sqm'] => ({
    ...data.sqm,
    pppoe: pppoe ? 'pppoe-wan' : undefined,
    form: { ...data.sqm.form, enabled: true, downloadMbit: '500', ...over },
  });
  const f = { ...data.form, automatic: true, multiQueue: 'auto' as const };
  assert.equal(backgroundRisk(f, queue({})), false);
  assert.equal(backgroundRisk(f, queue({}, true)), true);
  assert.equal(backgroundRisk(f, queue({ downloadMbit: '1000' })), true);
  assert.equal(backgroundRisk({ ...f, multiQueue: 'off' }, queue({}, true)), false);
  assert.equal(backgroundRisk({ ...f, multiQueue: 'off' }, queue({}, true), true), true);
  assert.equal(backgroundRisk({ ...f, automatic: false, multiQueue: 'off' }, queue({}, true), true), false);
  assert.equal(backgroundRisk({ ...f, p2p: 'observe', downloads: 'off' }, queue({}, true)), false);
  assert.equal(backgroundRisk(f, queue({ enabled: false }, true)), false);
  const rule = { ...newRule('192.168.1.10'), priority: 'background' as const };
  const custom = { ...f, automatic: false, custom: true, rules: [rule] };
  assert.equal(backgroundRisk(custom, queue({}, true)), true);
  assert.equal(backgroundRisk({ ...custom, rules: [{ ...rule, enabled: false }] }, queue({}, true)), false);
  assert.equal(backgroundRisk({ ...custom, custom: false }, queue({}, true)), false);
});
