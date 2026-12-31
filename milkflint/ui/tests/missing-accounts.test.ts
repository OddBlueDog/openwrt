// The accounts a package needs and a restored backup didn't have, put back at
// start-up: the shipped init script with OpenWrt's own functions for it, and
// the account files in a folder. (A router test restores real backups; the
// services that run as them start there.)
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';

const script = readFileSync(
  new URL('../../../package/milkflint/milkflint-ui/files/features/backup-reset/init', import.meta.url),
  'utf8',
)
  .replaceAll('/lib/apk/packages', 'lib/apk/packages')
  .replaceAll('/etc/passwd', 'etc/passwd');

/**
 * What /lib/functions.sh has for accounts (OpenWrt 25.12's
 * package/base-files/files/lib/functions.sh), without its locks and SELinux.
 */
const OPENWRT = `
group_add() { [ -f etc/group ] || return 1; echo "$1:x:$2:" >> etc/group; }
group_exists() { grep -qs "^$1:" etc/group; }
group_add_next() {
	local gid gids
	gid=$(grep -s "^$1:" etc/group | cut -d: -f3)
	[ -z "$gid" ] || { echo $gid; return; }
	gids=$(cut -d: -f3 etc/group); gid=32768
	while echo "$gids" | grep -q "^$gid$"; do gid=$((gid + 1)); done
	group_add $1 $gid; echo $gid
}
group_add_user() {
	local grp delim=","
	grp=$(grep -s "^$1:" etc/group)
	echo "$grp" | cut -d: -f4 | grep -q $2 && return
	echo "$grp" | grep -q ":$" && delim=""
	sed "s/$grp/$grp$delim$2/g" etc/group > etc/group- && cat etc/group- > etc/group; rm -f etc/group-
}
user_exists() { grep -qs "^$1:" etc/passwd; }
user_add() {
	local uid="$2" gid="$3" uids
	[ -n "$uid" ] || {
		uids=$(cut -d: -f3 etc/passwd); uid=32768
		while echo "$uids" | grep -q "^$uid$"; do uid=$((uid + 1)); done
	}
	[ -n "$gid" ] || gid=$uid
	echo "$1:x:$uid:$gid:$1:/var/run/$1:/bin/false" >> etc/passwd
	echo "$1:x:0:0:99999:7:::" >> etc/shadow
}
add_group_and_user() {
	[ -z "$pkgname" ] && local pkgname="$(basename \${1%.*})"
	local rusers="$(cat lib/apk/packages/$pkgname.rusers)" tuple oIFS="$IFS"
	for tuple in $rusers; do
		local uid gid uname gname
		IFS=":"; set -- $tuple; uname="$1"; gname="$2"
		IFS="="; set -- $uname; uname="$1"; uid="$2"; set -- $gname; gname="$1"; gid="$2"
		IFS="$oIFS"
		if [ -n "$gname" ] && [ -n "$gid" ]; then group_exists "$gname" || group_add "$gname" "$gid"
		elif [ -n "$gname" ]; then gid="$(group_add_next "$gname")"; fi
		[ -z "$uname" ] || user_exists "$uname" || user_add "$uname" "$uid" "$gid"
		[ -z "$uname" ] || [ -z "$gname" ] || group_add_user "$gname" "$uname"
		unset uid gid uname gname
	done
}`;

const PACKAGES = {
  adguardhome: 'adguardhome=853:adguardhome=853',
  dnsmasq: 'dnsmasq=453:dnsmasq=453',
  'milkflint-dns': 'mfdns=855:mfdns=855 mfdns-build=856:mfdns-build=856',
  minidlna: 'minidlna:minidlna',
  procd: ':dialout=20 :audio=29',
};
const USERS = {
  root: 0,
  adguardhome: 853,
  dnsmasq: 453,
  mfdns: 855,
  'mfdns-build': 856,
  minidlna: 32768,
};
const GROUPS = { ...USERS, dialout: 20, audio: 29 };

interface Files {
  passwd: Record<string, number>;
  group: Record<string, number>;
}
interface Ended extends Files {
  /** what the log got */
  said: string[];
  /** how often it waited for the log */
  waits: number;
  /** shadow's names */
  shadow: string[];
}

const without = (from: Record<string, number>, ...names: string[]): Record<string, number> =>
  Object.fromEntries(Object.entries(from).filter(([name]) => !names.includes(name)));

