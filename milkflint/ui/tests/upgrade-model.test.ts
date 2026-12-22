// What the Upgrade page works out of the router's answer: what starts picked,
// what a choice adds up to and whether it fits, and what stays behind.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  askText,
  downloaded,
  exactly,
  firstPicks,
  groupsOf,
  leftBehind,
  picksOf,
  problemText,
  reasonText,
  shortName,
  shortOf,
  sizeOf,
  sumUp,
  tally,
  worthShowing,
} from '../src/features/upgrade/model.ts';
import { last, pkg, plan, ready, transfer } from './upgrade-fixtures.ts';

const names = (set: ReadonlySet<string>): string[] => [...set].sort();
const none = new Map<string, boolean>();

test('what can come along unchanged starts picked; a choice or an impossible one doesn’t', () => {
  assert.deepEqual(names(firstPicks(plan(), null)), ['htop', 'mosquitto', 'rsync']);
});

test('the first picks stop where the room does, and go on with smaller ones', () => {
  const small = plan({ room: { memory: 10_000_000, storage: 1_300_000 } });
  // htop (400 kB) and mosquitto with its library (800 kB) fit, rsync doesn't any more
  assert.deepEqual(names(firstPicks(small, null)), ['htop', 'mosquitto']);
  const tiny = plan({ room: { memory: 120_000, storage: 50_000_000 } });
  assert.deepEqual(names(firstPicks(tiny, null)), ['htop']);
  assert.deepEqual(names(firstPicks(plan({ room: { memory: 0, storage: 0 } }), null)), []);
});

test('after a reload the picks are the ones the download was started with', () => {
  assert.deepEqual(names(firstPicks(plan(), transfer({ tagged: 'done', htop: 'failed' }))), ['htop', 'tagged']);
  // one that can't be had any more since the image was looked at again isn't picked
  const gone = plan({ packages: [pkg('htop', { state: 'unavailable', reason: 'not_in_feeds', next: null })] });
  assert.deepEqual(names(firstPicks(gone, transfer({ htop: 'done' }))), []);
});

test('the user’s changes go on top, and only for what can be had', () => {
  const edits = new Map([
    ['htop', false],
    ['tagged', true],
    ['kmod-old', true],
    ['nano', true],
    ['stranger', true],
  ]);
  assert.deepEqual(names(picksOf(plan(), null, edits)), ['mosquitto', 'rsync', 'tagged']);
});

test('going on with some of them leaves out every other one, whoever picked it', () => {
  const before = transfer({ htop: 'done', rsync: 'failed', tagged: 'done' });
  assert.deepEqual(names(picksOf(plan(), before, exactly(plan(), ['htop', 'tagged']))), ['htop', 'tagged']);
  assert.deepEqual(names(picksOf(plan(), null, exactly(plan(), ['tagged']))), ['tagged']);
  assert.deepEqual(names(picksOf(plan(), before, exactly(plan(), []))), []);
});

test('a file two packages need counts once, downloaded and installed', () => {
  assert.deepEqual(sizeOf(plan(), new Set(['mosquitto', 'rsync'])), { files: 3, download: 550_000, storage: 1_800_000 });
  assert.deepEqual(sizeOf(plan(), new Set()), { files: 0, download: 0, storage: 0 });
  // what's in the firmware or can't be had takes nothing
  assert.deepEqual(sizeOf(plan(), new Set(['nano', 'kmod-old'])), { files: 0, download: 0, storage: 0 });
});

test('memory and storage each have their limit, and just fitting fits', () => {
  const size = { files: 1, download: 100, storage: 400 };
  const room = (memory: number, storage: number) => plan({ room: { memory, storage } });
  assert.equal(shortOf(room(100, 400), size), undefined);
  assert.equal(shortOf(room(99, 400), size), 'memory');
  assert.equal(shortOf(room(100, 399), size), 'storage');
});

test('every package is in one group', () => {
  const p = plan({ packages: [...plan().packages, pkg('nobody-knows', { state: 'unknown', reason: 'feed', next: null })] });
  const g = groupsOf(p);
  const all = [g.offered, g.ask, g.out, g.unknown, g.included].map((list) => list.map((x) => x.name));
  assert.deepEqual(all, [['htop', 'mosquitto', 'rsync'], ['tagged'], ['kmod-old'], ['nobody-knows'], ['nano']]);
  assert.equal(all.flat().length, p.packages.length);
});

