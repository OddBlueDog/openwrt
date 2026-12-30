import { tx } from '@/i18n/core';
// USB storage as the page edits it. The two switches and the sharing
// account's name are milkflint.storage's (the router's init follows them:
// on is running and started at boot, off is stopped with no port open);
// each shared folder is a samba4 sambashare section, as LuCI's own Samba
// page keeps them; the media server's folders are minidlna's media_dir list.
// Everything is read back from those sections, so a change made in LuCI
// shows here, and what the page doesn't edit is kept.
import { z } from 'zod';
import { sectionChanges, type Wanted } from '@/lib/api/owned';
import { bool, type Change, list, type Section, str } from '@/lib/api/uci';

// ---- What the router says (milkflint.storage status) ----

/** Why a drive is read-only or not mounted: Windows didn't finish with it (NTFS), its format, or errors. */
export type DriveReason = 'windows' | 'unknown' | 'errors';

export interface Drive {
  /** the volume's block device: a partition (sda1), or the disk itself */
  device: string;
  /** the drive it's on (sda): what Safely remove acts on */
  disk: string;
  /** its label, else the drive's maker and model */
  name: string;
  label: string | null;
  vendor: string;
  model: string;
  size: number;
  used: number | null;
  free: number | null;
  /** as the router reads it: exfat, ntfs, vfat, ext4… null when it can't */
  fs: string | null;
  /** where it's mounted: /mnt/<its file system's UUID>, the same wherever it's plugged in; null when it isn't */
  mount: string | null;
  readonly: boolean;
  reason: DriveReason | null;
}

export interface Addresses {
  ipv4: string | null;
  hostname: string;
}

// ---- The page's settings ----

export type Who = 'password' | 'anyone';

export const shareSchema = z.object({
  /** its samba4 section; '' for one the save adds */
  section: z.string(),
  name: z.string(),
  path: z.string(),
  who: z.enum(['password', 'anyone']),
  write: z.boolean(),
});

export type Share = z.infer<typeof shareSchema>;

export interface StorageSettings {
  sharing: boolean;
  media: boolean;
  account: string;
  shares: Share[];
  /** minidlna's media_dir entries as they are (a type prefix such as V, kept) */
  mediaDirs: string[];
}

/** The configs the page reads: milkflint (its storage section), samba4 and minidlna. */
export interface StorageConfig {
  milkflint: Section[];
  samba4: Section[];
  minidlna: Section[];
}

export const DEFAULT_ACCOUNT = 'share';
/** Where the drives are mounted: the media server's default, all of them. */
export const MNT = '/mnt';

const MEDIA_PREFIX = /^[AVP]{1,3},/;

/** A media_dir entry's folder, without minidlna's type prefix (V,/mnt/sda1/Films → /mnt/sda1/Films). */
export function mediaPath(entry: string): string {
  return entry.replace(MEDIA_PREFIX, '');
}

function shareOf(s: Section): Share {
  // Samba's own default is read only, so only an explicit no (or writeable) writes
  const write = str(s, 'read_only') === 'no' || str(s, 'writeable') === 'yes' || str(s, 'writable') === 'yes';
  return {
    section: s['.name'],
    name: str(s, 'name') ?? '',
    path: str(s, 'path') ?? '',
    who: str(s, 'guest_ok') === 'yes' ? 'anyone' : 'password',
    write,
  };
}

export function settingsOf(c: StorageConfig): StorageSettings {
  const s = c.milkflint.find((x) => x['.name'] === 'storage');
  const dlna = c.minidlna.find((x) => x['.name'] === 'config');
  const dirs = list(dlna, 'media_dir');
  return {
    sharing: bool(s, 'sharing'),
    media: bool(s, 'media'),
    account: str(s, 'account') ?? DEFAULT_ACCOUNT,
    shares: c.samba4.filter((x) => x['.type'] === 'sambashare').map(shareOf),
    mediaDirs: dirs.length === 0 ? [MNT] : dirs,
  };
}

// ---- Rules ----

/** A Unix user name for the sharing account: lower case, as OpenWrt's own users are. */
export const ACCOUNT_RE = /^[a-z_][a-z0-9_-]{0,31}$/;

const RESERVED = new Set(['global', 'homes', 'printers', 'print$', 'ipc$']);

