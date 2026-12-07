// USB storage's settings as the page reads and saves them: the switches and
// the account in milkflint.storage, each shared folder a samba4 sambashare
// section as LuCI keeps them, the media server's folders minidlna's
// media_dir list; and the rules for names, folders and passwords.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  connectLines,
  defaultShares,
  type Drive,
  folderLabel,
  folderPathOk,
  formatName,
  needsPassword,
  passwordError,
  sambaSafe,
  settingsOf,
  type Share,
  shareChanges,
  shareFormSchema,
  shareNameError,
  shareState,
  sharingBlocked,
  type StorageConfig,
  storageFormSchema,
  toChanges,
  toForm,
} from '../src/features/storage/model.ts';
import { formErrors } from '../src/lib/form/errors.ts';
import { applied, section } from './uci-fixture.ts';

const drive = (over: Partial<Drive> = {}): Drive => ({
  device: 'sda1',
  disk: 'sda',
  name: 'Photos',
  label: 'Photos',
  vendor: 'SanDisk',
  model: 'Ultra',
  size: 64e9,
  used: 1e9,
  free: 63e9,
  fs: 'exfat',
  mount: '/mnt/sda1',
  readonly: false,
  reason: null,
  ...over,
});

const config = (over: Partial<StorageConfig> = {}): StorageConfig => ({
  milkflint: [section('storage', 'storage', { sharing: '0', media: '0', account: 'share' })],
  samba4: [section('samba', 'cfg01', { interface: 'lan', disable_netbios: '1' })],
  minidlna: [section('minidlna', 'config', { enabled: '0', media_dir: ['/mnt'] })],
  ...over,
});

const fresh = { passwordSet: false, savedAccount: 'share', savedSharing: false };

/** The configs after `changes`, as the page reads them back. */
function after(c: StorageConfig, changes: Parameters<typeof applied>[1]): StorageConfig {
  const r = applied({ milkflint: c.milkflint, samba4: c.samba4, minidlna: c.minidlna }, changes);
  return { milkflint: r['milkflint'] ?? [], samba4: r['samba4'] ?? [], minidlna: r['minidlna'] ?? [] };
}

test('off by default: nothing on, every drive served when the media server goes on', () => {
  const s = settingsOf(config());
  assert.deepEqual(s, { sharing: false, media: false, account: 'share', shares: [], mediaDirs: ['/mnt'] });
  const f = toForm(s);
  assert.equal(f.mediaScope, 'all');
  assert.deepEqual(toChanges(f, s, config(), []), [], 'nothing changed, nothing written');
});

test('sharing on: the switch, a password asked for, and each drive shared as a whole', () => {
  const c = config();
  const s = settingsOf(c);
  const f = { ...toForm(s), sharing: true };
  assert.ok(needsPassword(f, fresh));
  assert.equal(formErrors(storageFormSchema(fresh), f)['password'], 'At least 8 characters.');
  assert.deepEqual(formErrors(storageFormSchema(fresh), { ...f, password: 'long enough' }), {});
  assert.ok(!needsPassword(f, { passwordSet: true, savedAccount: 'share' }), 'asked once');
  // the router hasn't said yet whether a password is set (its status loading, or not answering): not on yet
  const unknown = { passwordSet: undefined, savedAccount: 'share', savedSharing: false };
  assert.notEqual(sharingBlocked(f, unknown), undefined);
  assert.notEqual(formErrors(storageFormSchema(unknown), { ...f, password: 'long enough' })['sharing'], undefined);
  assert.equal(sharingBlocked({ sharing: false }, unknown), undefined, 'off is never held up');
  assert.equal(
    sharingBlocked(f, { ...unknown, savedSharing: true }),
    undefined,
    'on already: other changes save without asking for the password again',
  );
  assert.deepEqual(formErrors(storageFormSchema({ ...unknown, savedSharing: true }), f), {});
  assert.equal(sharingBlocked(f, { ...unknown, passwordSet: false }), undefined, 'known: asked for instead');
  const changes = toChanges(f, s, c, [
    drive(),
    drive({ device: 'sdb1', disk: 'sdb', name: 'Photos', mount: '/mnt/sdb1', readonly: true }),
  ]);
  assert.deepEqual(changes[0], { op: 'set', config: 'milkflint', section: 'storage', values: { sharing: '1' } });
  const next = after(c, changes);
  const shares = settingsOf(next).shares;
  assert.deepEqual(
    shares.map((x) => [x.name, x.path, x.who, x.write]),
    [
      ['Photos', '/mnt/sda1', 'password', true],
      ['Photos 2', '/mnt/sdb1', 'password', false],
    ],
    'unique names; a read-only drive shared read-only',
  );
  const sec = next.samba4.find((x) => x['name'] === 'Photos');
  assert.ok(sec !== undefined);
  assert.equal(sec['users'], 'share');
  assert.equal(sec['guest_ok'], 'no');
  assert.equal(sec['read_only'], 'no');
  assert.equal(sec['force_root'], '1', 'exFAT, NTFS and FAT have no owners: files written as root');
  assert.equal(sec['create_mask'], '0666');
  // turned on again later, with shares there: none added
  const s2 = settingsOf(next);
  assert.deepEqual(toChanges({ ...toForm(s2), sharing: false }, s2, next, [drive()]).length, 1);
});

