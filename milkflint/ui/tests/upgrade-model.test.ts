// What the Upgrade page works out of the router's answer: what starts picked,
// what a choice adds up to and whether it fits, and what stays behind.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { z } from 'zod';
import {
  askText,
  changedPicks,
  downloaded,
  exactly,
  filePicks,
  filesShortOf,
  firstPicks,
  groupsOf,
  leadsNowhere,
  leftBehind,
  nameOf,
  pathOf,
  pickedFiles,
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
import { last, own, ownFiles, pkg, plan, ready, room, transfer } from './upgrade-fixtures.ts';

const names = (set: ReadonlySet<string>): string[] => [...set].sort();
const none = new Map<string, boolean>();
const nothing = { files: 0, download: 0, storage: 0 };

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

test('of the user’s own files, those a scheduled task uses start picked', () => {
  const picks = (edits: [string, boolean][] = [], files = ownFiles()) => [...filePicks(files, new Map(edits))];
  assert.deepEqual(picks(), ['/bin/backup.sh']);
  assert.deepEqual(
    picks([
      ['/bin/backup.sh', false],
      ['/root/.ssh', true],
      ['/opt/docker', true],
      ['/gone', true],
    ]),
    ['/root/.ssh'],
  );
  for (const least of ['now', 'start', 'storage'] as const)
    assert.deepEqual(picks([], ownFiles({ room: { ...room(1000), [least]: 999 } })), [], least);
  assert.deepEqual(picks([], ownFiles({ room: room(1000) })), ['/bin/backup.sh']);
  assert.deepEqual([...filePicks(undefined, new Map([['/bin/other.sh', true]]))], []);
  // one too big for the room that's left isn't in the way of the next
  const jobs = ['/a', '/b', '/c'].map((p, i) => own(p, { scheduled: true, size: i === 1 ? 2500 : 1000 }));
  assert.deepEqual(picks([], ownFiles({ files: jobs })), ['/a', '/c']);
});

test('a change of one file never picks or drops another', () => {
  const jobs = [1500, 1000, 400].map((size, i) => own(`/${String(i + 1)}`, { scheduled: true, size }));
  const files = ownFiles({ files: jobs, room: room(2000) });
  const picks = (edits: [string, boolean][], at = files) => names(filePicks(at, new Map(edits)));
  assert.deepEqual(picks([]), ['/1', '/3']);
  // the room it leaves is nobody's until it's asked for
  assert.deepEqual(picks([['/1', false]]), ['/3']);
  // and what's asked for stays, though it's too much now: the page says so
  assert.deepEqual(picks([['/2', true]]), ['/1', '/2', '/3']);
  assert.equal(filesShortOf(files, new Set(['/1', '/2', '/3']), nothing), 'memory');
  // undone, it's as it was
  for (const path of ['/1', '/2', '/3']) {
    const first = path !== '/2';
    assert.deepEqual(picks([[path, first]]), ['/1', '/3'], path);
  }
  // in another order, the same edits are about the same files
  const turned = ownFiles({ files: [...jobs].reverse(), room: room(2000) });
  assert.deepEqual(
    picks(
      [
        ['/2', false],
        ['/1', true],
      ],
      turned,
    ),
    ['/1', '/3'],
  );
  // with less room by now, what was picked by hand is still picked
  assert.deepEqual(picks([['/1', true]], ownFiles({ files: jobs, room: room(500) })), ['/1', '/3']);
  // an empty file takes nothing
  const empty = ownFiles({
    files: [own('/full', { scheduled: true }), own('/empty', { scheduled: true, size: 0 })],
    room: room(1000),
  });
  assert.deepEqual(picks([], empty), ['/empty', '/full']);
});

test('the user’s own files have their limit, and just fitting fits', () => {
  const files = ownFiles({ room: room(2100) });
  const all = ['/bin/backup.sh', '/bin/other.sh', '/root/.ssh'];
  assert.equal(filesShortOf(files, new Set(['/bin/backup.sh', '/root/.ssh']), nothing), undefined);
  assert.equal(filesShortOf(files, new Set(all), nothing), 'memory');
});

test('files and packages that fit by themselves may not fit together', () => {
  const picks = new Set(['/bin/backup.sh']);
  const short = (now: number, start: number, storage: number, download = 500, unpacked = 2000) =>
    filesShortOf(ownFiles({ room: { now, start, storage } }), picks, { files: 1, download, storage: download + unpacked });
  assert.equal(short(1500, 1500, 3500), undefined);
  assert.equal(short(1499, 1500, 3500), 'together');
  assert.equal(short(1500, 1499, 3500), 'together');
  assert.equal(short(1500, 1500, 3499), 'storage');
  assert.equal(short(999, 1500, 3500), 'memory');
  // without a file there's nothing to say here: the packages have a limit of their own
  assert.equal(filesShortOf(ownFiles({ room: room(0) }), new Set(), { files: 1, download: 1, storage: 1 }), undefined);
});

test('how each of them is named', () => {
  const files = ownFiles({ files: [...ownFiles().files, own('/etc/init.d/mine', { kind: 'service' })] });
  assert.deepEqual(files.files.map(pathOf), [
    '/bin/backup.sh',
    '/bin/other.sh',
    '/opt/docker/',
    '/root/.ssh/',
    '/etc/init.d/mine',
  ]);
  assert.equal(files.files.map(nameOf).at(-1), '/etc/init.d/mine (starting with the router)');
  assert.deepEqual(files.files.map(nameOf).slice(0, 4), files.files.map(pathOf).slice(0, 4));
});

test('what was picked and isn’t as it was is named', () => {
  const changed = (...args: Parameters<typeof changedPicks>) => changedPicks(...args).map(pathOf);
  const link = own('/opt/key', { kind: 'link', target: '/srv/key' });
  const before = [own('/a'), own('/b', { kind: 'folder' }), link];
  assert.deepEqual(changed(before, before), []);
  // its size may be another by now, and more may be picked
  assert.deepEqual(changed(before, [own('/new'), ...before.map((f) => ({ ...f, size: 5, files: 9 }))]), []);
  assert.deepEqual(changed(before, [own('/a', { kind: 'folder' }), own('/b'), { ...link, target: '/etc/shadow' }]), [
    '/a',
    '/b/',
    '/opt/key',
  ]);
  assert.deepEqual(changed(before, []), ['/a', '/b/', '/opt/key']);
  // one that can't come along any more isn't picked, so it's among them
  const grown = ownFiles({ files: [own('/a', { cant: 'size' })] });
  assert.deepEqual(changed([own('/a')], pickedFiles(grown, filePicks(grown, new Map([['/a', true]])))), ['/a']);
});

test('a link to what isn’t picked leads nowhere', () => {
  const to = (target: string) => own('/opt/x', { kind: 'link', target });
  const nowhere = (target: string, picks: string[]) => {
    const files = ownFiles({ files: [to(target), own('/srv/key'), own('/srv/mine', { kind: 'folder' })] });
    return leadsNowhere(files, new Set(picks), to(target));
  };
  assert.equal(nowhere('/srv/key', ['/opt/x']), true);
  assert.equal(nowhere('/srv/key', ['/opt/x', '/srv/key']), false);
  assert.equal(nowhere('/srv/mine/deep/er', ['/opt/x']), true);
  assert.equal(nowhere('/srv/mine', ['/opt/x', '/srv/mine']), false);
  assert.equal(nowhere('/srv/mine2', ['/opt/x']), false);
  // the firmware's
  assert.equal(nowhere('/bin/busybox', ['/opt/x']), false);
  // it doesn't come along itself
  assert.equal(nowhere('/srv/key', []), false);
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
    'files',
    'changed',
    'listing',
    'unrestored',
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
  // the one that did leave something behind doesn't say that nothing changed
  assert.match(problemText('unrestored').text, /still on it/);
});

test('reading is all the read permission gives: what a session with it alone can’t start, change or upload', () => {
  const file = new URL('../../../package/milkflint/milkflint-ui/files/features/upgrade/acl.json', import.meta.url);
  const grant = z.object({ ubus: z.record(z.string(), z.array(z.string())) });
  const acl = z
    .object({ 'milkflint-upgrade': z.object({ read: grant.strict(), write: grant.loose() }) })
    .parse(JSON.parse(readFileSync(file, 'utf8')))['milkflint-upgrade'];
  const [read = [], write = []] = [acl.read, acl.write].map((g) => g.ubus['milkflint.upgrade']);
  assert.deepEqual(read.toSorted(), ['changes', 'files', 'package_status', 'status']);
  assert.ok(write.includes('start'));
  assert.deepEqual(
    read.filter((m) => write.includes(m)),
    [],
  );
});
