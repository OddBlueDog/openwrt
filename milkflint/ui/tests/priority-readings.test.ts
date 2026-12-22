import assert from 'node:assert/strict';
import { test } from 'node:test';
import { comparableWaits, comparisonSettings, type SavedRun } from '../src/features/priorities/priority-comparison.ts';
import { priorityStatus } from '../src/features/priorities/api.ts';
import { priorityData } from '../src/features/priorities/model.ts';
import { priorityMap } from '../src/features/priorities/priority-match.ts';
import { newRule } from '../src/features/priorities/priority-presets.ts';
import { type PriorityReadings, readLan } from '../src/features/priorities/priority-readings.ts';
import { readQueues } from '../src/features/sqm/priority-readings.ts';
import { ruleActivity, matchActivity } from '../src/features/priorities/priority-history.ts';
import { backgroundCount, priorityIssue, restoration } from '../src/features/priorities/priority-diagnostics.ts';
import { settle } from '../src/features/sqm/priority-diagnostics.ts';
import { evidence, observe, report, startWatch } from '../src/features/priorities/priority-watch.ts';
import { nextStreak } from '../src/features/sqm/priority-load.ts';
import { queueLabel } from '../src/features/sqm/priority-figures.ts';
import type { CakeQdisc } from '../src/lib/api/stats.ts';
import { section } from './uci-fixture.ts';

const rule = {
  ...newRule('02:00:00:01:02:03'),
  name: 'Family TV',
  protocol: 'tcp' as const,
  subnet: '10.1.0.0/16',
  ports: '443',
  priority: 'video' as const,
};
const config = {
  sqm: [
    section('queue', 'wan', {
      enabled: '1',
      interface: 'eth1',
      download: '800',
      upload: '0',
      qdisc: 'cake',
      script: 'layer_cake.qos',
      iqdisc_opts: 'diffserv4 wash',
      eqdisc_opts: 'diffserv4',
      squash_ingress: '0',
    }),
  ],
  milkflint: [
    section('cake', 'cake', { dscp_restore: '1' }),
    section('priorities', 'priorities', { enabled: '1', automatic: '0', custom: '1', rules: JSON.stringify([rule]) }),
  ],
  firewall: [],
  devices: ['eth1'],
  wanDevice: 'eth1',
  wanProto: 'dhcp',
};
const data = priorityData(config);
function lan(at: number, hits: number, generation = 'first') {
  return {
    at,
    ...priorityStatus.parse({
      classifier_state: 'active',
      generation,
      detector_state: 'unavailable',
      counters_ok: true,
      hits: { rule_0: hits, rule_2: 0 },
    }),
  };
}
function queue(i: number): CakeQdisc {
  return {
    kind: 'cake',
    handle: '1:',
    dev: 'ifb4eth1',
    options: { bandwidth: 100000, diffserv: 'diffserv4', wash: true },
    bytes: 180000 * i,
    tins: Array.from({ length: 4 }, (_, n) => ({
      sent_bytes: n === 2 ? i * 5000 : 0,
      backlog_bytes: 0,
      avg_delay_us: 500,
      peak_delay_us: 1100,
      target_us: 3000,
    })),
  };
}
function tick(i: number, previous?: PriorityReadings): PriorityReadings {
  return {
    version: 1,
    saving: false,
    lan: readLan(previous?.lan, lan(2000 * i + 100, 10000 + i), 'Ready'),
    queues: readQueues(previous?.queues, data.sqm, 2000 * i, [queue(i)], 'Ready'),
  };
}

