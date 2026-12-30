// Run the shipped AmneziaWG protocol script with shell functions standing in
// for netifd, UCI, ip and awg.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

const script = readFileSync(new URL('../../../package/milkflint/amneziawg-tools/files/amneziawg.sh', import.meta.url), 'utf8')
  // there is no /sys on a Mac
  .replaceAll('[ -e "/sys/class/net/$1" ]', '[ -n "$LINK" ]');

/** One setup or renewal of wg_in: what it did, in order. */
function setup(env: Record<string, string> = {}): string[] {
  return execFileSync(
    '/bin/sh',
    [
      '-c',
      `
INCLUDE_ONLY=1
say() { echo "$*" >&3; }
config_load() { :; }
config_get() {
  local value=
  case "$2.$3" in
    wg_in.private_key) value=$KEY ;;
    wg_in.awg_h1) value=$H1 ;;
    wg_in.awg_h[234]) value=7 ;;
    nokey.public_key) ;;
    *.public_key) value="$2-key" ;;
    *.allowed_ips) value='10.0.0.2/32 fd00::2/128' ;;
    *) value=$4 ;;
  esac
  eval "$1=\\$value"
}
config_get_bool() { eval "$1=\${4:-0}"; }
config_foreach() { local peer; for peer in $PEERS; do "$1" "$peer"; done; }
proto_setup_failed() { say "failed $1"; }
proto_init_update() { :; }
proto_send_update() { say "up $1"; }
proto_add_host_dependency() { :; }
modprobe() { :; }
sleep() { say "sleep $1"; }
ip() {
  case "$2" in
    add) say add; [ "$ADD" != fails ] ;;
    del) say "del $4" ;;
  esac
}
awg() {
  case "$1.$3" in
    show.public-key) [ -n "$LINK" ] ;;
    syncconf.*) sed -n 's/^PublicKey=/peer /p' >&3; [ "$SYNC" != fails ] ;;
  esac
}
${script}
proto_amneziawg_setup wg_in 3>&1
`,
    ],
    {
      env: { PATH: '/usr/bin:/bin', KEY: 'key', H1: '7', PEERS: 'phone', LINK: '', ADD: '', SYNC: '', ...env },
      encoding: 'utf8',
    },
  )
    .trim()
    .split('\n');
}
/** The same for one that fails, which ends the script with an error. */
function failing(env: Record<string, string>): string[] {
  try {
    setup(env);
  } catch (e) {
    return (e as { stdout: string }).stdout.trim().split('\n');
  }
  return assert.fail('the setup went through');
}

test('AmneziaWG comes up on a new link and on one that is there', () => {
  assert.deepEqual(setup(), ['add', 'peer phone-key', 'up wg_in']);
  assert.deepEqual(setup({ LINK: '1' }), ['peer phone-key', 'up wg_in']);
});

// netifd sets the interface up again the moment it hears of a failure.
test('a failed AmneziaWG setup waits before netifd tries again', () => {
  assert.deepEqual(failing({ KEY: '' }), ['sleep 5', 'failed wg_in']);
  assert.deepEqual(failing({ H1: '' }), ['sleep 5', 'failed wg_in']);
  assert.deepEqual(failing({ ADD: 'fails' }), ['add', 'sleep 5', 'failed wg_in']);
  assert.deepEqual(failing({ SYNC: 'fails' }), ['add', 'peer phone-key', 'sleep 5', 'failed wg_in']);
});

test('a failed AmneziaWG renewal takes the old link away before it waits', () => {
  for (const [env, before] of [
    [{ KEY: '' }, []],
    [{ H1: '' }, []],
    [{ SYNC: 'fails' }, ['peer phone-key']],
  ] as const)
    assert.deepEqual(failing({ LINK: '1', ...env }), [...before, 'del wg_in', 'sleep 5', 'failed wg_in']);
});

// awg refuses the whole configuration for one empty key.
test('an AmneziaWG peer without a key is left out and the others stay', () => {
  assert.deepEqual(setup({ PEERS: 'phone nokey laptop' }), ['add', 'peer phone-key', 'peer laptop-key', 'up wg_in']);
});
