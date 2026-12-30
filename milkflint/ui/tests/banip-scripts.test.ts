// Run MilkFlint's parts of banIP's scripts, as shipped, with shell functions
// standing in for netifd, uci and nft.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

const script = (name: string) => readFileSync(new URL('../../../package/milkflint/banip/files/' + name, import.meta.url), 'utf8');

function part(text: string, from: string, to: string): string {
  const start = text.indexOf(from);
  const end = text.indexOf(to, start);
  assert.ok(start >= 0 && end > start, `${from} … ${to}`);
  return text.slice(start, end);
}

const functions = script('banip-functions.sh');
const service = script('banip-service.sh');

// wan and wan6 share eth1, wan2 and wan2_6 are on eth10. Only the
// interfaces in UP have a device, GONE has no ubus object either. V4 and V6
// have a default route.
const SETUP = `
${part(functions, 'f_trim() {', '\n}\n')}
}
${part(functions, 'f_wans() {', '# get feed information')}
ban_autodetect=1 ban_ubuscmd=ubus ban_nftcmd=nft ban_jsoncmd=jsonfilter ban_autoallowlist=0
network_flush_cache(){ :; }
network_get_device(){
  unset "$1"
  case " $UP " in *" $2 "*) ;; *) return 1;; esac
  case "$2" in wan|wan6) eval "$1=eth1";; wan2|wan2_6) eval "$1=eth10";; *) return 1;; esac
}
__network_ifstatus(){
  case "$3" in *0.0.0.0*) candidates=$V4;; *) candidates=$V6;; esac
  [ -n "$candidates" ]
}
ip(){
  case "$1" in -4) set -- $V4;; -6) set -- $V6;; esac
  for i in "$@"; do
    network_get_device d "$i" && echo "default dev $d metric 1"
  done
}
ubus(){ [ "$2" = call ] || [ "$4" != "network.interface.$GONE" ]; }
# the devices of every interface that's up: the WANs' and those in OTHERS
jsonfilter(){
  for i in $UP; do network_get_device d "$i" && echo "$d"; done
  [ -z "$OTHERS" ] || printf '%s\n' $OTHERS
}
nft(){ [ -n "$RULES" ] && echo "iifname != { $RULES } counter accept"; }
uci(){ echo "$staged"; }
uci_set(){ staged=1; }
uci_remove(){ staged=1; }
uci_add_list(){ staged=1; echo "+$4"; }
uci_remove_list(){ staged=1; echo "-$4"; }
uci_commit(){ staged=; echo commit; }
f_log(){ [ "$1" != err ] || { echo "error: $2"; exit; }; }
f_monrefresh(){ :; }
`;

function run(script: string, env: Record<string, string>): string {
  return execFileSync('/bin/sh', ['-c', SETUP + script], {
    env: {
      PATH: '/usr/bin:/bin',
      UP: 'wan wan6',
      V4: 'wan',
      V6: 'wan6',
      ban_ifv4: 'wan ',
      ban_ifv6: 'wan6 ',
      ban_dev: 'eth1 ',
      ban_protov4: '1',
      ban_protov6: '1',
      RULES: '"eth1"',
      ...env,
    },
    encoding: 'utf8',
  })
    .trim()
    .replaceAll('\n', ' ');
}

/** A service run up to its downloads: what it saves, and whether it builds the table. */
const start = (action: string, env: Record<string, string> = {}) =>
  run(
    `
f_mkdir(){ :; }; f_mkfile(){ :; }; f_rmdir(){ :; }
f_nftinit(){ echo build; }
ban_action=${action}
${part(service, 'f_getif\n', '# start banIP processing')}
echo "$ban_ifv4/$ban_ifv6/$ban_dev"`,
    env,
  );

/** An interface event's refresh: what it saves, and whether a service run follows. */
const refresh = (env: Record<string, string> = {}) =>
  run('f_refresh && echo "in place: $(f_trim "$ban_ifv4")/$(f_trim "$ban_ifv6")" || echo run', env);

const BOTH = { UP: 'wan wan6 wan2 wan2_6', V4: 'wan wan2', V6: 'wan2_6 wan6' };
const BOTH_SAVED = { ban_ifv4: 'wan wan2 ', ban_ifv6: 'wan2_6 wan6 ', ban_dev: 'eth1 eth10 ', RULES: '"eth1", "eth10"' };