test('a share: guests or the account, read-only or not, saved as LuCI keeps it', () => {
  const c = config();
  const guest: Share = { section: '', name: 'Films', path: '/mnt/sda1/Films', who: 'anyone', write: false };
  const changes = shareChanges(guest, 'share', c.samba4);
  assert.equal(changes.length, 1);
  const add = changes[0];
  assert.ok(add?.op === 'add' && add.type === 'sambashare' && add.name?.startsWith('share_') === true);
  assert.deepEqual(add.values, {
    name: 'Films',
    path: '/mnt/sda1/Films',
    read_only: 'yes',
    guest_ok: 'yes',
    create_mask: '0666',
    dir_mask: '0777',
    force_root: '1',
  });
  // read back, then made a password share that can change files
  const next = after(c, changes);
  const read = settingsOf(next).shares[0];
  assert.deepEqual(read && { ...read, section: '' }, guest);
  assert.ok(read !== undefined);
  const edit = shareChanges({ ...read, who: 'password', write: true }, 'share', next.samba4);
  assert.deepEqual(edit, [
    { op: 'set', config: 'samba4', section: read.section, values: { read_only: 'no', guest_ok: 'no', users: 'share' } },
  ]);
  // LuCI's way of saying read-write, and Samba's default (read-only)
  const luci = settingsOf(
    config({
      samba4: [
        section('sambashare', 'cfg02', { name: 'a', path: '/mnt/sda1', writeable: 'yes' }),
        section('sambashare', 'cfg03', { name: 'b', path: '/mnt/sda1' }),
      ],
    }),
  ).shares;
  assert.deepEqual(
    luci.map((x) => x.write),
    [true, false],
  );
});

test('a new account name: every password share follows it, and a password is asked for', () => {
  const c = config({
    milkflint: [section('storage', 'storage', { sharing: '1', media: '0', account: 'share' })],
    samba4: [
      section('sambashare', 'cfg02', { name: 'a', path: '/mnt/sda1', users: 'share', guest_ok: 'no', read_only: 'no' }),
      section('sambashare', 'cfg03', { name: 'b', path: '/mnt/sda1', guest_ok: 'yes', read_only: 'yes' }),
    ],
  });
  const s = settingsOf(c);
  const f = { ...toForm(s), account: 'family' };
  assert.ok(needsPassword(f, { passwordSet: true, savedAccount: 'share' }));
  const next = after(c, toChanges(f, s, c, []));
  assert.equal(next.milkflint[0]?.['account'], 'family');
  assert.equal(next.samba4[0]?.['users'], 'family');
  assert.equal(next.samba4[1]?.['users'], undefined, 'a guest share has no users');
  assert.equal(
    formErrors(storageFormSchema(fresh), { ...f, account: 'Family', password: 'long enough' })['account'] !== undefined,
    true,
  );
});

test('the media server: all drives or chosen folders, as minidlna lists them', () => {
  const c = config({ milkflint: [section('storage', 'storage', { sharing: '0', media: '1', account: 'share' })] });
  const s = settingsOf(c);
  const f = { ...toForm(s), mediaScope: 'chosen' as const, mediaDirs: ['/mnt/sda1/Films', 'V,/mnt/sda1/TV'] };
  assert.deepEqual(formErrors(storageFormSchema(fresh), f), {});
  const next = after(c, toChanges(f, s, c, []));
  assert.deepEqual(next.minidlna[0]?.['media_dir'], ['/mnt/sda1/Films', 'V,/mnt/sda1/TV']);
  const back = settingsOf(next);
  assert.equal(toForm(back).mediaScope, 'chosen');
  assert.deepEqual(toChanges({ ...toForm(back), mediaScope: 'all', mediaDirs: [] }, back, next, []), [
    { op: 'set', config: 'minidlna', section: 'config', values: { media_dir: ['/mnt'] } },
  ]);
  assert.equal(
    formErrors(storageFormSchema(fresh), { ...f, mediaDirs: [] })['mediaDirs'],
    'Choose a folder, or serve all the drives.',
  );
  assert.equal(
    formErrors(storageFormSchema(fresh), { ...f, mediaDirs: ['/etc'] })['mediaDirs[0]'],
    'Choose a folder on a drive.',
  );
  // the first save on a router whose section is missing adds it
  const none = config({ milkflint: [] });
  assert.deepEqual(toChanges({ ...toForm(settingsOf(none)), media: true }, settingsOf(none), none, [])[0], {
    op: 'add',
    config: 'milkflint',
    type: 'storage',
    name: 'storage',
    values: { sharing: '0', media: '1', account: 'share' },
  });
});