test('historical totals, disabled positions, zero, partial bytes and stale or unsafe counters', () => {
  const first = readLan(undefined, { ...lan(0, 10000), bytes: { rule_0: 0 } }, 'Ready');
  assert.ok(first.history);
  assert.equal(ruleActivity(first.history, 0)?.rate, undefined);
  assert.equal(ruleActivity(first.history, 1), undefined);
  const next = readLan(first, { ...lan(2500, 10160), bytes: { rule_0: 0 } }, 'Ready');
  assert.ok(next.history);
  assert.deepEqual(ruleActivity(next.history, 0), { hits: 10160, bytes: 0, age: 0, rate: 64 });
  assert.equal(ruleActivity(next.history, 2)?.rate, 0);
  assert.equal(matchActivity(next.history, 'rule_0').bps, 0);
  assert.equal(matchActivity(next.history, 'all').bps, undefined);
  const noBytes = readLan(next, lan(4500, 10160), 'Ready');
  assert.ok(noBytes.history);
  assert.equal(ruleActivity(noBytes.history, 0)?.age, 2);
  // last seen at 2.5 s: gone from the five minutes kept
  const late = readLan(noBytes, lan(302500, 10160), 'Ready');
  assert.ok(late.history);
  assert.equal(ruleActivity(late.history, 0)?.age, undefined);
  for (const n of [-1, Number.MAX_SAFE_INTEGER + 1, 1.5]) {
    const bad = readLan(first, lan(2500, n), 'Ready');
    assert.ok(bad.history);
    assert.equal(ruleActivity(bad.history, 0), undefined);
    assert.equal(bad.history.latest, undefined);
  }
  assert.equal(readLan(first, lan(300, 10010), 'Ready').history?.latest, undefined);
  assert.equal(readLan(first, lan(5001, 10010), 'Ready').history?.latest, undefined);
});

test('counter failures, drafts and worker identity cannot reassign a saved position', () => {
  const first = readLan(undefined, lan(0, 10), 'Ready');
  const current = readLan(first, lan(2000, 12), 'Ready');
  for (const pause of [
    readLan(current, lan(2000, 12), 'Updates paused'),
    readLan(current, lan(2000, 12), 'Unsaved changes'),
    readLan(current, { ...lan(4000, 13), counters_ok: false }, 'Ready'),
    readLan(current, { ...lan(4000, 13), classifier_state: 'uncertain', generation: null }, 'Ready'),
  ]) {
    assert.equal(pause.history, undefined);
    const back = readLan(pause, lan(5000, 9000), 'Ready');
    assert.equal(back.history?.latest, undefined);
    assert.equal(readLan(back, lan(7000, 9001), 'Ready').history?.latest?.packets['rule_0'], 1);
  }
  const changed = readLan(current, lan(4000, 50000, 'second'), 'Ready');
  assert.equal(changed.changed, true);
  assert.equal(readLan(changed, lan(6000, 50001, 'second'), 'Ready').history, undefined);
  assert.equal(readLan(undefined, lan(8000, 50002, 'second'), 'Ready').history?.latest, undefined);
  assert.equal(current.state, 'Ready', 'detector failure alone does not invalidate counters');
});

test('the installation this page’s own save brings is a new baseline, and any other change still pauses', () => {
  // The answer read straight after a save still names the old installation.
  const old = readLan(undefined, lan(0, 10, 'old'), 'Ready', true, true);
  assert.equal(old.generation, 'old');
  // The worker is between installations for a moment.
  const between = readLan(old, { ...lan(2000, 10, 'old'), classifier_state: 'uncertain', generation: null }, 'Ready', true, true);
  assert.equal(between.state, 'Paused');
  assert.equal(between.changed, false);
  const installed = readLan(between, lan(4000, 0, 'new'), 'Ready', true, true);
  assert.equal(installed.changed, false);
  assert.equal(installed.state, 'Ready');
  assert.equal(installed.generation, 'new');
  assert.equal(installed.good, 4000);
  // Counters start again with the installation: no rate across it.
  assert.equal(installed.history?.latest, undefined);
  assert.equal(readLan(installed, lan(6000, 3, 'new'), 'Ready', true, true).history?.latest?.packets['rule_0'], 3);
  // Outside the moment after a save the same sequence is someone else’s change.
  const elsewhere = readLan(old, lan(4000, 0, 'new'), 'Ready');
  assert.equal(elsewhere.changed, true);
  assert.equal(elsewhere.state, 'Paused');
  // A change already flagged is not released by a later save’s grace.
  assert.equal(readLan(elsewhere, lan(6000, 1, 'third'), 'Ready', true, true).changed, true);
  // An installation that cannot be named is never taken as a baseline.
  const unnamed = readLan(old, { ...lan(4000, 0), generation: '' }, 'Ready', true, true);
  assert.equal(unnamed.generation, 'old');
  assert.notEqual(unnamed.state, 'Ready');
});