/** Why a share name won't do; undefined when it's fine. Unique among `others` (any case), as Windows sees them. */
export function shareNameError(name: string, others: readonly string[]): string | undefined {
  if (name === '') return tx('storage', 'model.giveItAName');
  if (name.length > 64) return tx('storage', 'model.atMost64Characters');
  if (!/^[\p{L}\p{N}][\p{L}\p{N} _.-]*$/u.test(name)) return tx('storage', 'model.lettersDigitsSpacesDotsDashesAndUnderscores');
  if (/[ .]$/.test(name)) return tx('storage', 'model.itCantEndInASpaceOr');
  if (RESERVED.has(name.toLowerCase())) return tx('storage', 'model.thatNameIsKeptForSambaItself');
  if (others.some((o) => o.toLowerCase() === name.toLowerCase())) return tx('storage', 'model.anotherSharedFolderHasThatName');
  return undefined;
}

/**
 * Whether a share's path reads the same in Samba's smb.conf, which the
 * router's samba4 init writes it into as it is: no % (Samba's
 * substitutions: %U is the name a computer logs in with), no backslash (one
 * at the end carries the line on), nothing Samba trims off the end, and no
 * control characters (a new line).
 */
export function sambaSafe(text: string): boolean {
  return !/[%\\\p{Cc}]/u.test(text) && !/\s$/u.test(text);
}

/** A folder on a drive: under /mnt, no . or .. parts, and one Samba reads as it is. */
export function folderPathOk(path: string): boolean {
  if (!path.startsWith(`${MNT}/`) || path.length > 1024 || !sambaSafe(path)) return false;
  const parts = path.slice(MNT.length + 1).split('/');
  return parts.every((p) => p !== '' && p !== '.' && p !== '..');
}

/** The mounted drive a path is on, if any (the longest mount it's under). */
export function driveOf(path: string, drives: readonly Drive[]): Drive | undefined {
  let best: Drive | undefined;
  for (const d of drives) {
    if (d.mount === null) continue;
    if ((path === d.mount || path.startsWith(`${d.mount}/`)) && (best?.mount?.length ?? 0) < d.mount.length) best = d;
  }
  return best;
}

/** How the page shows a path: the drive's name, then the folders under it ("Photos › 2024"); the path itself when its drive isn't connected. */
export function folderLabel(path: string, drives: readonly Drive[]): string {
  const d = driveOf(path, drives);
  if (d?.mount === null || d?.mount === undefined) return path;
  const rest = path.slice(d.mount.length).split('/').filter(Boolean);
  return [d.name, ...rest].join(' › ');
}

/** The drives a share or media folder can be on: mounted ones. */
export const mountedDrives = (drives: readonly Drive[]): Drive[] => drives.filter((d) => d.mount !== null);

// ---- The page's form: switches, the account, the media server's folders ----

const storageFields = z.object({
  sharing: z.boolean(),
  media: z.boolean(),
  account: z.string(),
  /** asked for when sharing goes on with none set, or the account gets a new name */
  password: z.string(),
  /** all: the whole of /mnt, every drive; chosen: mediaDirs */
  mediaScope: z.enum(['all', 'chosen']),
  mediaDirs: z.array(z.string()),
});

export type StorageForm = z.infer<typeof storageFields>;

export function storageFormSchema({
  passwordSet,
  savedAccount,
  savedSharing,
}: {
  /** undefined: the router hasn't said yet (its status loading, or not answering) */
  passwordSet: boolean | undefined;
  savedAccount: string;
  savedSharing: boolean;
}): z.ZodType<StorageForm, StorageForm> {
  return storageFields.superRefine((f, ctx) => {
    const blocked = sharingBlocked(f, { passwordSet, savedSharing });
    if (blocked !== undefined) ctx.addIssue({ code: 'custom', path: ['sharing'], message: blocked });
    if (!ACCOUNT_RE.test(f.account))
      ctx.addIssue({
        code: 'custom',
        path: ['account'],
        message: tx('storage', 'model.lowerCaseLettersDigitsAndUpTo'),
      });
    if (needsPassword(f, { passwordSet, savedAccount }) || f.password !== '') {
      const why = passwordError(f.password);
      if (why !== undefined) ctx.addIssue({ code: 'custom', path: ['password'], message: why });
    }
    if (f.media && f.mediaScope === 'chosen' && f.mediaDirs.length === 0)
      ctx.addIssue({ code: 'custom', path: ['mediaDirs'], message: tx('storage', 'model.chooseAFolderOrServeAllThe') });
    if (f.mediaScope === 'chosen')
      f.mediaDirs.forEach((d, i) => {
        if (!folderPathOk(mediaPath(d)))
          ctx.addIssue({ code: 'custom', path: ['mediaDirs', i], message: tx('storage', 'model.chooseAFolderOnADrive') });
      });
  });
}