test('banIP: the rules follow a new internet interface on a reload, which otherwise keeps them', () => {
  assert.equal(start('reload'), 'wan/wan6/eth1');
  assert.equal(start('reload', BOTH), '+wan +wan2 +wan2_6 +wan6 commit +eth10 commit build wan wan2/wan2_6 wan6/eth1 eth10');
  // saved by a run that ended before it had built them
  assert.equal(start('reload', { ...BOTH, ...BOTH_SAVED, RULES: '"eth10"' }), 'build wan wan2/wan2_6 wan6/eth1 eth10');
  assert.equal(start('reload', { ...BOTH, ...BOTH_SAVED }), 'wan wan2/wan2_6 wan6/eth1 eth10');
  assert.equal(start('reload', BOTH_SAVED), '+wan +wan6 commit -eth10 commit wan/wan6/eth1');
  assert.equal(start('reload', { RULES: '' }), 'build wan/wan6/eth1');
  assert.equal(start('start'), 'build wan/wan6/eth1');
});

test('banIP: a port that was an internet interface leaves the rules once another network is up on it', () => {
  const one = '+wan +wan6 commit -eth10 commit';
  assert.equal(start('reload', { ...BOTH_SAVED, OTHERS: 'br-lan lo eth10' }), `${one} build wan/wan6/eth1`);
  // in the home network's bridge it has no address of its own: nothing comes in on it by name
  assert.equal(start('reload', { ...BOTH_SAVED, OTHERS: 'br-lan lo' }), `${one} wan/wan6/eth1`);
  // the rules are right again afterwards
  assert.equal(start('reload', { OTHERS: 'br-lan eth10' }), 'wan/wan6/eth1');
});

test('banIP: one IP family lost or back on an interface the rules have needs no new run', () => {
  assert.equal(refresh(), 'in place: wan/wan6');
  assert.equal(refresh({ UP: 'wan', V6: '' }), 'in place: wan/wan6');
  assert.equal(refresh({ UP: 'wan6', V4: '' }), 'in place: wan/wan6');
  assert.equal(refresh({ ...BOTH, ...BOTH_SAVED, UP: 'wan wan2 wan2_6', V6: 'wan2_6' }), 'in place: wan wan2/wan2_6 wan6');
  assert.equal(refresh({ UP: '', V4: '', V6: '' }), 'in place: wan/wan6');
  // a run meanwhile saved it without IPv6: remembered again, once
  assert.equal(refresh({ ban_ifv6: '' }), '+wan6 commit in place: wan/wan6');
});

test('banIP: a new or lost internet interface, and the first IPv6, need a run', () => {
  assert.equal(refresh(BOTH), 'run');
  assert.equal(refresh({ ...BOTH_SAVED, UP: 'wan2 wan2_6', V4: 'wan2', V6: 'wan2_6' }), 'run');
  assert.equal(refresh({ UP: 'wan2 wan2_6', V4: 'wan2', V6: 'wan2_6' }), 'run');
  assert.equal(refresh({ ban_ifv6: '', ban_protov6: '0' }), 'run');
  assert.equal(refresh({ ban_ifv4: '', ban_protov4: '0' }), 'run');
  assert.equal(refresh({ RULES: '' }), 'run');
});

test('banIP: a reload with every internet interface down keeps the devices and the rules, and saves nothing', () => {
  const down = { UP: '', V4: '', V6: '' };
  assert.equal(start('reload', down), 'wan/wan6/eth1');
  assert.equal(start('reload', { ...down, ...BOTH_SAVED }), 'wan wan2/wan2_6 wan6/eth1 eth10');
  // PPPoE's IPv6 interface goes with its connection
  assert.equal(start('reload', { ...down, GONE: 'wan6' }), 'wan/wan6/eth1');
  // without rules to keep, the next interface event has to start a run
  assert.match(start('reload', { ...down, RULES: '' }), /error: no wan devices$/);
  assert.match(start('start', down), /error: no wan devices$/);
  assert.match(start('start', { ...down, GONE: 'wan6' }), /error: no wan interface 'wan6'$/);
});