test('mode and wash checks use fresh evidence across the full grace period', () => {
  const issue = { action: 'settings' as const, evidence: 'single class' };
  let state = settle(undefined, 0, [issue]);
  state = settle(state, 10000, [issue]);
  assert.deepEqual(state.confirmed, []);
  for (const t of [12000, 14000, 16000, 18000, 20000]) state = settle(state, t, [issue]);
  assert.deepEqual(state.confirmed, [issue]);
  assert.deepEqual(settle(state, 22000, []).confirmed, []);
  const bad: CakeQdisc = { ...queue(1), options: { diffserv: 'besteffort', wash: false }, tins: [{}] };
  let q = readQueues(undefined, data.sqm, 0, [bad], 'Ready');
  assert.equal(queueLabel(data.sqm, q, 'Upload'), 'Off');
  assert.equal(queueLabel(data.sqm, q, 'Download'), 'Single class');
  for (let i = 1; i <= 5; i++) q = readQueues(q, data.sqm, i * 2000, [bad], 'Ready');
  assert.equal(q.settling?.confirmed.length, 2);
  const paused = readQueues(q, data.sqm, 12000, [], 'Unavailable');
  assert.equal(paused.settling, undefined);
  assert.equal(queueLabel(data.sqm, paused, 'Download'), 'Unavailable');
  assert.equal(readQueues(paused, data.sqm, 14000, [bad], 'Ready').lines.Download?.latest, undefined);
  const legacy = priorityStatus.parse({ hits: { rule_0: 0 } });
  assert.equal(restoration(data, legacy, undefined), 'Configured');
  const kernel = priorityStatus.parse({ hits: {}, dscp_learn: true, dscp_restore: true });
  assert.equal(restoration(data, kernel, undefined), 'Enabled in kernel');
  assert.equal(restoration(data, kernel, q.lines.Download?.source), 'Disabled');
  assert.equal(restoration(data, { ...kernel, dscp_learn: false }, undefined), 'Disabled');
  assert.equal(priorityStatus.safeParse({ hits: {}, dscp_restore: 'Y' }).success, false);
  assert.equal(priorityStatus.safeParse({ hits: {}, dscp_restore: null }).success, true);
});

test('without Smart Queue, the worker says what gives downloads their mark back', () => {
  const alone = priorityData({ ...config, sqm: [], milkflint: config.milkflint.slice(1) });
  const status = (over: object) => priorityStatus.parse({ hits: {}, dscp_learn: false, dscp_restore: false, ...over });
  const router = status({ queue: 'off', restored: 'router' });
  assert.equal(restoration(alone, router, undefined), 'Restored for your network');
  for (const restored of ['nowhere', 'retrying'])
    assert.equal(restoration(alone, status({ queue: 'off', restored }), undefined), 'Disabled');
  // an older worker, or one that hasn't answered, claims nothing
  assert.equal(restoration(alone, status({}), undefined), 'Unknown');
  assert.equal(restoration(alone, undefined, undefined), 'Unknown');
  // the kernel's switches are Smart Queue's: off is no fault without it
  const quiet = { lines: { Download: undefined, Upload: undefined }, settling: undefined };
  for (const restored of ['router', 'nowhere', 'retrying'])
    assert.equal(priorityIssue(false, quiet, status({ queue: 'off', restored })), undefined);
  assert.equal(priorityIssue(false, quiet, status({ queue: 'sorted', restored: 'queue' }))?.action, 'settings');
  assert.equal(priorityIssue(true, quiet, router)?.action, 'refresh');
});

