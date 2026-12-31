// Run the shipped hooks with shell functions standing in for OpenWrt.
// Keep the lock, UCI delta, interface states and conntrack writes local.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { functionsSh } from './openwrt-shell.ts';

const feature = (path: string) =>
  readFileSync(new URL('../../../package/milkflint/milkflint-ui/files/features/' + path, import.meta.url), 'utf8');
const override = (path: string) => readFileSync(new URL('../../../package/milkflint/' + path, import.meta.url), 'utf8');

function run(script: string, env: Record<string, string> = {}): string {
  const root = mkdtempSync(join(tmpdir(), 'milkflint-hook-'));
  try {
    return execFileSync('/bin/sh', ['-c', script.replace(/^\s*\. \/lib\/.*$/gm, '')], {
      cwd: root,
      env: { PATH: '/usr/bin:/bin', ...env },
      encoding: 'utf8',
    }).trim();
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

function hook(path: string, setup: string, env: Record<string, string>): string {
  const body = feature(path).replace('/var/lock/milkflint-ipv6-assign.lock', 'lock').replaceAll('/tmp/.uci/network', 'delta');
  return run(
    setup + '\nrun_hook() {\n' + body + '\n}\n(run_hook) || exit $?\n[ ! -e ct ] || cat ct\n[ ! -d lock ] || echo locked',
    env,
  );
}

const assign = (env: Record<string, string> = {}) =>
  hook(
    'vlans/hotplug.d/iface/34-milkflint-ipv6-assign',
    `
[ "$BUSY" != 1 ] || mkdir lock
[ "$DIRTY" != 1 ] || echo user-edit >delta
sleep() { :; }
uci(){
  case "$2" in
    show) echo "network.zz.ip6assign='60'
network.aa.ip6assign='60'
network.ab.ip6assign='60'
network.guest.ip6assign='64'
network.bad.ip6assign='47'" ;;
    get) case "$3" in
      network.globals.ula_prefix) echo "$ULA";;
      network.guest.ip6assign) echo 64;;
      network.bad.ip6assign) echo 47;;
      network.*.ip6assign) echo 60;;
      network.guest.ip6weight) echo 900;;
      network.aa.ip6weight) if [ -e saved ]; then echo "$SAVED"; else echo "$WEIGHT"; fi;;
      network.*.ip6weight) echo "$REST";;
    esac ;;
    revert) echo "$2 $3"; [ -z "$SAVED" ] || { : >saved; [ "$MORE" != 1 ] || echo user-edit >delta; } ;;
    *) echo "$2 $3";;
  esac
}
ubus(){
  case "$3" in
    status) if [ "$ASSIGNED" = yes ] || { [ "$ASSIGNED" = late ] && [ -d lock ]; }; then echo address; fi ;;
    dump) echo "$PD";;
    reload) echo reload;;
  esac
}
jsonfilter() { cat; }
`,
    { INTERFACE: 'guest', ACTION: 'ifup', ULA: 'fd10::/48', WEIGHT: '1', REST: '2', ...env },
  );

test('prefix assignment bumps only the first interface by length, weight, then name, and releases the lock', () => {
  for (const [WEIGHT, first, n] of [
    ['1', 'ab', 3],
    ['2', 'aa', 3],
    ['4', 'aa', 5],
  ] as const) {
    assert.equal(
      assign({ WEIGHT, ULA: '', PD: '2001:db8::' }),
      `set network.${first}.ip6weight=${n}\nreload\nrevert network.${first}.ip6weight\nreload`,
    );
  }
});

test('a commit by somebody else in between does not leave the bumped weight saved', () => {
  const bumped = 'set network.aa.ip6weight=5\nreload\nrevert network.aa.ip6weight\n';
  assert.equal(assign({ WEIGHT: '4', SAVED: '4' }), `${bumped}reload`);
  assert.equal(assign({ WEIGHT: '4', SAVED: '5' }), `${bumped}set network.aa.ip6weight=4\ncommit network\nreload`);
  // their unsaved edits are not ours to commit
  assert.equal(assign({ WEIGHT: '4', SAVED: '5', MORE: '1' }), `${bumped}set network.aa.ip6weight=4\nreload`);
  // it had none
  assert.equal(
    assign({ WEIGHT: '', REST: '', SAVED: '1' }),
    'set network.aa.ip6weight=1\nreload\nrevert network.aa.ip6weight\ndelete network.aa.ip6weight\ncommit network\nreload',
  );
});

test('ifup does not race another assignment or pending edits, and requires a usable prefix', () => {
  assert.equal(assign({ BUSY: '1' }), 'locked');
  for (const env of [
    { DIRTY: '1' },
    { ASSIGNED: 'late' },
    { ASSIGNED: 'yes' },
    { ULA: '' },
    { ACTION: 'ifdown' },
    { INTERFACE: 'loopback' },
    { INTERFACE: 'bad' },
  ])
    assert.equal(assign(env), '', JSON.stringify(env));
});

const sticky = (env: Record<string, string>) =>
  hook(
    'multi-wan/hotplug.d/iface/16-milkflint-mwan3-sticky',
    `
MWAN3_STATUS_DIR=state CONNTRACK_FILE=ct IPS=ipset
mkdir -p state/iface_state
touch state/iface_state/wan state/iface_state/wan2 ct
uci() { if [ "$3" = mwan3.globals.enabled ]; then echo "$ON"; else echo interface; fi; }
mwan3_init() { :; }
config_get() { if [ "$1" = family ]; then family=$FAMILY; else peer_family=$PEER; fi; }
mwan3_get_iface_id() { id=1; }
mwan3_id2mask() { echo 0x100; }
mwan3_get_iface_hotplug_state() { echo "$STATUS"; }
mwan3_get_true_iface() { true_iface=wan; }
network_get_ipaddr() { address=10.64.1.2; }
network_get_ipaddr6() { address=2001:db8:1::2; }
ipset(){
  case "$1" in
    -n) printf '%s\\n' mwan3_rule_ipv4_web mwan3_rule_ipv6_web foreign;;
    list) echo "Members:
$HOST,0x00000100 timeout 542
$HOST,0x00000200 timeout 60";;
    restore) if [ "$FAIL" = 1 ]; then return 1; fi; cat;;
  esac
}
`,
    { INTERFACE: 'wan', ACTION: 'ifdown', FAMILY: 'ipv4', PEER: 'ipv4', STATUS: 'online', HOST: '192.168.40.9', ON: '1', ...env },
  );

test('sticky failover deletes only the failed mark in this family, then cuts just that address with a healthy peer', () => {
  const v4 = 'del mwan3_rule_ipv4_web 192.168.40.9,0x00000100 -exist';
  for (const ACTION of ['disconnected', 'ifdown']) {
    assert.equal(sticky({ ACTION }), v4 + '\n10.64.1.2');
    assert.equal(
      sticky({ ACTION, FAMILY: 'ipv6', PEER: 'ipv6', HOST: 'fd01::4' }),
      'del mwan3_rule_ipv6_web fd01::4,0x00000100 -exist\n2001:db8:1::2',
    );
  }
  assert.equal(sticky({ STATUS: 'offline' }), v4);
  assert.equal(sticky({ PEER: 'ipv6' }), v4);
  // Stock/LuCI mwan3 configs omit globals.enabled (active unless explicitly 0)
  assert.equal(sticky({ ON: '' }), v4 + '\n10.64.1.2');
  for (const env of [{ ACTION: 'ifup' }, { MWAN3_SHUTDOWN: '1' }, { ON: '0' }, { FAIL: '1' }]) assert.equal(sticky(env), '');
});

// The kernel takes each write for a command, and one with no address in it
// for "end every connection". A shell that hasn't printed yet can send a line
// and its end apart (musl), so the address goes alone.
test('a failed link’s address is written to the connection table without a line end', () => {
  for (const script of [feature('multi-wan/hotplug.d/iface/16-milkflint-mwan3-sticky'), override('mwan3/routing.patch')]) {
    const writes = script.split('\n').filter((line) => /printf .*"\$address" > /.test(line));
    assert.equal(writes.length, 1);
    assert.match(writes[0] ?? '', /printf '%s' "\$address" > /);
  }
});

test('restored Multi-WAN reconciles startup links without restarting it at boot or taking over unmanaged configs', () => {
  const service = feature('multi-wan/init').replace('/etc/init.d/mwan3', './mwan3');
  const sync = (ON: string, enabled = false, running = false, event = 'start') =>
    run(
      `
cat >mwan3 <<'SERVICE'
#!/bin/sh
case "$1" in
 enabled) test "$ENABLED" = true ;;
 running) test "$RUNNING" = true ;;
 enable|disable) echo "$1" ;;
 *) echo "$1"; ! { true >&1000; } 2>/dev/null || echo "without a lock of its own" ;;
esac
SERVICE
chmod +x mwan3
uci(){ echo "$ON"; }
exec 1000>lock
${service}
${event}_service`,
      { ON, ENABLED: String(enabled), RUNNING: String(running) },
    );
  assert.equal(sync('1'), 'enable\nstart');
  assert.equal(sync('1', false, true), 'enable');
  assert.equal(sync('1', true, true), '');
  assert.equal(sync('1', true, true, 'reload'), 'restart');
  assert.equal(sync('0', true, true), 'disable\nstop');
  assert.equal(sync('0'), '');
  assert.equal(sync('', true, true), '');
});

test('the first start’s package install runs for a parcel, or for a service’s script a power cut left aside', () => {
  const service = feature('upgrade/init').replaceAll('/etc/init.d', 'init.d').replaceAll('/usr/lib/milkflint/carried', 'carried');
  const starts = (setup: string) =>
    run(`
mkdir init.d carried
echo '#!/bin/sh' >init.d/samba4
procd_open_instance() { echo runs; }
procd_set_param() { :; }
procd_close_instance() { :; }
${setup}
${service}
start_service`);
  assert.equal(starts(''), '');
  assert.equal(starts('touch carried/manifest.json'), 'runs');
  assert.equal(starts('ln -s /usr/libexec/milkflint/service-off init.d/minidlna'), 'runs');
  assert.equal(starts('mv init.d/samba4 init.d/samba4.milkflint-aside'), 'runs');
});

// procd.sh holds a service's lock on fd 1000 and takes one that is open
// already for its own. A service started with it goes without a lock, and a
// background process keeps it until it ends.
test('a service hands its procd lock to no other service or background process', () => {
  const root = new URL('../../../package/milkflint/milkflint-ui/files/features/', import.meta.url);
  const hands = (line: string) =>
    !/^\s*(#|procd_add_)/.test(line) &&
    !line.includes('1000>&-') &&
    (/(\/etc\/init\.d\/\S+|"\$(svc|DAEMON)") (start|stop|restart|reload)\b/.test(line) || /[^&]&\s*\)?$/.test(line));
  const found = readdirSync(root).filter(
    (name) =>
      existsSync(new URL(name + '/init', root)) &&
      feature(name + '/init')
        .split('\n')
        .some(hands),
  );
  assert.deepEqual(found, []);
});

test('DDNS looks again when a link of its IP version moves, in a setup of LuCI’s too, and leaves the hook’s variables alone', () => {
  const ddnsHook = (env: Record<string, string> = {}) => {
    const body = feature('ddns/hotplug.d/iface/96-milkflint-ddns').replaceAll('/etc/init.d/ddns', './ddns');
    return run(
      `
cat >ddns <<'SVC'
#!/bin/sh
case "$1" in
  enabled) test "$DDNS_ON" = 1 ;;
  restart) echo "restart $2" ;;
esac
SVC
chmod +x ddns
uci() {
  case "$3" in
    mwan3.globals.enabled) echo "$MWAN_ON" ;;
    mwan3.$INTERFACE) echo interface ;;
    mwan3.$INTERFACE.family) echo "$FAMILY" ;;
  esac
}
config_load() { :; }
config_get_bool() {
  case "$2:$3" in
    v4_web:enabled|v6_web:enabled|bound:enabled) eval "$1=1" ;;
    v6_web:use_ipv6) eval "$1=1" ;;
    *) eval "$1=0" ;;
  esac
}
config_get() {
  case "$2:$3" in
    *:ip_source) eval "$1=web" ;;
    bound:bind_network) eval "$1=wan" ;;
    *) eval "$1=''" ;;
  esac
}
config_foreach() {
  for s in v4_web v6_web bound; do "$1" "$s"; done
}
OUTER=kept
run_hook() {
${body}
}
run_hook
echo "outer=$OUTER"
`,
      { ACTION: 'connected', INTERFACE: 'wan', MWAN_ON: '', FAMILY: 'ipv4', DDNS_ON: '1', ...env },
    );
  };
  assert.equal(ddnsHook(), 'restart v4_web\nouter=kept');
  assert.equal(ddnsHook({ INTERFACE: 'wan6', FAMILY: 'ipv6' }), 'restart v6_web\nouter=kept');
  assert.equal(ddnsHook({ MWAN_ON: '0' }), 'outer=kept');
  assert.equal(ddnsHook({ FIRSTCONNECT: '1' }), 'outer=kept');
});

test('a VPN client tunnel that comes up has AdGuard Home’s monitor look at its port at once', () => {
  const body = feature('vpn/hotplug.d/iface/35-milkflint-vpn')
    .replaceAll('/etc/init.d/milkflint-vpn', './vpn-init')
    .replaceAll('/usr/libexec/milkflint/vpn-dns', './vpn-dns')
    .replaceAll('/usr/libexec/milkflint/ovpn-event', './ovpn-event');
  const runVpn = (env: Record<string, string>) =>
    run(
      `
printf '#!/bin/sh\\n' >vpn-init; printf '#!/bin/sh\\n' >vpn-dns; printf '#!/bin/sh\\n' >ovpn-event
chmod +x vpn-init vpn-dns ovpn-event
ubus() { echo "ubus $*"; }
${body}
`,
      env,
    );
  assert.match(
    runVpn({ ACTION: 'ifup', INTERFACE: 'wg_out' }),
    /ubus call service signal \{"name":"milkflint-adguardhome","instance":"monitor","signal":1\}/,
  );
  assert.doesNotMatch(runVpn({ ACTION: 'ifup', INTERFACE: 'lan' }), /milkflint-adguardhome/);
});

test('banIP follows main-table devices by family, drops only stale names and leaves manual links alone', () => {
  const file = override('banip/files/banip-functions.sh');
  const discovery = file.slice(file.indexOf('f_wans() {'), file.indexOf('f_getup() {'));
  const detect = (env: Record<string, string> = {}) =>
    run(
      `
${discovery}
ban_autodetect=$AUTO ban_ifv4="wan wan2" ban_ifv6=wan6 ban_dev="eth1 eth10" ban_ubuscmd=true
network_flush_cache(){ :; }
ip(){ case "$1" in -4) echo "$V4";; -6) echo "$V6";; esac; }
__network_ifstatus(){ case "$3" in *0.0.0.0*) candidates="wan2 wg_out wan wan2 wan_usb";; *::* ) candidates=wan6;; esac; }
network_get_device(){
 case "$2" in
   wan|wan6) dev=eth1;; wan2) dev=eth10;; wan_usb) dev=wwan0;; wg_out) dev=wg_out;; *) return 1;;
 esac
}
f_trim(){ echo "$1"; }
f_log(){ [ "$1" != err ] || exit 1; }
uci(){ :; }
uci_set(){ :; }
uci_remove(){ :; }
uci_add_list(){ [ "$3" != ban_dev ] || echo "+$4"; }
uci_remove_list(){ echo "-$4"; }
f_getif
f_getdev
echo "$ban_ifv4/$ban_ifv6/$ban_dev"
f_wans_changed && echo unstable
:`,
      { AUTO: '1', V4: 'default dev eth10\ndefault via 10.0.0.1 dev eth1', V6: 'default dev eth1', ...env },
    );
  assert.equal(detect(), 'wan wan2/wan6/eth1 eth10');
  assert.equal(detect({ V4: 'default dev eth10', V6: '' }), '-eth1\nwan2//eth10');
  assert.equal(detect({ V4: 'default dev wwan0' }), '+wwan0\n-eth10\nwan_usb/wan6/wwan0 eth1');
  assert.equal(detect({ V4: '', V6: '' }), 'wan wan2/wan6/eth1 eth10');
  assert.equal(detect({ AUTO: '0', V4: 'default dev wwan0' }), 'wan wan2/wan6/eth1 eth10');
});

test('UPnP follows a changed policy once, respecting explicit interfaces, zones and custom config files', () => {
  const service = override('miniupnpd/files/miniupnpd.init')
    .replace('/var/etc/miniupnpd.conf', 'mini.conf')
    .replace('/sys/class/net/', 'net/');
  const refresh = (env: Record<string, string> = {}) =>
    run(
      `
extra_command(){ :; }
${service}
FW=firewall
firewall(){ echo zonewan; }
config_load(){ :; }
config_get_bool(){ active=$ACTIVE; }
config_get(){
  case "$1" in
    external_iface) external_iface=$IFACE;;
    external_iface6) external_iface6=$IFACE6;;
    external_zone) external_zone=$ZONE;;
    config_file) config_file=$FILE;;
  esac
}
enabled(){ [ "$ON" = 1 ]; }
running(){ [ "$RUNNING" = 1 ]; }
restart(){ echo "$ifname/$ifname6"; }
network_flush_cache(){ :; }
ubus(){ echo "$POLICY"; }
jsonfilter(){ case "$4" in *mf_ipv4*) echo wan2;; *mf_ipv6*) echo wan6;; esac; }
# a filter that doesn't ask for the network's own table takes the tunnel too,
# and one without the mask a route to half the internet
__network_ifstatus(){
  case "$3" in
    *"(!@.ip4table || @.ip4table=254)"*"@.target='0.0.0.0' && @.mask=0 && (!@.table || @.table=254)"*) external_iface=wan;;
    *"(!@.ip6table || @.ip6table=254)"*"@.target='::' && @.mask=0 && (!@.table || @.table=254)"*) external_iface6=$WAN6;;
    *) eval "$1=wg_out";;
  esac
}
network_get_device(){
  case "$2" in
    wan) ifname=eth1;; wan2) ifname=pppoe-mf_lan4;; wan6) ifname6=eth1;; wg_out) eval "$1=wg_out";;
    *) unset "$1"; return 1;;
  esac
}
mkdir -p net/eth1 net/pppoe-mf_lan4
echo 3 >net/eth1/ifindex
echo 41 >net/pppoe-mf_lan4/ifindex
echo "$CURRENT" >mini.conf
refresh`,
      { ON: '1', ACTIVE: '1', RUNNING: '1', CURRENT: '# eth1:3 eth1:3', POLICY: 'active', WAN6: 'wan6', ...env },
    );
  assert.equal(refresh(), 'pppoe-mf_lan4/eth1');
  for (const opts of [
    { CURRENT: '# pppoe-mf_lan4:41 eth1:3' },
    { POLICY: '' },
    { IFACE: 'wan' },
    { FILE: 'custom.conf' },
    { ACTIVE: '0' },
    { ON: '0' },
  ])
    assert.equal(refresh(opts), '', JSON.stringify(opts));
  assert.equal(refresh({ RUNNING: '0', CURRENT: '# pppoe-mf_lan4:41 eth1:3' }), 'pppoe-mf_lan4/eth1');
  // connected again: another device under the same name, which the old rules don't match
  assert.equal(refresh({ CURRENT: '# pppoe-mf_lan4:40 eth1:3' }), 'pppoe-mf_lan4/eth1');
  assert.equal(refresh({ ZONE: 'external' }), 'zonewan/zonewan');
  assert.equal(refresh({ ZONE: 'external', IFACE: 'wan2' }), 'pppoe-mf_lan4/zonewan');
  assert.equal(refresh({ ZONE: 'external', IFACE6: 'missing' }), 'zonewan/');
  // no IPv6 on the line: a tunnel's isn't taken in its place
  assert.equal(refresh({ POLICY: '', WAN6: '' }), 'eth1/');
});

/**
 * Runs `script` with miniupnpd's init and a procd that has it running or not. The files v4 and v6 name the network with
 * the default route, each on the device `<network>-dev`; what's done is printed.
 */
const upnp = (script: string, options = ''): string[] =>
  run(
    `
${functionsSh('.')}
extra_command(){ :; }
network_flush_cache(){ :; }
network_get_device(){
  case "$2" in lan) eval "$1=br-lan";; wan*) eval "$1=$2-dev";; *) unset "$1"; return 1;; esac
}
__network_ifstatus(){
  case "$3" in *0.0.0.0*) eval "$1=$(cat v4)";; *) eval "$1=$(cat v6)";; esac
}
enabled(){ :; }
running(){ [ -e running ]; }
logger(){ :; }
uci(){ :; }
# the forward chain is in the file chain, when there's a firewall
nft(){
  case "$1 $5" in
    flush*) echo "flush $5, $(running && echo running || echo stopped)";;
    'list upnp_forward') cat chain 2>/dev/null;;
  esac
}
jsonfilter(){ :; }
ubus(){ [ "$2 $3" != 'service delete' ] || rm -f running; }
procd_open_instance(){ : >running; }
procd_set_param(){ :; }
procd_append_param(){ :; }
procd_close_instance(){
  echo "started on $(grep '^#' etc/miniupnpd.conf)"
  # as miniupnpd does: what's in its lease files
  [ ! -s leases ] && [ ! -s leases6 ] || [ ! -e chain ] || echo 'iif "wan-dev" accept' >chain
}
restart(){ stop_service >/dev/null; rm -f running; start_service; }
${override('miniupnpd/files/miniupnpd.init').replaceAll('/var/etc', 'etc').replace('/sys/class/net/', 'net/')}
FW=fw4
echo "package upnpd
config upnpd 'config'
	option uuid 'nocli'
	option upnp_lease_file 'leases'
	option upnp_lease_file6 'leases6'
	${options}" >upnpd
on(){ echo "$1" >v4; echo "$2" >v6; }
device(){ mkdir -p "net/$1-dev"; echo "$2" >"net/$1-dev/ifindex"; }
device wan 7
device wan2 8
on '' ''
${script}
:`,
  )
    .split('\n')
    .filter((l) => l !== '');

const emptied = ['upnp_forward', 'upnp_prerouting', 'upnp_postrouting'].map((chain) => `flush ${chain}, stopped`);

test('UPnP is stopped without an internet connection, however it was lost, and starts with one', () => {
  // at boot, before any line is up: nothing runs, and what's in the lease files waits
  assert.deepEqual(
    upnp(`
echo mapping >leases; echo pinhole >leases6
start_service
[ ! -e running ] || echo running
[ ! -e etc/miniupnpd.conf ] || echo config
refresh
cat leases leases6`),
    [...emptied, 'mapping', 'pinhole'],
  );
  // up, down, and up again on the device made anew
  assert.deepEqual(
    upnp(`
on wan wan; refresh; refresh
echo mapping >leases
echo down; on '' ''; refresh; refresh; cat leases
echo up; device wan 9; on wan wan; refresh; refresh; cat leases`),
    ['started on # wan-dev:7 wan-dev:7', 'down', ...emptied, 'mapping', 'up', 'started on # wan-dev:9 wan-dev:9', 'mapping'],
  );
  // a settings change while it's down starts nothing either
  assert.deepEqual(upnp(`start_service >/dev/null; start_service; [ ! -e running ] || echo running`), emptied);
});

test('UPnP follows a line with IPv4 or IPv6 alone', () => {
  assert.deepEqual(
    upnp(`
on wan ''; refresh; grep ^ext_ifname etc/miniupnpd.conf
on '' wan; refresh; grep ^ext_ifname etc/miniupnpd.conf
on wan2 wan; refresh; refresh`),
    [
      'started on # wan-dev:7 :',
      'ext_ifname=wan-dev',
      'ext_ifname6=',
      'started on # : wan-dev:7',
      'ext_ifname=',
      'ext_ifname6=wan-dev',
      'started on # wan2-dev:8 wan-dev:7',
    ],
  );
});

test('UPnP starts on the line there is by then, not on the one it was asked to follow', () => {
  // the start waits for another's to end, and the line is lost meanwhile
  assert.deepEqual(upnp(`on wan wan; restart(){ on '' ''; start_service; }; refresh`), emptied);
  assert.deepEqual(upnp(`ifname=old ifname6=old; upnpd_wan; echo "$ifname/$ifname6"`), ['/']);
});

test('UPnP opens its ports again when a reload of the firewall has closed them, and only then', () => {
  const started = 'started on # wan-dev:7 wan-dev:7';
  const reload = `echo '	chain upnp_forward { }' >chain`;
  for (const lease of ['leases', 'leases6']) {
    assert.deepEqual(
      upnp(`
${reload}; on wan wan; refresh
echo nothing open; refresh; ${reload}; refresh
echo open; echo mapping >${lease}; echo 'iif "wan-dev" accept' >chain; refresh; refresh
echo reloaded; ${reload}; refresh; refresh; cat chain ${lease}
echo no firewall; rm chain; refresh; refresh`),
      [started, 'nothing open', 'open', 'reloaded', started, 'iif "wan-dev" accept', 'mapping', 'no firewall'],
      lease,
    );
  }
  // the line made anew within a second: the event for its loss comes after it's back, and the firewall's reload after that
  assert.deepEqual(
    upnp(`
${reload}; on wan wan; refresh
echo mapping >leases; echo 'iif "wan-dev" accept' >chain
device wan 9; refresh; ${reload}; refresh; cat chain`),
    [started, 'started on # wan-dev:9 wan-dev:9', 'started on # wan-dev:9 wan-dev:9', 'iif "wan-dev" accept'],
  );
  // without lease files there's nothing to open them from
  assert.deepEqual(
    upnp(`${reload}; on wan wan; refresh; upnpd_lost || echo no`, `option upnp_lease_file ''\n\toption upnp_lease_file6 ''`),
    [started, 'no'],
  );
});

test('UPnP looks again after a change to the firewall, behind the firewall’s own reload', () => {
  const triggers = run(`
procd_add_reload_trigger(){ echo "reload $*"; }
procd_open_trigger(){ echo open; }
procd_add_config_trigger(){ echo "$PROCD_RELOAD_DELAY $*"; }
procd_close_trigger(){ echo close; }
extra_command(){ :; }
PROCD_RELOAD_DELAY=1000
${override('miniupnpd/files/miniupnpd.init')}
service_triggers`);
  assert.deepEqual(triggers.split('\n'), [
    'reload upnpd',
    'open',
    '2000 config.change firewall /etc/init.d/miniupnpd refresh',
    'close',
  ]);
});

test('UPnP with a config file of its own runs without a line, and turned off it keeps nothing', () => {
  assert.deepEqual(
    upnp(
      `mkdir etc; echo '# mine' >etc/miniupnpd.conf
start_service; refresh`,
      `option config_file 'etc/miniupnpd.conf'`,
    ),
    ['started on # mine'],
  );
  assert.deepEqual(
    upnp(`on wan wan; : >running; : >leases; : >leases6; start_service; refresh; ls`, `option enabled '0'`).filter(
      (l) => !['net', 'upnpd', 'v4', 'v6'].includes(l),
    ),
    emptied,
  );
});

test('UPnP hotplug handles carrier changes and connectivity probes, ignoring renewals and shutdown', () => {
  const hook = override('miniupnpd/files/miniupnpd.hotplug').replace('/etc/init.d/miniupnpd', 'echo');
  for (const ACTION of ['ifup', 'ifdown', 'connected', 'disconnected']) assert.equal(run(hook, { ACTION }), 'refresh');
  // the firewall reloads for a new address, and not for a renewal
  assert.equal(run(hook, { ACTION: 'ifupdate' }), '');
  assert.equal(run(hook, { ACTION: 'ifupdate', IFUPDATE_ADDRESSES: '1' }), 'refresh');
  assert.equal(run(hook, { ACTION: 'ifupdate', IFUPDATE_DATA: '1' }), 'refresh');
  assert.equal(run(hook, { ACTION: 'disconnected', MWAN3_SHUTDOWN: '1' }), '');
});

// $LISTENERS: how many listen for router solicitations on the device, as
// /proc/net/igmp6 has it: the kernel, and odhcpd unless it lost the device
const lostDevice = (env: Record<string, string>) =>
  run(
    `
uci() { echo "dhcp.lan.interface='lan'
dhcp.net1.interface='net1'
dhcp.wan.interface='wan'"; }
option() { case "$1" in dhcp.lan.ra | dhcp.net1.ra) echo server;; dhcp.wan.ra) echo relay;; esac; }
sleep() { :; }
odhcpd() { [ "$1" != running ] || return $STOPPED; echo "$1" >>out; }
mkdir -p net/br-lan.1
echo "7 br-lan ff020000000000000000000000000002 1 00000004 0" >igmp6
[ -z "$LISTENERS" ] || echo "9 br-lan.1 ff020000000000000000000000000002 $LISTENERS 00000004 0" >>igmp6
${feature('vlans/hotplug.d/iface/36-milkflint-odhcpd')
  .replace('uci -q get', 'option')
  .replace('/proc/net/igmp6', 'igmp6')
  .replace('/sys/class/net/', 'net/')
  .replaceAll('/etc/init.d/odhcpd', 'odhcpd')}
wait
[ ! -e out ] || cat out`,
    { ACTION: 'ifup', INTERFACE: 'lan', DEVICE: 'br-lan.1', LISTENERS: '2', STOPPED: '0', ...env },
  );

test('odhcpd restarts only when it no longer listens on the device of a network it advertises on', () => {
  assert.equal(lostDevice({ LISTENERS: '1' }), 'restart');
  assert.equal(lostDevice({ LISTENERS: '1', INTERFACE: 'net1' }), 'restart');
  assert.equal(lostDevice({}), '');
  for (const other of [
    { INTERFACE: 'wan' }, // relays another router's advertisements
    { INTERFACE: 'guest' }, // has none
    { ACTION: 'ifdown' },
    { DEVICE: 'br-lan.9' }, // gone again
    { STOPPED: '1' },
    { LISTENERS: '' }, // no IPv6 on it
  ])
    assert.equal(lostDevice({ LISTENERS: '1', ...other }), '', JSON.stringify(other));
});

// $IN: the ports br-lan has, of eth0 and lan1 (both there) and lan9 (not)
const lostPorts = (env: Record<string, string>) =>
  run(
    `
uci() { case "$3" in
  network) echo "network.@device[0].name='br-lan'"; echo "network.vlandev.name='br-net1'";;
  network.lan.device) echo br-lan.1;;
  network.net1.device) echo br-net1;;
  network.wan.device) echo eth1;;
  "network.@device[0].ports") echo "eth0 lan1 lan9";;
  network.vlandev.ports) echo br-lan.20;;
esac; }
sleep() { [ "$1" != 3 ] || [ -z "$LATE" ] || mkdir -p net/br-lan/brif/eth0; }
network() { echo "$1" >>out; }
logger() { echo "$3" >>out; }
mkdir -p run net/eth0 net/lan1 net/br-net1/brif
[ -n "$GONE" ] || mkdir -p net/br-lan/brif/phy1-ap0
for port in $IN; do mkdir -p net/br-lan/brif/$port; done
[ -z "$BEFORE" ] || mkdir run/milkflint-lost-br-lan
(
${feature('vlans/hotplug.d/iface/37-milkflint-bridge-ports')
  .replaceAll('/sys/class/net/', 'net/')
  .replace('/var/run/', 'run/')
  .replace('/etc/init.d/network', 'network')}
wait
)
[ ! -e out ] || cat out
ls run`,
    { ACTION: 'ifup', INTERFACE: 'lan', IN: '', ...env },
  );

test('the network restarts once when hostapd made the bridge and no port is in it', () => {
  const restarted = 'br-lan has none of its ports: restarting the network\nrestart\nmilkflint-lost-br-lan';
  assert.equal(lostPorts({}), restarted);
  assert.equal(lostPorts({ ACTION: 'ifdown' }), restarted);
  // it didn't help the last time
  assert.equal(lostPorts({ BEFORE: '1' }), 'milkflint-lost-br-lan');
  for (const fine of [
    { IN: 'eth0 lan1' },
    { IN: 'lan1' }, // one was taken out by hand
    { LATE: '1' }, // netifd was still at work
    { GONE: '1' }, // the network was stopped
    { INTERFACE: 'net1' }, // no port of its own is there
    { INTERFACE: 'wan' }, // no bridge
    { INTERFACE: 'wg_out' }, // no device
    { ACTION: 'ifupdate' },
  ])
    assert.equal(lostPorts(fine), '', JSON.stringify(fine));
  // whole again: the next time counts
  assert.equal(lostPorts({ IN: 'eth0 lan1', BEFORE: '1' }), '');
});

// $KNOWN: "<DNS server> <name>" of each lookup that is answered. A time
// server that isn't $TIME_OK never answers.
const clock = (env: Record<string, string>) =>
  run(
    `
uci() { case "$3" in
  system.ntp.server) echo "$SERVERS";;
  system.ntp.enabled) echo "$NTP";;
  dnsproxy.servers.bootstrap) echo "1.1.1.1:53 9.9.9.9:53";;
esac; }
rounds=0
sleep() { [ "$1" != 10 ] || { rounds=$((rounds + 1)); [ $rounds -le 2 ] || { echo "gave up waiting"; exit; }; }; }
nslookup() {
  printf 'Server:\\t\\t%s\\nAddress:\\t%s:53\\n\\n' "$3" "$3"
  case ",$KNOWN," in *",$3 $2,"*) printf 'Name:\\t%s\\nAddress: 5.5.5.%s\\n' "$2" "\${2%%.*}";; *) return 1;; esac
}
ntpd() { [ "$6" = "$TIME_OK" ]; }
kill() { return 1; }
logger() { echo "$3"; }
${feature('dns/bin/dns-clock')}`,
    { SERVERS: '0.pool 1.pool', NTP: '1', KNOWN: '', TIME_OK: '5.5.5.1', ...env },
  );

test('the clock is set through plain DNS only while encrypted DNS finds no time server', () => {
  const set = (name: string) => `encrypted DNS didn't answer, so the clock is set from ${name}, found with plain DNS`;
  assert.equal(clock({ KNOWN: '9.9.9.9 0.pool,9.9.9.9 1.pool' }), set('1.pool'));
  assert.equal(clock({ KNOWN: '1.1.1.1 0.pool', TIME_OK: '5.5.5.0' }), set('0.pool'));
  // none is found, or none answers: it goes on trying
  assert.equal(clock({}), 'gave up waiting');
  assert.equal(clock({ KNOWN: '1.1.1.1 0.pool' }), 'gave up waiting');
  // ntpd can do it: a name is found, or a server is an address
  assert.equal(clock({ KNOWN: '127.0.0.1 1.pool,1.1.1.1 0.pool,1.1.1.1 1.pool' }), '');
  assert.equal(clock({ SERVERS: '0.pool 192.168.1.5', KNOWN: '1.1.1.1 0.pool' }), '');
  assert.equal(clock({ SERVERS: '2001:db8::1', KNOWN: '1.1.1.1 0.pool' }), '');
  assert.equal(clock({ NTP: '0', KNOWN: '1.1.1.1 1.pool' }), '');
  assert.equal(clock({ SERVERS: '', KNOWN: '1.1.1.1 1.pool' }), '');
});

test("the VPN's init leaves what runs alone while its settings can't be read", () => {
  // $WANTED: what vpn-watch exits with (3: they can't be read; 1: no tunnel)
  const reload = (WANTED: string) =>
    run(
      `mkdir lib
printf '#!/bin/sh\\nexit %s\\n' "$WANTED" >lib/vpn-watch
chmod +x lib/vpn-watch
${feature('vpn/init').replace('LIB=/usr/libexec/milkflint', 'LIB=./lib')}
start() { echo start; }
reload_service
echo $?`,
      { WANTED },
    );
  // and says so: a watcher that waits for its forwarder asks again
  assert.equal(reload('3'), '1');
  assert.equal(reload('0'), 'start\n0');
  assert.equal(reload('1'), 'start\n0');
});

// A service's init, and settings-readable as it is, with settings files in
// etc/ of which uci can't read one that says "broken".
const init = (name: string) =>
  `mkdir etc
cat >uci <<'EOF'
#!/bin/sh
[ "$2" = show ] || exec cat "etc/$3"
[ -e "etc/$3" ] && ! grep -q broken "etc/$3"
EOF
cat >readable <<'EOF'
${feature('startup/bin/settings-readable').replace('/etc/config/', 'etc/')}
EOF
chmod +x uci readable
PATH=.:$PATH
${feature(`${name}/init`).replaceAll('/usr/libexec/milkflint/settings-readable', './readable')}`;

test("settings that can't be read take nothing away that runs", () => {
  // $FILE: the settings file there is, saying $TEXT
  const reload = (name: string, FILE: string, TEXT: string) =>
    run(
      `${init(name)}
start() { echo start; }
apply() { echo start; }
echo "$TEXT" >"etc/$FILE"
reload_service
echo $?`,
      { FILE, TEXT },
    );
  const services: Record<string, string[]> = {
    adguardhome: ['adguardhome', 'firewall', 'network', 'milkflint', 'dhcp', 'dnsproxy', 'openvpn'],
    autorate: ['sqm'],
    banip: ['banip', 'milkflint', 'network', 'firewall'],
    'data-statistics': ['milkflint', 'nlbwmon'],
    dnsfilter: ['milkflint', 'firewall', 'network', 'dhcp', 'system'],
    logs: ['milkflint'],
    mdns: ['milkflint', 'network'],
    'network-quality': ['milkflint'],
    priorities: ['milkflint'],
    storage: ['milkflint', 'samba4', 'minidlna', 'network'],
    tailscale: ['milkflint', 'network', 'tailscale'],
    tuning: ['milkflint', 'sqm', 'firewall', 'network'],
    wifi: ['milkflint'],
  };
  const all = Object.entries(services).flatMap(([name, files]) => files.map((file) => [name, file] as const));
  assert.deepEqual(
    all.filter(([name, file]) => reload(name, file, 'broken') !== '1'),
    [],
  );
  // a missing one is no mistake
  for (const name of Object.keys(services)) assert.equal(reload(name, 'other', ''), 'start\n0', name);
});

// Run the hook through the tuning service as rc.common does. A forced
// reload on ifup must record the settings it wrote, just like a normal one.
const queueHook = `
${init('tuning').replaceAll('/usr/libexec/milkflint/', 'write_param ')}
RUN=applied
uci() { [ ! -f "etc/$3" ] || cat "etc/$3"; }
write_param() {
  [ "$#" = 1 ] || return 0
  echo "$1"
  [ "$1" != "$FAIL" ]
}
tuning() (
  [ "$1" = reload ] || exit 1
  shift
  reload_service "$@"
)
run_hook() {
${feature('../cake-ecn.hotplug').replace('/etc/init.d/milkflint-tuning', 'tuning')}
}`;
const queueWrites = 'cake-ecn\ncake-shaper\nifb-direct\ncake-dscp';

test('an ifup leaves Smart Queue alone while its settings are unreadable', () => {
  const apply = (ACTION: string, FILE: string) => run(`${queueHook}\necho broken >"etc/$FILE"\nrun_hook`, { ACTION, FILE });
  for (const file of ['milkflint', 'sqm', 'firewall', 'network']) assert.equal(apply('ifup', file), '', file);
  assert.equal(apply('ifdown', 'other'), '');
  assert.equal(apply('ifup', 'other'), queueWrites);
});

test('an ifup that cannot restore a queue setting lets the next reload retry it', () => {
  const retry = (REFUSE: string) =>
    run(
      `${queueHook}
run_hook >/dev/null
FAIL=$REFUSE
[ "$FAIL" != broken ] || echo broken > etc/milkflint
run_hook >/dev/null
echo ok > etc/milkflint
FAIL=
apply_queues
apply_queues`,
      { ACTION: 'ifup', REFUSE },
    );
  assert.equal(retry('none'), '');
  for (const module of queueWrites.split('\n')) assert.equal(retry(module), module);
  assert.equal(retry('broken'), queueWrites);
});

test('a reload can undo settings applied during ifup, even if they changed back before the service reloaded', () => {
  const calls = run(
    `${queueHook}
run_hook >/dev/null
echo 300 >etc/milkflint.cake.wake_slack
echo 0 >etc/milkflint.cake.ifb_direct
run_hook
rm etc/milkflint.cake.wake_slack etc/milkflint.cake.ifb_direct
apply_queues
apply_queues`,
    { ACTION: 'ifup' },
  );
  assert.equal(calls, `${queueWrites}\ncake-shaper\nifb-direct`);
});

test("a start keeps the usage history while the settings can't be read", () => {
  const kept = (TEXT: string) =>
    run(
      `${init('data-statistics').replaceAll('/root/milkflint-usage', 'kept')}
move_db() { :; }
mkdir kept
echo "$TEXT" >etc/milkflint
start_service
[ ! -d kept ] || echo kept`,
      { TEXT },
    );
  assert.equal(kept('broken'), 'kept');
  assert.equal(kept(''), '', 'turned off');
});

test("encrypted DNS stays as it is while its settings can't be read", () => {
  // $FILE: dnsproxy's settings (none: no such file), its global.enabled in them
  const dns = (FILE: string, does = 'reload') =>
    run(
      `${init('dns').replaceAll('/etc/init.d/dnsproxy', './dnsproxy')}
cat >dnsproxy <<'EOF'
#!/bin/sh
case "$1" in enabled | running) ;; *) echo "$1" ;; esac
EOF
chmod +x dnsproxy
[ "$FILE" = none ] || echo "$FILE" | tee etc/dnsproxy >etc/dnsproxy.global.enabled
${does}_service
echo $?`,
      { FILE },
    );
  assert.equal(dns('broken'), '1');
  assert.equal(dns('broken', 'start'), '1');
  assert.equal(dns('1'), 'enable\nrestart\n0');
  assert.equal(dns('0'), 'stop\ndisable\n0');
  assert.equal(dns('none'), 'stop\ndisable\n0');
});

test("a tunnel's forwarder is stopped for its new device only when the reload can start it again", () => {
  // $WANTED: what vpn-watch exits with (3: the settings can't be read)
  const up = (WANTED: string, INDEX = '9') =>
    run(
      `mkdir -p net/wg_out proc/7
echo "$INDEX" >net/wg_out/ifindex
printf 'A=b\\0MILKFLINT_TUNNEL_INDEX=4\\0' >proc/7/environ
for f in init dns watch; do printf '#!/bin/sh\nexit 0\n' >vpn-$f; done
printf '#!/bin/sh\nexit %s\n' "$WANTED" >vpn-watch
printf '#!/bin/sh\necho "$1"\n' >vpn-init
chmod +x vpn-*
ubus() { case "$*" in *delete*) echo "$3 $4"; rm -r proc/7;; esac; }
jsonfilter() { echo 7; }
${feature('vpn/hotplug.d/iface/35-milkflint-vpn')
  .replaceAll('/etc/init.d/milkflint-vpn', './vpn-init')
  .replaceAll('/usr/libexec/milkflint/', './')
  .replaceAll('/sys/class/net/', 'net/')
  .replaceAll('/proc/', 'proc/')}`,
      { ACTION: 'ifup', INTERFACE: 'wg_out', WANTED, INDEX },
    );
  assert.equal(up('0'), 'delete {"name":"milkflint-vpn","instance":"dns_wg_out"}\nreload');
  assert.equal(up('3'), '');
  assert.equal(up('0', '4'), '', 'the device it was started for');
});

test('a mode switch that died leaves none of its changes, saved or not, on top of the configs put back', () => {
  const out = run(
    `mkdir -p config copy uci
for c in network dhcp; do echo old >copy/$c; echo new >config/$c; echo half >uci/$c; done
echo new >config/milkflint_router
echo half >uci/milkflint_router
: >copy/.complete
flock() { [ "$1" = 9 ] && [ -e /dev/fd/9 ] && echo protected; }
kill() { return 1; }
jsonfilter() { case "$4" in @.state) echo switching;; @.pid) echo 7;; esac; }
ubus() { :; }
logger() { :; }
reload_config() { :; }
stopped() { echo "$1"; }
set -- 7
${feature('mode/bin/mode-switch-watchdog')
  .replace('COPY=/tmp/milkflint/mode-before', 'COPY=copy')
  .replaceAll('/etc/config/', 'config/')
  .replaceAll('/tmp/.uci/', 'uci/')
  .replace('/usr/libexec/milkflint/mode-switch ', 'stopped ')}
cat config/network config/dhcp
ls config uci`,
  );
  assert.equal(out, 'protected\nstopped-halfway\nold\nold\nconfig:\ndhcp\nnetwork\n\nuci:');
});