test('names, folders and passwords', () => {
  assert.equal(shareNameError('Photos 2024', []), undefined);
  assert.equal(shareNameError('Fotos-Ä_1.2', []), undefined);
  assert.equal(shareNameError('photos', ['Photos']), 'Another shared folder has that name.');
  for (const bad of [
    '',
    ' x',
    'a/b',
    'a\\b',
    'a]',
    'x.',
    'x ',
    'global',
    'IPC$',
    'a;b',
    'a\nb',
    'x'.repeat(65),
    '50%',
    '%U',
    'a[b',
    'a=b',
    'a#b',
  ])
    assert.notEqual(shareNameError(bad, []), undefined, bad);
  assert.ok(folderPathOk('/mnt/sda1'));
  assert.ok(folderPathOk('/mnt/sda1/My Films'));
  for (const bad of ['/mnt', '/mnt/', '/etc', '/mnt/sda1/../..', '/mnt/sda1/./x', 'mnt/sda1', '/mnt//x', '/mnt/sda1/a\nb'])
    assert.ok(!folderPathOk(bad), bad);
  // what smb.conf (and minidlna's settings) would read otherwise
  for (const bad of ['/mnt/sda1/%U', '/mnt/sda1/50% off', '/mnt/sda1/back\\', '/mnt/sda1/ends ', '/mnt/sda1/tab\t']) {
    assert.ok(!sambaSafe(bad) && !folderPathOk(bad), bad);
  }
  assert.ok(sambaSafe('/mnt/AB12-CD34/Fotos 2024 (Ä)') && folderPathOk('/mnt/AB12-CD34/ starts with a space'));
  assert.equal(passwordError('seven77'), 'At least 8 characters.');
  assert.equal(passwordError('a tab\there'), 'No control characters.');
  assert.equal(passwordError('fine password'), undefined);
  // the router's limit: 254 bytes, which 128 characters can pass
  assert.notEqual(passwordError('é'.repeat(128)), undefined);
  assert.equal(passwordError('€'.repeat(84)), undefined);
  assert.deepEqual([formatName('vfat'), formatName('exfat'), formatName(null)], ['FAT32', 'exFAT', 'Unknown format']);
  const share = { section: '', name: 'Films', path: '/mnt/sda1/Films', who: 'password' as const, write: true };
  assert.deepEqual(formErrors(shareFormSchema(['films']), share)['name'], 'Another shared folder has that name.');
  assert.deepEqual(formErrors(shareFormSchema([]), { ...share, path: '' })['path'], 'Choose a drive, or a folder on one.');
  assert.match(formErrors(shareFormSchema([]), { ...share, path: '/mnt/sda1/%U' })['path'] ?? '', /% or \\/);
  assert.match(
    formErrors(storageFormSchema(fresh), {
      ...toForm(settingsOf(config())),
      media: true,
      mediaScope: 'chosen',
      mediaDirs: ['/mnt/sda1/%H'],
    })['mediaDirs[0]'] ?? '',
    /folder on a drive/,
  );
});

test('where a share is, and how to connect to it', () => {
  const drives = [drive(), drive({ device: 'sda2', name: 'Backup', mount: '/mnt/sda2' })];
  assert.equal(folderLabel('/mnt/sda1/Films/2024', drives), 'Photos › Films › 2024');
  assert.equal(folderLabel('/mnt/sda2', drives), 'Backup');
  assert.equal(folderLabel('/mnt/sdc1/x', drives), '/mnt/sdc1/x', 'its drive unplugged: the path itself');
  const share: Share = { section: 'a', name: 'x', path: '/mnt/sdc1/x', who: 'password', write: true };
  assert.equal(shareState(share, drives), 'drive not connected');
  assert.equal(shareState({ ...share, path: '/mnt/sda10' }, drives), 'drive not connected', 'sda10 isn’t on sda1');
  assert.equal(shareState({ ...share, path: '/mnt/sda2/x' }, drives), 'connected');
  assert.deepEqual(
    connectLines('My Films', { ipv4: '192.168.1.1', hostname: 'flint2' }).map((l) => l.text),
    ['\\\\192.168.1.1\\My Films', 'smb://192.168.1.1/My%20Films', 'smb://192.168.1.1/My%20Films'],
  );
  assert.equal(connectLines('x', { ipv4: null, hostname: 'flint2' })[0]?.text, '\\\\flint2\\x');
  // an unplugged drive and one the router can't read aren't shared by default
  assert.deepEqual(defaultShares([drive({ mount: null }), drive({ device: 'sdb1', mount: null, reason: 'unknown' })]), []);
});