test('a 30 second watch excludes earlier matches, uses independent baselines and freezes a redacted result', () => {
  let r = tick(0);
  const first = startWatch(1000, 1);
  assert.equal(observe(first, r, 0, 2), first);
  let watch = first;
  for (let i = 1; i <= 16; i++) {
    const next = tick(i, r);
    watch = observe(watch, { ...r, queues: next.queues }, 0, 2);
    watch = observe(watch, next, 0, 2);
    assert.equal(observe(watch, next, 0, 2), watch);
    r = next;
  }
  assert.equal(watch.phase, 'Complete');
  assert.equal(watch.result.matches?.packets, 14);
  assert.equal(watch.result.matches.seconds, 28);
  assert.equal(watch.result.Download?.seconds, 30);
  assert.equal(watch.result.Download.busy.highest, 500);
  assert.equal(watch.result.Upload, undefined);
  assert.equal(watch.result.overlap, 28);
  assert.equal(observe(watch, tick(17, r), 0, 2), watch);
  const copy = report(0, rule, watch.result, 'Configured', watch, false);
  assert.doesNotMatch(copy, /Family|TV|02:00|10\.1|443|eth1/);
  assert.match(copy, /Rule #1 · TCP/);
  assert.match(copy, /14 outgoing matches/);
  assert.match(copy, /Download · all devices/);
  assert.match(copy, /Upload · all devices · No complete readings/);
  const silent = evidence(r, 2, priorityMap.video.tin);
  assert.equal(silent.matches?.packets, 0);
  assert.equal(silent.Download?.rate, 20000);
  const matched = evidence({ ...r, queues: readQueues(r.queues, data.sqm, 34000, [], 'Ready') }, 0, 2);
  assert.equal(matched.matches?.packets, 16);
  assert.equal(matched.Download, undefined);
});

test('an interrupted watch keeps only earlier complete samples and can start again', () => {
  const a = tick(1, tick(0)),
    b = tick(2, a);
  const active = observe(observe(startWatch(1000, 1), a, 0, 2), b, 0, 2);
  assert.equal(active.result.matches?.packets, 1);
  for (const changed of [
    { ...b, version: 2 },
    { ...b, saving: true },
    { ...b, lan: readLan(b.lan, lan(6100, 0), 'Ready') },
    { ...b, lan: readLan(b.lan, lan(6100, 10000, 'new'), 'Ready') },
    { ...b, queues: readQueues(b.queues, data.sqm, 6000, [queue(0)], 'Ready') },
    { ...b, queues: readQueues(b.queues, data.sqm, 6000, [], 'Updates paused') },
    tick(6, b),
  ]) {
    const w = observe(active, changed, 0, 2);
    assert.equal(w.phase, 'Interrupted');
    assert.equal(w.result, active.result);
    assert.equal(w.gaps, 1);
    assert.equal(observe(w, tick(7), 0, 2), w);
  }
  const restarted = observe(startWatch(4150, 1), tick(3, b), 0, 2);
  assert.equal(restarted.result.matches, undefined);
  assert.equal(restarted.gaps, 0);
});
test('warnings need a positive target and expire on lost coverage or inactivity', () => {
  const a = nextStreak(undefined, 0.8, 2, 201, 100, false);
  const b = nextStreak(a, 0.95, 2, 201, 100, false);
  const c = nextStreak(b, 0.9, 2, 201, 100, false);
  assert.equal(c?.warning, true);
  for (const target of [undefined, 0, -1]) assert.equal(nextStreak(c, 1, 2, 201, target, true), undefined);
  assert.equal(nextStreak(c, undefined, 2, 201, 100, true), undefined);
  assert.equal(nextStreak(c, 1, 2, undefined, 100, true), undefined);
});

test('mixed detectors require positive treatment evidence for the observed service', () => {
  const transfer = { device: '192.168.0.22', count: 1, bytes: 100, p2p: 0, downloads: 1, background: 1 };
  const form = { ...data.form, automatic: true, p2p: 'background' as const, downloads: 'observe' as const };
  assert.equal(backgroundCount(transfer, form), undefined);
  const configured = { ...form, downloads: 'background' as const };
  assert.equal(backgroundCount({ ...transfer, background: 0 }, configured), undefined);
  assert.equal(backgroundCount(transfer, configured), 1);
  assert.equal(backgroundCount({ ...transfer, p2p: 1, downloads: 0 }, form), 1);
});

test('a queue reset immediately after the watch baseline interrupts even before its first delta', () => {
  const a = tick(1, tick(0));
  const start = observe(startWatch(1000, 1), a, 0, 2);
  const bad = { ...a, queues: readQueues(a.queues, data.sqm, 4000, [queue(0)], 'Ready') };
  assert.equal(observe(start, bad, 0, 2).phase, 'Interrupted');
});

test('a counter error does not refresh WAN evidence, and an unavailable WAN cannot grant or deny LAN matches', () => {
  const r = tick(1, tick(0));
  const queues = readQueues(r.queues, data.sqm, r.queues.at, [], 'Updates paused');
  assert.equal(evidence({ ...r, queues }, 0, 2).matches?.packets, 1);
  assert.equal(evidence({ ...r, queues }, 0, 2).Download, undefined);
  const lanFailure = readLan(r.lan, { ...lan(4100, 500), counters_ok: false }, 'Ready');
  const snapshot = evidence({ ...r, lan: lanFailure }, 0, 2);
  assert.equal(snapshot.matches, undefined);
  assert.equal(snapshot.Download?.rate, 20000);
  assert.equal(r.queues.good, 2000);
});

test('compare separate runs only with like class, load, limits, queue count and sample coverage', () => {
  let current = tick(0);
  for (let i = 1; i <= 10; i++) current = tick(i, current);
  const result = evidence(current, 0, 2);
  const first: SavedRun = { tin: 2, evidence: result, note: 'playback', settings: comparisonSettings(data) };
  const second: SavedRun = { ...first, evidence: { ...result } };
  assert.deepEqual(comparableWaits(first, second, 'Download'), [500, 500]);
  assert.equal(comparableWaits(first, second, 'Upload'), undefined);
  assert.equal(comparableWaits(first, first, 'Download'), undefined);
  assert.equal(comparableWaits(first, { ...second, tin: 3 }, 'Download'), undefined);
  assert.equal(comparableWaits(first, { ...second, settings: 'Offload off' }, 'Download'), undefined);
  const line = result.Download;
  assert.ok(line);
  for (const patch of [
    { limit: 6000 },
    { use: 0.65 },
    { seconds: 13 },
    { queues: 3 },
    { busy: { ...line.busy, highest: undefined } },
  ]) {
    const changed: SavedRun = { ...second, evidence: { ...result, Download: { ...line, ...patch } } };
    assert.equal(comparableWaits(first, changed, 'Download'), undefined);
  }
});

test('readLan preserves reference identity across WAN-only ticks while editing or paused', () => {
  const sample = lan(2000, 12);
  const ready = readLan(undefined, sample, 'Ready');
  const dirty = readLan(ready, sample, 'Unsaved changes');
  assert.equal(readLan(dirty, sample, 'Unsaved changes'), dirty);
  const paused = readLan(ready, undefined, 'Paused', false);
  assert.equal(readLan(paused, undefined, 'Paused', false), paused);
  const bad = { ...sample, counters_ok: false };
  const unavailable = readLan(ready, bad, 'Ready');
  assert.equal(readLan(unavailable, bad, 'Ready'), unavailable);
});