test('only a finished download of exactly what’s picked is ready to install', () => {
  const here = ready({ stage: 'downloaded', transfer: transfer({ htop: 'done', rsync: 'done' }) });
  assert.equal(downloaded(here, new Set(['htop', 'rsync'])), true);
  assert.equal(downloaded(here, new Set(['htop'])), false);
  assert.equal(downloaded(here, new Set(['htop', 'rsync', 'tagged'])), false);
  assert.equal(downloaded(here, new Set(['htop', 'tagged'])), false);
  assert.equal(downloaded({ ...here, stage: 'ready' }, new Set(['htop', 'rsync'])), false);
});

test('what the new firmware has isn’t left behind, everything else not brought is', () => {
  assert.deepEqual(leftBehind(plan(), new Set(['htop', 'rsync'])), ['kmod-old', 'mosquitto', 'tagged']);
  // one that isn't installed now can't be lost
  const missed = plan({ packages: [pkg('gone', { now: null }), pkg('here')] });
  assert.deepEqual(leftBehind(missed, new Set()), ['here']);
  assert.deepEqual(names(picksOf(plan(), null, none)), ['htop', 'mosquitto', 'rsync']);
});

test('the firmware’s own changes: drivers that move with the kernel are only counted', () => {
  const list = sumUp([
    { name: 'kernel', now: '6.12.120', next: '6.12.121' },
    { name: 'kmod-a', now: '6.12.120-r1', next: '6.12.121-r1' },
    { name: 'kmod-new', now: null, next: '6.12.121-r1' },
    { name: 'dnsmasq', now: '2.91', next: '2.92' },
    { name: 'gone', now: '1', next: null },
  ]);
  assert.equal(list.drivers, 2);
  assert.deepEqual(
    [list.updated, list.added, list.removed].map((l) => l.map((c) => c.name)),
    [['dnsmasq'], ['kmod-new'], ['gone']],
  );
});

test('how the last upgrade went', () => {
  const l = last({ a: 'installed', b: 'failed', c: 'installing', d: 'waiting' }, { finished: false });
  assert.deepEqual(
    { ...tally(l), failed: tally(l).failed.map((p) => p.name) },
    { installed: 1, failed: ['b'], waiting: 2, total: 4 },
  );
  assert.equal(worthShowing(l), true);
  assert.equal(worthShowing({ ...l, seen: true }), false);
  assert.equal(worthShowing(last({})), false);
  assert.equal(worthShowing(last({}, { later: [{ name: 'x', reason: 'kernel' }] })), true);
  assert.equal(worthShowing(null), false);
});

test('a firmware’s name says only what’s known', () => {
  assert.equal(shortName({ distribution: 'MilkFlint', version: '1.0.0b9', revision: null, kernel: null }), 'MilkFlint 1.0.0b9');
  assert.equal(shortName({ distribution: null, version: '', revision: 'r1', kernel: null }), undefined);
  assert.equal(shortName(null), undefined);
});

test('every reason and problem reads as plain sentences', () => {
  const reasons = [
    'not_in_feeds',
    'kernel',
    'needs',
    'conflict',
    'feed',
    'download',
    'damaged',
    'space',
    'interrupted',
    'setup',
    'apk',
    null,
  ] as const;
  const problems = [
    'busy',
    'no_image',
    'image',
    'missing',
    'database',
    'lock',
    'feed',
    'offline',
    'answer',
    'limit',
    'no_release',
    'cut',
    'checksum',
    'signature',
    'memory',
    'storage',
    'packages',
    'flash',
  ] as const;
  const said = [
    ...reasons.map((r) => reasonText(r, '6.12.121')),
    ...problems.flatMap((p) => [`${problemText(p).title}.`, problemText(p).text]),
    ...(['feed', 'version', 'file', 'interrupted'] as const).map(askText),
  ];
  for (const text of said) {
    assert.match(text, /^[A-Z].*\.$/, text);
    assert.doesNotMatch(text, /[—'"_]/, text);
  }
  assert.match(reasonText('kernel', '6.12.121'), /6\.12\.121/);
  assert.match(problemText('flash').text, /nothing was erased/);
});