/** The router with these accounts, started `times` over. `log`: how waiting for it ends; `full`: nothing can be written. */
function start(
  users: Record<string, number>,
  groups: Record<string, number>,
  { times = 1, log = 0, full = false }: { times?: number; log?: number; full?: boolean } = {},
): Ended {
  const dir = mkdtempSync(join(tmpdir(), 'milkflint-accounts-'));
  const read = (file: string): string[] =>
    readFileSync(join(dir, file), 'utf8')
      .split('\n')
      .filter((l) => l !== '');
  const numbers = (file: string): Record<string, number> =>
    Object.fromEntries(read(file).map((l) => [l.split(':')[0] ?? '', Number(l.split(':')[2])]));
  try {
    mkdirSync(join(dir, 'lib/apk/packages'), { recursive: true });
    mkdirSync(join(dir, 'etc'));
    for (const [name, needs] of Object.entries(PACKAGES))
      writeFileSync(join(dir, `lib/apk/packages/${name}.rusers`), `${needs}\n`);
    const lines = (of: Record<string, number>, rest: string): string =>
      Object.entries(of)
        .map(([name, id]) => `${name}:x:${String(id)}:${rest}\n`)
        .join('');
    writeFileSync(join(dir, 'etc/passwd'), lines(users, `1::/:/bin/false`));
    writeFileSync(join(dir, 'etc/group'), lines(groups, ''));
    writeFileSync(
      join(dir, 'etc/shadow'),
      Object.keys(users)
        .map((n) => `${n}:x:0:0:99999:7:::\n`)
        .join(''),
    );
    writeFileSync(join(dir, 'log'), '');
    writeFileSync(join(dir, 'waits'), '');
    if (full) for (const file of ['passwd', 'group', 'shadow']) chmodSync(join(dir, 'etc', file), 0o444);
    execFileSync(
      '/bin/sh',
      [
        '-c',
        `${OPENWRT}
logger() { echo "$3" >> log; }
ubus() { echo "$*" >> waits; return ${String(log)}; }
${script}
${'start\n'.repeat(times)}`,
      ],
      { cwd: dir, stdio: ['ignore', 'pipe', 'ignore'] },
    );
    return {
      said: read('log'),
      waits: read('waits').length,
      passwd: numbers('etc/passwd'),
      group: numbers('etc/group'),
      shadow: read('etc/shadow').map((l) => l.split(':')[0] ?? ''),
    };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

const added = (what: string): string => `added the ${what}, which a package needs and the router didn't have`;

test('with every account there, nothing is done, and nothing waits for the log', () => {
  assert.deepEqual(start(USERS, GROUPS), {
    said: [],
    waits: 0,
    passwd: USERS,
    group: GROUPS,
    shadow: Object.keys(USERS),
  });
});

test('neither of the two, one of them, or both: what’s missing is added, with its number, and once', () => {
  for (const missing of [['adguardhome', 'mfdns', 'mfdns-build'], ['mfdns', 'mfdns-build'], ['adguardhome'], ['mfdns-build']]) {
    const end = start(without(USERS, ...missing), without(GROUPS, ...missing), { times: 2 });
    assert.deepEqual(
      end.said,
      missing.filter((n) => n !== 'mfdns-build' || !missing.includes('mfdns')).map((n) => added(`account ${n}`)),
    );
    // one wait however many there are
    assert.equal(end.waits, 1);
    assert.deepEqual(end.passwd, USERS);
    assert.deepEqual(end.group, GROUPS);
    assert.deepEqual(end.shadow.toSorted(), Object.keys(USERS).sort());
  }
});

test('one that names no number gets one nobody has', () => {
  const end = start({ ...without(USERS, 'minidlna'), mine: 32768 }, { ...without(GROUPS, 'minidlna'), mine: 32768 });
  assert.deepEqual(end.said, [added('account minidlna')]);
  assert.equal(end.passwd['minidlna'], 32769);
  assert.equal(end.group['minidlna'], 32769);
});

test('a group that’s missing by itself is added, with an account of its own or not', () => {
  const end = start(USERS, without(GROUPS, 'audio', 'dnsmasq'));
  assert.deepEqual(end.said, [added('group dnsmasq'), added('group audio')]);
  assert.deepEqual(end.group, GROUPS);
  assert.deepEqual(end.passwd, USERS);
});

test('a number the backup gave to someone else is said', () => {
  const end = start({ ...without(USERS, 'adguardhome'), frigate: 853 }, without(GROUPS, 'adguardhome'));
  assert.deepEqual(end.said, [
    added('account adguardhome'),
    'the account adguardhome has the same number (853) as frigate, which the backup had',
  ]);
  // it starts all the same: the image's files are that number's
  assert.equal(end.passwd['adguardhome'], 853);
});

test('what can’t be written is said, not called added', { skip: process.getuid?.() === 0 }, () => {
  const users = without(USERS, 'adguardhome', 'mfdns');
  const end = start(users, GROUPS, { full: true });
  const couldnt = (what: string): string => `couldn't add the ${what}, which a package needs and the router doesn't have`;
  assert.deepEqual(end.said, [couldnt('account adguardhome'), couldnt('account mfdns')]);
  assert.deepEqual(end.passwd, users);
});

test('a log that never listens is waited for once, and the accounts are added', () => {
  const end = start(without(USERS, 'adguardhome', 'mfdns'), GROUPS, { log: 1 });
  assert.equal(end.waits, 1);
  assert.deepEqual(end.passwd, USERS);
});