/** Why a sharing password won't do; undefined when it's fine. */
export function passwordError(p: string): string | undefined {
  if (p.length < 8) return tx('storage', 'model.atLeast8Characters');
  if (p.length > 128) return tx('storage', 'model.atMost128Characters');
  // Samba reads it in a line of 256 bytes, its end too
  if (new TextEncoder().encode(p).length > 254) return tx('storage', 'model.tooLongUseFewerCharactersWithAccents');
  if (/\p{Cc}/u.test(p)) return tx('storage', 'model.noControlCharacters');
  return undefined;
}

/** A password has to be set with this save: sharing is on without one, or the account has a new name. */
export function needsPassword(
  f: Pick<StorageForm, 'sharing' | 'account'>,
  { passwordSet, savedAccount }: { passwordSet: boolean | undefined; savedAccount: string },
): boolean {
  return f.sharing && (passwordSet === false || f.account !== savedAccount);
}

/** Why sharing can't go on with this save: the router hasn't said yet whether the account has a password. */
export function sharingBlocked(
  f: Pick<StorageForm, 'sharing'>,
  { passwordSet, savedSharing }: { passwordSet: boolean | undefined; savedSharing: boolean },
): string | undefined {
  return f.sharing && !savedSharing && passwordSet === undefined
    ? tx('storage', 'model.waitingForTheRouterToSayWhether')
    : undefined;
}

/** The media server serves every drive: its one folder is /mnt. */
export const servesAll = (dirs: readonly string[]): boolean => dirs.length === 1 && mediaPath(dirs[0] ?? '') === MNT;

export function toForm(s: StorageSettings): StorageForm {
  const all = servesAll(s.mediaDirs);
  return {
    sharing: s.sharing,
    media: s.media,
    account: s.account,
    password: '',
    mediaScope: all ? 'all' : 'chosen',
    mediaDirs: all ? [] : s.mediaDirs,
  };
}

/** A name for a drive's share: its own name made SMB-safe, unique among `taken`. */
export function shareNameFor(drive: Drive, taken: readonly string[]): string {
  const cleaned = drive.name
    .replace(/[^\p{L}\p{N} _.-]/gu, '')
    .replace(/^[^\p{L}\p{N}]+/u, '')
    .slice(0, 60)
    .replace(/[ .]+$/, '');
  const base = cleaned === '' ? 'USB' : cleaned;
  let name = base;
  for (let n = 2; shareNameError(name, taken) !== undefined; n++) name = `${base} ${String(n)}`;
  return name;
}

/** The shares sharing starts with when it goes on with none: each mounted drive as a whole, password only. */
export function defaultShares(drives: readonly Drive[]): Share[] {
  const shares: Share[] = [];
  for (const d of mountedDrives(drives)) {
    if (d.mount === null) continue;
    shares.push({
      section: '',
      name: shareNameFor(
        d,
        shares.map((s) => s.name),
      ),
      path: d.mount,
      who: 'password',
      write: !d.readonly,
    });
  }
  return shares;
}

/** A new share section's name: share_ and 8 hex digits. */
export function newSectionName(): string {
  const b = new Uint8Array(4);
  crypto.getRandomValues(b);
  return `share_${Array.from(b, (x) => x.toString(16).padStart(2, '0')).join('')}`;
}

/** The samba4 section a share is: guests or the account, read-only or not, files written as root (exFAT, NTFS and FAT have no owners). */
export function shareWanted(share: Share, account: string, name = share.section): Wanted {
  return {
    config: 'samba4',
    type: 'sambashare',
    name,
    values: {
      name: share.name,
      path: share.path,
      read_only: share.write ? 'no' : 'yes',
      guest_ok: share.who === 'anyone' ? 'yes' : 'no',
      users: share.who === 'password' ? account : undefined,
      create_mask: '0666',
      dir_mask: '0777',
      force_root: '1',
    },
  };
}

/** The changes that save one share (a new one when its section is ''), as its sheet saves it. */
export function shareChanges(share: Share, account: string, samba4: readonly Section[]): Change[] {
  const name = share.section === '' ? newSectionName() : share.section;
  return sectionChanges(
    shareWanted(share, account, name),
    samba4.find((s) => s['.name'] === share.section),
  );
}

export const deleteShareChanges = (share: Share): Change[] => [{ op: 'delete', config: 'samba4', section: share.section }];

/** What the page's save writes: only what changed (and the first shares, when sharing goes on with none). */
export function toChanges(f: StorageForm, saved: StorageSettings, c: StorageConfig, drives: readonly Drive[]): Change[] {
  const changes: Change[] = [];
  const storage = c.milkflint.find((x) => x['.name'] === 'storage');
  const values: Record<string, string> = {};
  if (storage === undefined || f.sharing !== saved.sharing) values['sharing'] = f.sharing ? '1' : '0';
  if (storage === undefined || f.media !== saved.media) values['media'] = f.media ? '1' : '0';
  if (storage === undefined || f.account !== saved.account) values['account'] = f.account;
  if (Object.keys(values).length > 0)
    changes.push(
      storage === undefined
        ? { op: 'add', config: 'milkflint', type: 'storage', name: 'storage', values }
        : { op: 'set', config: 'milkflint', section: 'storage', values },
    );

  // the account's new name, on every share it guards
  if (f.account !== saved.account)
    for (const s of saved.shares)
      if (s.who === 'password')
        changes.push(
          ...sectionChanges(
            shareWanted(s, f.account),
            c.samba4.find((x) => x['.name'] === s.section),
          ),
        );
  if (f.sharing && !saved.sharing && saved.shares.length === 0)
    for (const s of defaultShares(drives)) changes.push(...shareChanges(s, f.account, c.samba4));

  const dirs = f.mediaScope === 'chosen' ? f.mediaDirs : servesAll(saved.mediaDirs) ? saved.mediaDirs : [MNT];
  const same = dirs.length === saved.mediaDirs.length && dirs.every((d, i) => d === saved.mediaDirs[i]);
  if (!same && c.minidlna.some((x) => x['.name'] === 'config'))
    changes.push({ op: 'set', config: 'minidlna', section: 'config', values: { media_dir: dirs } });
  return changes;
}

// ---- How to connect ----

export interface ConnectLine {
  system: 'Windows' | 'Mac' | 'Linux';
  text: string;
}

/** Where a share is, for each kind of computer, at the router's address (its name when it has none). */
export function connectLines(share: string, a: Addresses): ConnectLine[] {
  const host = a.ipv4 ?? a.hostname;
  const url = `smb://${host}/${encodeURIComponent(share)}`;
  return [
    { system: 'Windows', text: `\\\\${host}\\${share}` },
    { system: 'Mac', text: url },
    { system: 'Linux', text: url },
  ];
}

// ---- Formats ----

const FORMATS: Readonly<Record<string, string>> = {
  exfat: 'exFAT',
  ntfs: 'NTFS',
  vfat: 'FAT32',
  ext4: 'ext4',
  ext3: 'ext3',
  ext2: 'ext2',
};

/** A format's usual name (FAT32 for vfat). */
export const formatName = (fs: string | null): string =>
  fs === null ? tx('storage', 'model.unknownFormat') : (FORMATS[fs] ?? fs);

// ---- A share's sheet ----

/** A share's sheet: its name unique among `others`, its folder on a drive. */
export function shareFormSchema(others: readonly string[]): z.ZodType<Share, Share> {
  return shareSchema.superRefine((f, ctx) => {
    const why = shareNameError(f.name, others);
    if (why !== undefined) ctx.addIssue({ code: 'custom', path: ['name'], message: why });
    if (f.path !== '' && !sambaSafe(f.path))
      ctx.addIssue({
        code: 'custom',
        path: ['path'],
        message: tx('storage', 'model.fileSharingCantUseAFolderWhose'),
      });
    else if (!folderPathOk(f.path))
      ctx.addIssue({ code: 'custom', path: ['path'], message: tx('storage', 'model.chooseADriveOrAFolderOn') });
  });
}

/** A share's state: in use, or its drive isn't plugged in (the share stays, and works again when it is). */
export function shareState(share: Share, drives: readonly Drive[]): 'connected' | 'drive not connected' {
  return driveOf(share.path, drives) === undefined ? 'drive not connected' : 'connected';
}

/** The share a new sheet opens with: the first mounted drive as a whole. */
export function newShare(drives: readonly Drive[], taken: readonly string[]): Share {
  const d = mountedDrives(drives)[0];
  return {
    section: '',
    name: d === undefined ? '' : shareNameFor(d, taken),
    path: d?.mount ?? '',
    who: 'password',
    write: d === undefined ? true : !d.readonly,
  };
}
