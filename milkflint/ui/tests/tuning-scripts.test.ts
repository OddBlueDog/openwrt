// The router's own scripts behind the Performance Tuning page's settings, run for
// real against a pretend /sys and uci: what they write for each setting, and
// that the page reads each setting the same way.
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { cakeExtrasOf } from '../src/features/sqm/cake-extras.ts';
import { downloadTargetMs, type NetIf, rttWan } from '../src/features/sqm/model.ts';
import { rttOf, rwndAutoMs } from '../src/features/sqm/rtt.ts';
import { aqlAutoTotal, aqlTotalOf, L4S_DEFAULT, RX_DELAY_DEFAULT, readKnobs } from '../src/features/tuning/knobs.ts';
import { functionsSh, uciExport } from './openwrt-shell.ts';

const scripts = fileURLToPath(new URL('../../../package/milkflint/milkflint-ui/files/features/tuning/bin/', import.meta.url));
const root = mkdtempSync(join(tmpdir(), 'tuning-scripts-'));
after(() => {
  rmSync(root, { recursive: true, force: true });
});

const cakeParams = join(root, 'sch_cake');
const ctParams = join(root, 'nf_conntrack');
const wifiParams = join(root, 'mt76_connac_lib');
const ethParams = join(root, 'mtk_eth');
// ifb's module folder (/sys/module/ifb), its parameters in it
const ifbModule = join(root, 'ifb');
const ifbParams = join(ifbModule, 'parameters');
const radio = join(root, 'ieee80211', 'phy0');
mkdirSync(cakeParams);
mkdirSync(ctParams);
mkdirSync(wifiParams);
mkdirSync(ethParams);
mkdirSync(ifbParams, { recursive: true });
mkdirSync(radio, { recursive: true });
mkdirSync(join(root, 'bin'));
// uci -q get <option>: from the environment (UCI_ and the option, with . @ [ ]
// as _), failing if unset, as uci does;
// uci -q show <config>.<section>: every option of it that's set; of a whole
// config, each section's (the section is what's before the first _)
writeFileSync(
  join(root, 'bin', 'uci'),
  `#!/bin/sh
if [ "$2" = show ]; then
	p="UCI_$(echo "$3" | tr . _)_"
	env | while IFS='=' read -r k v; do
		case "$k" in "$p"*) ;; *) continue ;; esac
		o=\${k#"$p"}
		case "$3" in *.*) ;; *) o="\${o%%_*}.\${o#*_}" ;; esac
		printf "%s.%s='%s'\\n" "$3" "$o" "$v"
	done
	exit 0
fi
n=$(echo "$3" | tr '.@[]' '____')
eval "[ -n \\"\\\${UCI_$n+x}\\" ]" || exit 1
eval "printf '%s\\n' \\"\\$UCI_$n\\""
`,
);
writeFileSync(join(root, 'bin', 'logger'), '#!/bin/sh\nexit 0\n');
// iw phy <phy> info: phy0 is 2.4 GHz, phy1 5 GHz, phy2 6 GHz
writeFileSync(
  join(root, 'bin', 'iw'),
  `#!/bin/sh
case "$2" in
phy0) echo "Wiphy phy0"; echo "	Band 1:" ;;
phy1) echo "Wiphy phy1"; echo "	Band 2:" ;;
phy2) echo "Wiphy phy2"; echo "	Band 4:" ;;
esac
`,
);
chmodSync(join(root, 'bin', 'uci'), 0o755);
chmodSync(join(root, 'bin', 'logger'), 0o755);
chmodSync(join(root, 'bin', 'iw'), 0o755);
// OpenWrt's shell libraries for the scripts that read configs: config_load
// reads <root>/etc/config (each test writes the configs it needs), and
// netifd's devices for a network come from the environment, NET_L3_<network>
// (network_get_device) and NET_DEV_<network> (network_get_physdev), none
// unless set
const configDir = join(root, 'etc', 'config');
mkdirSync(configDir, { recursive: true });
mkdirSync(join(root, 'lib', 'functions'), { recursive: true });
writeFileSync(join(root, 'lib', 'functions.sh'), functionsSh(configDir));
writeFileSync(
  join(root, 'lib', 'functions', 'network.sh'),
  [
    'network_get_device() { local v; eval "v=\\${NET_L3_$2:-}"; [ -n "$v" ] || return 1; eval "$1=\\$v"; }',
    'network_get_physdev() { local v; eval "v=\\${NET_DEV_$2:-}"; [ -n "$v" ] || return 1; eval "$1=\\$v"; }',
    '',
  ].join('\n'),
);

/** A script's copy with /sys pointing at the pretend files; its path */
function stage(name: string, dir = scripts): string {
  const text = readFileSync(join(dir, name), 'utf8')
    .replaceAll('/sys/module/sch_cake/parameters', cakeParams)
    .replaceAll('/sys/module/nf_conntrack/parameters', ctParams)
    .replaceAll('/sys/module/mt76_connac_lib/parameters', wifiParams)
    .replaceAll('/sys/module/mtk_eth/parameters', ethParams)
    .replaceAll('/sys/module/ifb', ifbModule)
    .replaceAll('/sys/module/', join(root, 'forward-sys') + '/')
    .replaceAll('/var/run/milkflint-tuning', join(root, 'forward-run'))
    .replaceAll('/sys/kernel/debug/ieee80211', join(root, 'ieee80211'))
    .replaceAll('. /lib/functions.sh', `. ${join(root, 'lib', 'functions.sh')}`)
    .replaceAll('. /lib/functions/network.sh', `. ${join(root, 'lib', 'functions', 'network.sh')}`);
  const path = join(root, name);
  writeFileSync(path, text);
  return path;
}

/** The environment a script runs in: the pretend tools first; settings are uci option to value */
function envOf(settings: Record<string, string>, more: Record<string, string> = {}): Record<string, string> {
  const env: Record<string, string> = { PATH: `${join(root, 'bin')}:${process.env['PATH'] ?? ''}`, ...more };
  for (const [option, value] of Object.entries(settings)) env[`UCI_${option.replaceAll('.', '_')}`] = value;
  return env;
}

/** Runs a script with /sys pointing at the pretend files; settings are uci option to value */
function run(name: string, settings: Record<string, string>, args: string[] = [], dir = scripts): void {
  execFileSync('sh', [stage(name, dir), ...args], { env: envOf(settings), stdio: 'pipe' });
}

function aql(settings: Record<string, string>): { limits: string; total: number } {
  writeFileSync(join(radio, 'aql_txq_limit'), '');
  writeFileSync(join(radio, 'aql_threshold'), '');
  run('wifi-aql', settings);
  return {
    limits: readFileSync(join(radio, 'aql_txq_limit'), 'utf8').trim(),
    total: Number(readFileSync(join(radio, 'aql_threshold'), 'utf8')),
  };
}

test('wifi-aql: the limits and the total for each setting', () => {
  const be = 'milkflint.wifi.aql_be';
  const total = 'milkflint.wifi.aql_threshold';
  assert.deepEqual(aql({}), { limits: '2 2500 5000', total: 6000 });
  assert.deepEqual(aql({ [be]: 'off' }), { limits: '2 5000 12000', total: 24_000 });
  assert.deepEqual(aql({ [be]: '3000 8000' }), { limits: '2 3000 8000', total: 9600 });
  assert.deepEqual(aql({ [be]: '03000 08000' }), { limits: '2 03000 08000', total: 9600 });
  assert.deepEqual(aql({ [be]: 'junk' }), { limits: '2 2500 5000', total: 6000 });
  assert.deepEqual(aql({ [total]: '8000' }), { limits: '2 2500 5000', total: 8000 });
  assert.deepEqual(aql({ [total]: '08000' }), { limits: '2 2500 5000', total: 8000 });
  assert.deepEqual(aql({ [total]: '24000' }), { limits: '2 2500 5000', total: 24_000 });
  assert.deepEqual(aql({ [be]: 'off', [total]: '12000' }), { limits: '2 5000 12000', total: 12_000 });
  // never under the high limit, so a device on its own isn't held back; automatic instead
  assert.deepEqual(aql({ [total]: '4999' }), { limits: '2 2500 5000', total: 6000 });
  assert.deepEqual(aql({ [be]: 'off', [total]: '9000' }), { limits: '2 5000 12000', total: 24_000 });
  assert.deepEqual(aql({ [be]: '3000 8000', [total]: '7999' }), { limits: '2 3000 8000', total: 9600 });
  assert.deepEqual(aql({ [total]: '50001' }), { limits: '2 2500 5000', total: 6000 });
  assert.deepEqual(aql({ [total]: 'abc' }), { limits: '2 2500 5000', total: 6000 });
  assert.deepEqual(aql({ [total]: '-1' }), { limits: '2 2500 5000', total: 6000 });
});

test('wifi-aql and the page agree on the automatic total, and on what is automatic', () => {
  assert.equal(aql({}).total, aqlAutoTotal(5000, false));
  assert.equal(aql({ 'milkflint.wifi.aql_be': 'off' }).total, aqlAutoTotal(12_000, true));
  assert.equal(aql({ 'milkflint.wifi.aql_be': '3000 8000' }).total, aqlAutoTotal(8000, false));
  for (const v of ['abc', '-1', '1234567', '']) {
    assert.equal(aqlTotalOf(v).aqlTotal, 'auto', v);
    assert.equal(aql({ 'milkflint.wifi.aql_threshold': v }).total, 6000, v);
  }
});

function cake(settings: Record<string, string>): { fail: number; ramp: number } {
  writeFileSync(join(cakeParams, 'ecn_fail_count'), '');
  writeFileSync(join(cakeParams, 'l4s_ramp'), '');
  run('cake-ecn', settings);
  return {
    fail: Number(readFileSync(join(cakeParams, 'ecn_fail_count'), 'utf8')),
    ramp: Number(readFileSync(join(cakeParams, 'l4s_ramp'), 'utf8')),
  };
}

test('cake-ecn: where L4S marking starts, for each setting, as the page reads it', () => {
  const pageRamp = (v: string): number => {
    const l4s = readKnobs((section, option) => (section === 'cake' && option === 'l4s' ? v : undefined)).l4s;
    return l4s === '' ? L4S_DEFAULT : Number(l4s);
  };
  for (const [v, want] of [
    ['100', 100],
    ['60', 60],
    ['060', 60],
    ['200', 200],
    ['20', 20],
    ['400', 400],
    ['0', 0],
    ['00', 0],
    ['19', 100],
    ['401', 100],
    ['off', 100],
    ['-1', 100],
    ['1234567', 100],
  ] as const) {
    assert.equal(cake({ 'milkflint.cake.l4s': v }).ramp, want, v);
    assert.equal(pageRamp(v), want, `page, ${v}`);
  }
  assert.equal(cake({}).ramp, 100);
});

test('cake-ecn: the ECN drop setting beside it is untouched', () => {
  assert.deepEqual(cake({}), { fail: 8, ramp: 100 });
  assert.deepEqual(cake({ 'milkflint.cake.ecn_drop': '0', 'milkflint.cake.l4s': '0' }), { fail: 0, ramp: 0 });
  assert.deepEqual(cake({ 'milkflint.cake.ecn_drop': '256', 'milkflint.cake.l4s': '60' }), { fail: 256, ramp: 60 });
});

test('cake-ecn: an image whose sch_cake has no L4S ramp is left alone', () => {
  rmSync(join(cakeParams, 'l4s_ramp'));
  writeFileSync(join(cakeParams, 'ecn_fail_count'), '');
  run('cake-ecn', { 'milkflint.cake.l4s': '60', 'milkflint.cake.ecn_drop': '16' });
  assert.equal(Number(readFileSync(join(cakeParams, 'ecn_fail_count'), 'utf8')), 16);
});

function rxDelay(settings: Record<string, string>): number {
  writeFileSync(join(ethParams, 'rx_dim_max_us'), '');
  run('rx-delay', settings);
  return Number(readFileSync(join(ethParams, 'rx_dim_max_us'), 'utf8'));
}

test('rx-delay: unset is the default, 80 µs, as the page shows it; a choice is written as set', () => {
  assert.equal(rxDelay({}), 80);
  assert.equal(rxDelay({}), RX_DELAY_DEFAULT);
  assert.equal(readKnobs(() => undefined).rxDelay, '');
  // 40, the driver's own default and MilkFlint's earlier one, now a choice
  for (const [v, want] of [
    ['40', 40],
    ['160', 160],
    ['0', 0],
    ['060', 60],
  ] as const) {
    assert.equal(rxDelay({ 'milkflint.steering.rx_delay': v }), want, v);
  }
  // what the script would ignore is the default, and the page reads it so too
  for (const v of ['abc', '-5', '1001', '2.5']) {
    assert.equal(rxDelay({ 'milkflint.steering.rx_delay': v }), 80, v);
    assert.equal(readKnobs((s, o) => (s === 'steering' && o === 'rx_delay' ? v : undefined)).rxDelay, '', `page, ${v}`);
  }
});

function ethDim(settings: Record<string, string>): { perRing: string; qdma: string } {
  writeFileSync(join(ethParams, 'rx_dim_per_ring'), '');
  writeFileSync(join(ethParams, 'qdma_tx_dim'), '');
  run('eth-dim', settings);
  return {
    perRing: readFileSync(join(ethParams, 'rx_dim_per_ring'), 'utf8').trim(),
    qdma: readFileSync(join(ethParams, 'qdma_tx_dim'), 'utf8').trim(),
  };
}

test('eth-dim: each switch on only with "1", as the page reads it; off otherwise, so clearing it takes', () => {
  assert.deepEqual(ethDim({}), { perRing: 'N', qdma: 'N' });
  assert.deepEqual(ethDim({ 'milkflint.steering.rx_dim_per_ring': '1' }), { perRing: 'Y', qdma: 'N' });
  assert.deepEqual(ethDim({ 'milkflint.steering.qdma_tx_dim': '1' }), { perRing: 'N', qdma: 'Y' });
  for (const v of ['0', 'Y', 'yes', 'on', '1; reboot', '']) {
    assert.deepEqual(ethDim({ 'milkflint.steering.rx_dim_per_ring': v, 'milkflint.steering.qdma_tx_dim': v }), {
      perRing: 'N',
      qdma: 'N',
    });
    const k = readKnobs((section) => (section === 'steering' ? v : undefined));
    assert.equal(k.rxDimPerRing || k.qdmaTxDim, false, v);
  }
});

test('eth-dim: an image without a parameter: the other is still set, and nothing is made', () => {
  rmSync(join(ethParams, 'rx_dim_per_ring'), { force: true });
  writeFileSync(join(ethParams, 'qdma_tx_dim'), '');
  run('eth-dim', { 'milkflint.steering.rx_dim_per_ring': '1', 'milkflint.steering.qdma_tx_dim': '1' });
  assert.equal(existsSync(join(ethParams, 'rx_dim_per_ring')), false);
  assert.equal(readFileSync(join(ethParams, 'qdma_tx_dim'), 'utf8').trim(), 'Y');
  rmSync(join(ethParams, 'qdma_tx_dim'), { force: true });
  run('eth-dim', { 'milkflint.steering.qdma_tx_dim': '1' });
  assert.equal(existsSync(join(ethParams, 'qdma_tx_dim')), false);
});

function shaper(settings: Record<string, string>, param = 'sparse_ahead_us'): number {
  writeFileSync(join(cakeParams, param), '');
  run('cake-shaper', settings);
  return Number(readFileSync(join(cakeParams, param), 'utf8'));
}

test('cake-shaper: nothing set is off, so clearing a setting takes', () => {
  assert.equal(shaper({}), 0);
  assert.equal(shaper({ 'milkflint.cake.sparse_ahead': '250' }), 250);
  assert.equal(shaper({}), 0);
  assert.equal(shaper({ 'milkflint.cake.wake_slack': '300' }, 'wake_slack_us'), 300);
  assert.equal(shaper({}, 'wake_slack_us'), 0);
});

test('cake-shaper: how far ahead and how late, 1 to 1000 µs, as the page reads it; anything else off', () => {
  for (const [v, want] of [
    ['100', 100],
    ['250', 250],
    ['500', 500],
    ['0500', 500],
    ['1', 1],
    ['1000', 1000],
    ['0', 0],
    ['00', 0],
    ['1001', 0],
    ['01000', 0],
    ['99999', 0],
    ['-1', 0],
    ['2.5', 0],
    ['250us', 0],
    ['1; reboot', 0],
  ] as const) {
    assert.equal(shaper({ 'milkflint.cake.sparse_ahead': v }), want, v);
    const page = cakeExtrasOf(v).sparseAhead;
    assert.equal(page === '' ? 0 : Number(page), want, `page, ${v}`);
    assert.equal(shaper({ 'milkflint.cake.wake_slack': v }, 'wake_slack_us'), want, `late, ${v}`);
  }
});

test('cake-shaper: a sch_cake without the parameter: nothing is made', () => {
  for (const p of ['sparse_ahead_us', 'wake_slack_us']) rmSync(join(cakeParams, p), { force: true });
  run('cake-shaper', { 'milkflint.cake.sparse_ahead': '100', 'milkflint.cake.wake_slack': '300' });
  for (const p of ['sparse_ahead_us', 'wake_slack_us']) assert.equal(existsSync(join(cakeParams, p)), false, p);
});

test('a first boot drops the saved CAKE settings no sch_cake here has, whichever are there, and no others', () => {
  const defaults = readFileSync(
    new URL('../../../package/milkflint/milkflint-ui/files/uci-defaults.sh', import.meta.url),
    'utf8',
  );
  const gone = defaults.split('\n').filter((l) => l.startsWith('uci -q delete milkflint.cake.'));
  assert.equal(gone.length, 2);
  const dir = mkdtempSync(join(root, 'first-boot-'));
  // uci delete: fails for an option that isn't saved, as uci's does; commit: what's saved from then on
  writeFileSync(
    join(dir, 'uci'),
    `#!/bin/sh
cd '${dir}'
[ "$1" = -q ] && shift
case "$1" in
delete) grep -qx "$2" pending || exit 1; grep -vx "$2" pending > next; mv next pending ;;
commit) cp pending saved ;;
esac
`,
  );
  chmodSync(join(dir, 'uci'), 0o755);
  const DROP = 'milkflint.cake.drop_one_segment';
  const INTERVAL = 'milkflint.cake.rtt_interval';
  const kept = ['milkflint.cake.sparse_ahead', RTT];
  for (const old of [[], [DROP], [INTERVAL], [INTERVAL, DROP]]) {
    for (const f of ['pending', 'saved']) writeFileSync(join(dir, f), `${[...old, ...kept].join('\n')}\n`);
    execFileSync('sh', ['-c', `${gone.join('\n')}\ntrue`], { env: { PATH: `${dir}:/usr/bin:/bin` } });
    assert.deepEqual(readFileSync(join(dir, 'saved'), 'utf8').trim().split('\n'), kept, old.join(' '));
  }
});

// The round trips (More settings): sch_cake's rtt_track and the one that
// uses it, rwnd_clamp, with the devices cake-shaper names in rtt_wan.

const RTT = 'milkflint.cake.rtt_track';
const RWND = 'milkflint.cake.rwnd_clamp';
const RTT_PARAMS = ['rtt_track', 'rtt_wan', 'rwnd_clamp'] as const;
type RttParam = (typeof RTT_PARAMS)[number];

interface Zone {
  enabled?: string;
  masq?: string;
  masq6?: string;
  /** its networks, space-separated */
  network?: string;
  /** devices of its own, space-separated */
  device?: string;
}

/** The configs cake-shaper reads for rtt_wan: the firewall's zones by name, and sqm's queues */
function rttConfigs(zones: Record<string, Zone>, queues: Record<string, Record<string, string>>): void {
  writeFileSync(
    join(configDir, 'firewall'),
    uciExport('firewall', 'zone', Object.fromEntries(Object.entries(zones).map(([name, z]) => [`zone_${name}`, { name, ...z }]))),
  );
  writeFileSync(join(configDir, 'sqm'), uciExport('sqm', 'queue', queues));
}

function rttConfigsGone(): void {
  rmSync(join(configDir, 'firewall'), { force: true });
  rmSync(join(configDir, 'sqm'), { force: true });
}

const ZONES: Record<string, Zone> = { lan: { network: 'lan' }, wan: { network: 'wan wan6' } };
/** a WAN on eth1 by DHCP, its IPv6 on the same device */
const DHCP = {
  'network.wan.proto': 'dhcp',
  'network.wan.device': 'eth1',
  'network.wan6.proto': 'dhcpv6',
  'network.wan6.device': '@wan',
};
const queueOn = (iface: string, more: Record<string, string> = {}): Record<string, string> => ({
  enabled: '1',
  interface: iface,
  download: '500000',
  upload: '50000',
  ...more,
});

/** cake-shaper wan: the devices it names, with these zones, queues, uci options (network's) and netifd's devices (NET_L3_<network>, NET_DEV_<network>) */
function wanNames(
  zones: Record<string, Zone>,
  queues: Record<string, Record<string, string>>,
  uci: Record<string, string>,
  netifd: Record<string, string> = {},
): string {
  rttConfigs(zones, queues);
  try {
    return execFileSync('sh', [stage('cake-shaper'), 'wan'], { env: envOf(uci, netifd), encoding: 'utf8' }).trim();
  } finally {
    rttConfigsGone();
  }
}

test('cake-shaper wan: a plain WAN, by DHCP: the device Smart Queue shapes there', () => {
  assert.equal(wanNames(ZONES, { eth1: queueOn('eth1') }, DHCP, { NET_L3_wan: 'eth1', NET_DEV_wan: 'eth1' }), 'eth1');
  // netifd hasn't set it up yet (at boot): the network's own device
  assert.equal(wanNames(ZONES, { eth1: queueOn('eth1') }, DHCP), 'eth1');
  // multi-queue CAKE is the same device
  assert.equal(wanNames(ZONES, { eth1: queueOn('eth1', { use_mq: '1', use_mq_egress: '1' }) }, DHCP), 'eth1');
  // Smart Queue off: nothing named
  assert.equal(wanNames(ZONES, { eth1: queueOn('eth1', { enabled: '0' }) }, DHCP), '');
  assert.equal(wanNames(ZONES, {}, DHCP), '');
});

test('the page and cake-shaper skip WAN zones fw4 disables or rejects', () => {
  for (const [options, active] of [
    [{ enabled: 'yes', masq: 'off', masq6: 'on' }, true],
    [{ enabled: 'false' }, false],
    [{ enabled: '0' }, false],
    [{ enabled: 'enabled' }, false],
    [{ masq: 'maybe' }, false],
    [{ masq6: '2' }, false],
  ] as const) {
    const zone = { name: 'wan', device: 'eth1', ...options };
    const page = rttWan([{ '.name': 'outside', '.type': 'zone', ...zone }], { config: [], interfaces: [] });
    const named = wanNames({ wan: zone }, { q: queueOn('eth1') }, DHCP);
    assert.equal(named, active ? 'eth1' : '', JSON.stringify(options));
    assert.deepEqual(page.devices, active ? ['eth1'] : [], JSON.stringify(options));
  }
});

test('cake-shaper wan: PPPoE: the session’s device, connected or not; never the port under it', () => {
  const pppoe = { ...DHCP, 'network.wan.proto': 'pppoe' };
  const queue = { wan: queueOn('pppoe-wan') };
  assert.equal(wanNames(ZONES, queue, pppoe, { NET_L3_wan: 'pppoe-wan', NET_DEV_wan: 'eth1' }), 'pppoe-wan');
  assert.equal(wanNames(ZONES, queue, pppoe), 'pppoe-wan');
  // Smart Queue on the port under PPPoE (the page says so): CAKE can't read the session's packets there
  assert.equal(wanNames(ZONES, { wan: queueOn('eth1') }, pppoe, { NET_L3_wan: 'pppoe-wan', NET_DEV_wan: 'eth1' }), '');
  // ... nor through wan6, an alias whose device netifd gives as the port
  assert.equal(
    wanNames(ZONES, { wan: queueOn('eth1') }, pppoe, { NET_L3_wan: 'pppoe-wan', NET_DEV_wan: 'eth1', NET_DEV_wan6: 'eth1' }),
    '',
  );
});

test('cake-shaper wan: named PPPoE on a VLAN beside USB, IPv6, subnet and tunnel queues', () => {
  const zones = { wan: { network: 'mfwan_lan4 wan6 mobile' } };
  const uci = {
    'network.mfwan_lan4.proto': 'pppoe',
    'network.mfwan_lan4.device': 'lan4.40',
    'network.mfwan_lan4.pppname': 'pppoe-mf4',
    'network.wan6.device': '@mfwan_lan4',
    'network.mobile.proto': 'qmi',
  };
  for (const usb of ['usb0', 'wwan0']) {
    const queues = Object.fromEntries(
      ['br-net3', 'wg_out', 'lan4.40', 'pppoe-mf4', 'ovpn_out', usb].map((dev, i) => ['q' + String(i), queueOn(dev)]),
    );
    const netifd = { NET_L3_mobile: usb, NET_DEV_wan6: 'lan4.40', NET_L3_wan6: 'pppoe-mf4' };
    assert.equal(wanNames(zones, queues, uci, netifd), 'pppoe-mf4,' + usb);
    assert.equal(wanNames(zones, queues, uci), 'pppoe-mf4');
  }
});

test('cake-shaper wan: the internet on a network that isn’t called wan: whichever of the wan zone’s Smart Queue is on', () => {
  // a PPPoE network made by hand, with wan still there on another port
  const zones = { ...ZONES, wan: { network: 'wan wan6 dsl' } };
  const uci = { ...DHCP, 'network.dsl.proto': 'pppoe', 'network.dsl.device': 'eth1.7' };
  assert.equal(wanNames(zones, { q: queueOn('pppoe-dsl') }, uci, { NET_L3_wan: 'eth1' }), 'pppoe-dsl');
  assert.equal(wanNames(zones, { q: queueOn('eth1.7') }, uci, { NET_L3_wan: 'eth1' }), '');
});

test('cake-shaper wan: a VLAN’d WAN and a modem: the device netifd has, a path for one left out', () => {
  assert.equal(
    wanNames(ZONES, { wan: queueOn('eth1.7') }, { ...DHCP, 'network.wan.device': 'eth1.7' }, { NET_L3_wan: 'eth1.7' }),
    'eth1.7',
  );
  // PPPoE over a VLAN
  assert.equal(
    wanNames(
      ZONES,
      { wan: queueOn('pppoe-wan') },
      { 'network.wan.proto': 'pppoe', 'network.wan.device': 'eth1.7' },
      { NET_L3_wan: 'pppoe-wan', NET_DEV_wan: 'eth1.7' },
    ),
    'pppoe-wan',
  );
  // a QMI modem's network: its device option is a path, its device netifd's
  const zones = { ...ZONES, wan: { network: 'wan wan6 wwan' } };
  assert.equal(
    wanNames(
      zones,
      { wwan: queueOn('wwan0') },
      { ...DHCP, 'network.wwan.proto': 'qmi', 'network.wwan.device': '/sys/bus/usb/devices/2-1:1.4' },
      { NET_L3_wwan: 'wwan0' },
    ),
    'wwan0',
  );
});

test('cake-shaper wan: a VPN tunnel’s queue, a guest network’s and the LAN’s aren’t named', () => {
  const queues = {
    guest: queueOn('br-guest'),
    vpn: queueOn('wg_out'),
    ovpn: queueOn('ovpn_out1'),
    lan: queueOn('br-lan'),
    wan: queueOn('eth1'),
  };
  const zones = { ...ZONES, guest: { network: 'guest' }, wg_out: { network: 'wg_out' } };
  const netifd = { NET_L3_wan: 'eth1', NET_L3_wg_out: 'wg_out', NET_L3_lan: 'br-lan', NET_L3_guest: 'br-guest' };
  assert.equal(wanNames(zones, queues, DHCP, netifd), 'eth1');
  // a tunnel put in the wan zone by hand: still not named
  assert.equal(wanNames({ ...zones, wan: { network: 'wan wan6 wg_out' } }, queues, DHCP, netifd), 'eth1');
});

test('cake-shaper wan: several WANs: in sqm’s order, each once, four at most; the zone’s own devices count', () => {
  const zones = { ...ZONES, wan: { network: 'wan wan6 wanb wanc wand', device: 'eth2' } };
  const uci = {
    ...DHCP,
    'network.wanb.device': 'lan4',
    'network.wanc.device': 'usb0',
    'network.wand.device': 'eth3',
  };
  const queues = {
    q1: queueOn('lan4'),
    q2: queueOn('eth1'),
    q3: queueOn('eth1', { download: '100000' }),
    q4: queueOn('eth2'),
    q5: queueOn('usb0'),
    q6: queueOn('eth3'),
  };
  assert.equal(wanNames(zones, queues, uci), 'lan4,eth1,eth2,usb0');
  // no wan zone (an access point): none
  assert.equal(wanNames({ lan: { network: 'lan' } }, queues, uci), '');
});

test('cake-shaper wan and the Smart Queue page agree on which devices the measurement works on', () => {
  type Layout = [Record<string, Zone>, Record<string, string>, Record<string, string>];
  const pppoe = { ...DHCP, 'network.wan.proto': 'pppoe' };
  const layouts: Layout[] = [
    [ZONES, DHCP, { NET_L3_wan: 'eth1', NET_DEV_wan: 'eth1' }],
    [ZONES, DHCP, {}],
    [ZONES, pppoe, { NET_L3_wan: 'pppoe-wan', NET_DEV_wan: 'eth1', NET_DEV_wan6: 'eth1' }],
    [ZONES, { ...pppoe, 'network.wan.pppname': 'pppoe-next' }, { NET_L3_wan: 'pppoe-wan', NET_DEV_wan: 'eth1' }],
    [ZONES, pppoe, {}],
    [ZONES, { ...DHCP, 'network.wan.device': 'eth1.7' }, { NET_L3_wan: 'eth1.7', NET_DEV_wan: 'eth1.7' }],
    [
      { ...ZONES, wan: { network: 'wan wan6 wwan', device: 'eth2' } },
      { ...DHCP, 'network.wwan.proto': 'qmi', 'network.wwan.device': '/sys/bus/usb/devices/2-1:1.4' },
      { NET_L3_wwan: 'wwan0', NET_L3_wan: 'eth1' },
    ],
    [{ lan: { network: 'lan' } }, DHCP, { NET_L3_wan: 'eth1' }],
  ];
  for (const [zones, uci, netifd] of layouts) {
    // the page's view of the same router: the firewall's zones, the network config, netifd's interfaces
    const firewall = Object.entries(zones).map(([name, z]) => ({
      '.type': 'zone',
      '.name': `zone_${name}`,
      name,
      network: (z.network ?? '').split(' ').filter((x) => x !== ''),
      device: (z.device ?? '').split(' ').filter((x) => x !== ''),
    }));
    const nets = [...new Set(Object.keys(uci).map((k) => k.split('.')[1] ?? ''))];
    const config = nets.map((n) => ({
      '.type': 'interface',
      '.name': n,
      ...Object.fromEntries(
        Object.entries(uci).flatMap(([k, v]) => (k.startsWith(`network.${n}.`) ? [[k.split('.')[2] ?? '', v]] : [])),
      ),
    }));
    const interfaces: NetIf[] = nets.map((n) => ({
      interface: n,
      proto: uci[`network.${n}.proto`] ?? 'none',
      l3_device: netifd[`NET_L3_${n}`],
      device: netifd[`NET_DEV_${n}`],
    }));
    const page = rttWan(firewall, { config, interfaces });
    for (const dev of ['eth1', 'eth1.7', 'pppoe-wan', 'wwan0', 'eth2', 'br-lan', 'wg_out']) {
      const named = wanNames(zones, { q: queueOn(dev) }, uci, netifd) === dev;
      assert.equal(page.devices.includes(dev), named, `${dev} in ${JSON.stringify([zones, uci, netifd])}`);
    }
  }
});

test('cake-shaper wan: a name sch_cake would refuse isn’t written', () => {
  const zones = { ...ZONES, wan: { network: 'wan wan6', device: 'a:b toolongtobeadevice0 @wan' } };
  const invalid = { a: queueOn('a:b'), b: queueOn('toolongtobeadevice0'), c: queueOn('@wan') };
  assert.equal(wanNames(zones, { ...invalid, wan: queueOn('eth1') }, DHCP), 'eth1');
});

/** param()'s write in cake-shaper: the tests log each through it */
const PARAM_WRITE = `{ printf '%s\\n' "$2" > "$P/$1"; } 2> /dev/null`;

/**
 * cake-shaper with the round trips' parameters in the pretend sch_cake (as
 * `before` has them, sch_cake's defaults otherwise; `missing` without, and
 * `refused` not taking a write) and a WAN on eth1 that Smart Queue shapes
 * (`queue`: its sqm options): each parameter it wrote, in order, and what
 * each has after
 */
function rtt(
  settings: Record<string, string>,
  {
    before = {},
    missing = [],
    refused = [],
    queue = {},
  }: {
    before?: Partial<Record<RttParam, string>>;
    missing?: RttParam[];
    refused?: RttParam[];
    queue?: Record<string, string>;
  } = {},
): { writes: string[]; now: Partial<Record<RttParam, string>> } {
  const defaults: Record<RttParam, string> = { rtt_track: 'N', rtt_wan: '', rwnd_clamp: '0' };
  for (const p of RTT_PARAMS) {
    if (!missing.includes(p)) writeFileSync(join(cakeParams, p), `${before[p] ?? defaults[p]}\n`);
  }
  const log = join(root, 'rtt-writes');
  rmSync(log, { force: true });
  rttConfigs(ZONES, { eth1: queueOn('eth1', queue) });
  const path = stage('cake-shaper');
  const text = readFileSync(path, 'utf8');
  assert.ok(text.includes(PARAM_WRITE), 'cake-shaper writes each parameter through param()');
  // Simulate the driver's refusal at the write itself. chmod 0444 still
  // allows a process running as root to overwrite a regular file.
  const allowed = refused.map((p) => `[ "$1" != "${p}" ] && `).join('');
  writeFileSync(path, text.replace(PARAM_WRITE, `${allowed}${PARAM_WRITE} && echo "$1=$2" >> '${log}'`));
  try {
    const result = spawnSync('sh', [path], { env: envOf({ ...DHCP, ...settings }), encoding: 'utf8' });
    assert.equal(result.status, refused.length > 0 ? 1 : 0, result.stderr);
    const now: Partial<Record<RttParam, string>> = {};
    for (const p of RTT_PARAMS) if (existsSync(join(cakeParams, p))) now[p] = readFileSync(join(cakeParams, p), 'utf8').trim();
    return { writes: existsSync(log) ? readFileSync(log, 'utf8').trim().split('\n') : [], now };
  } finally {
    rttConfigsGone();
    for (const p of RTT_PARAMS) rmSync(join(cakeParams, p), { force: true });
  }
}

/** cake-shaper rwnd: what the allowance comes to, with these settings and the WAN queue's download options */
function rwndMs(settings: Record<string, string>, iqdiscOpts?: string): string {
  rttConfigs(ZONES, { eth1: queueOn('eth1', iqdiscOpts === undefined ? {} : { iqdisc_opts: iqdiscOpts }) });
  try {
    return execFileSync('sh', [stage('cake-shaper'), 'rwnd'], { env: envOf({ ...DHCP, ...settings }), encoding: 'utf8' }).trim();
  } finally {
    rttConfigsGone();
  }
}

test('cake-shaper: the round trips on: the devices, then the measurement, then what uses it', () => {
  const r = rtt({ [RTT]: '1', [RWND]: '2' });
  assert.deepEqual(r.now, { rtt_track: 'Y', rtt_wan: 'eth1', rwnd_clamp: '2' });
  assert.deepEqual(r.writes, ['rtt_wan=eth1', 'rtt_track=Y', 'rwnd_clamp=2']);
});

test('cake-shaper: the round trips off: what uses the measurement goes off before it, whatever it says', () => {
  const on = { rtt_track: 'Y', rtt_wan: 'eth1', rwnd_clamp: '4' } as const;
  for (const settings of [{}, { [RTT]: '0', [RWND]: '2' }, { [RWND]: '2' }, { [RWND]: 'auto' }]) {
    const r = rtt(settings, { before: on });
    assert.deepEqual(r.now, { rtt_track: 'N', rtt_wan: 'eth1', rwnd_clamp: '0' }, JSON.stringify(settings));
    const at = (w: string): number => r.writes.indexOf(w);
    assert.ok(at('rwnd_clamp=0') >= 0 && at('rwnd_clamp=0') < at('rtt_track=N'), r.writes.join(' '));
  }
});

test('cake-shaper: the allowance turned off with the measurement on goes off before anything else', () => {
  const r = rtt({ [RTT]: '1' }, { before: { rtt_track: 'Y', rtt_wan: 'eth1', rwnd_clamp: '2' } });
  assert.deepEqual(r.now, { rtt_track: 'Y', rtt_wan: 'eth1', rwnd_clamp: '0' });
  assert.deepEqual(r.writes, ['rwnd_clamp=0', 'rtt_wan=eth1', 'rtt_track=Y']);
});

test('cake-shaper: a measurement sch_cake doesn’t turn on leaves the allowance off', () => {
  const r = rtt({ [RTT]: '1', [RWND]: '2' }, { refused: ['rtt_track'] });
  assert.deepEqual(r.now, { rtt_track: 'N', rtt_wan: 'eth1', rwnd_clamp: '0' });
  assert.ok(!r.writes.includes('rwnd_clamp=2'), r.writes.join(' '));
  // If both the names and the attempt to clear them are refused, the old value remains.
  const names = rtt({ [RTT]: '1' }, { before: { rtt_wan: 'old0' }, refused: ['rtt_wan'] });
  assert.equal(names.now.rtt_wan, 'old0');
});

test('cake-shaper: run twice, the round trips come out the same', () => {
  for (const settings of [
    { [RTT]: '1', [RWND]: '4' },
    { [RTT]: '1', [RWND]: 'auto' },
  ]) {
    const first = rtt(settings);
    const again = rtt(settings, { before: first.now });
    assert.deepEqual(again.now, first.now);
    assert.deepEqual(again.writes, first.writes);
  }
});

test('cake-shaper: the allowance, as the page reads it: 1 to 4 ms, all sch_cake takes; anything else off', () => {
  for (const [v, want] of [
    ['1', '1'],
    ['2', '2'],
    ['3', '3'],
    ['4', '4'],
    ['04', '4'],
    ['5', '0'],
    ['20', '0'],
    ['0', '0'],
    ['00004', '0'],
    ['-2', '0'],
    ['2ms', '0'],
    ['Auto', '0'],
    ['2; reboot', '0'],
  ] as const) {
    assert.equal(rtt({ [RTT]: '1', [RWND]: v }).now.rwnd_clamp, want, v);
    assert.equal(rttOf('1', v).rwndClamp.replace(/^$/, '0'), want, `page, ${v}`);
  }
  // the measurement: only "1", as the page reads it
  for (const v of ['0', 'Y', 'on', '1 ', '']) {
    assert.equal(rtt({ [RTT]: v }).now.rtt_track, 'N', v);
    assert.equal(rttOf(v, undefined).rttTrack, false, `page, ${v}`);
  }
});

test('cake-shaper: an automatic allowance follows the download’s latency target, as the page works it out', () => {
  const on = { [RTT]: '1', [RWND]: 'auto' };
  for (const [opts, want] of [
    [undefined, '2'],
    ['nat dual-dsthost', '2'],
    ['rtt 50ms', '1'],
    ['nat rtt 50ms dual-dsthost ingress', '1'],
    ['rtt 100ms', '2'],
    ['rtt 149ms', '2'],
    ['rtt 150ms', '3'],
    ['rtt 200ms', '4'],
    ['rtt 1s', '4'],
    ['rtt 0.15s', '3'],
    ['rtt 62.5ms', '1'],
    ['rtt 100000us', '2'],
    ['rtt 20ms', '1'],
    ['metro', '1'],
    ['regional', '1'],
    ['internet', '2'],
    ['oceanic', '4'],
    ['interplanetary', '4'],
    // the last of them counts, as CAKE takes it
    ['rtt 50ms oceanic', '4'],
    ['oceanic rtt 50ms', '1'],
    ['rtt 300ms rtt 50ms', '1'],
  ] as const) {
    assert.equal(rwndMs(on, opts), want, opts ?? 'no options');
    const page = rwndAutoMs(downloadTargetMs('custom', opts));
    assert.equal(String(page), want, `page, ${opts ?? 'no options'}`);
  }
  // a time it can't read: the least; the page can't tell and names no figure
  for (const opts of ['rtt soon', 'rtt 50', 'rtt 1.2.3ms', 'rtt']) {
    assert.equal(rwndMs(on, opts), '1', opts);
    if (opts !== 'rtt') assert.equal(rwndAutoMs(downloadTargetMs('custom', opts)), null, `page, ${opts}`);
  }
  // off with the measurement, and as set otherwise
  assert.equal(rwndMs({ [RWND]: 'auto' }, 'rtt 50ms'), '0');
  assert.equal(rwndMs({ [RTT]: '1' }, 'rtt 50ms'), '0');
  assert.equal(rwndMs({ [RTT]: '1', [RWND]: '3' }, 'rtt 50ms'), '3');
  // and it is what sch_cake gets
  assert.equal(rtt(on, { queue: { iqdisc_opts: 'rtt 50ms' } }).now.rwnd_clamp, '1');
  assert.equal(rtt(on).now.rwnd_clamp, '2');
});

test('cake-shaper: a sch_cake without some of the round trips’ parameters: the rest set, nothing made', () => {
  const r = rtt({ [RTT]: '1', [RWND]: '2' }, { missing: ['rwnd_clamp'] });
  assert.deepEqual(r.now, { rtt_track: 'Y', rtt_wan: 'eth1' });
  // without the measurement: none of them touched (rtt_wan stays as it was), nothing made
  const none = rtt({ [RTT]: '1', [RWND]: '2' }, { missing: ['rtt_track', 'rwnd_clamp'], before: { rtt_wan: 'untouched' } });
  assert.deepEqual(none.now, { rtt_wan: 'untouched' });
  assert.deepEqual(none.writes, []);
});

test('cake-shaper: sch_cake not loaded: exit 1 with the round trips set, and nothing made', () => {
  rttConfigs(ZONES, { eth1: queueOn('eth1') });
  try {
    withoutCake(() => {
      assert.equal(status('cake-shaper', { ...DHCP, [RTT]: '1', [RWND]: '2' }), 1);
      assert.equal(existsSync(cakeParams), false);
    });
  } finally {
    rttConfigsGone();
  }
});

function ifbDirect(settings: Record<string, string>): string {
  writeFileSync(join(ifbParams, 'direct_xmit'), '');
  run('ifb-direct', settings);
  return readFileSync(join(ifbParams, 'direct_xmit'), 'utf8').trim();
}

test('ifb-direct: off only with "0", as the page reads it; on otherwise, so clearing it takes', () => {
  assert.equal(ifbDirect({}), 'Y');
  assert.equal(ifbDirect({ 'milkflint.cake.ifb_direct': '0' }), 'N');
  assert.equal(cakeExtrasOf(undefined, undefined, '0').ifbDirect, false);
  for (const v of ['1', 'N', 'no', 'off', '0 ', '0; reboot', '']) {
    assert.equal(ifbDirect({ 'milkflint.cake.ifb_direct': v }), 'Y', v);
    assert.equal(cakeExtrasOf(undefined, undefined, v).ifbDirect, true, `page, ${v}`);
  }
});

test('ifb-direct: ifb not loaded, nothing set (exit 1); loaded without the parameter, done and nothing made', () => {
  const away = `${ifbModule}.away`;
  renameSync(ifbModule, away);
  try {
    assert.equal(status('ifb-direct', { 'milkflint.cake.ifb_direct': '0' }), 1);
    assert.equal(existsSync(ifbModule), false);
  } finally {
    renameSync(away, ifbModule);
  }
  rmSync(join(ifbParams, 'direct_xmit'), { force: true });
  assert.equal(status('ifb-direct', { 'milkflint.cake.ifb_direct': '0' }), 0);
  assert.equal(existsSync(join(ifbParams, 'direct_xmit')), false);
});

function dscp(settings: Record<string, string>): { learn: string; restore: string } {
  writeFileSync(join(ctParams, 'dscp_learn'), '');
  writeFileSync(join(cakeParams, 'dscp_restore'), '');
  run('cake-dscp', settings);
  return {
    learn: readFileSync(join(ctParams, 'dscp_learn'), 'utf8').trim(),
    restore: readFileSync(join(cakeParams, 'dscp_restore'), 'utf8').trim(),
  };
}

test('cake-dscp: conntrack and sch_cake go on and off together', () => {
  assert.deepEqual(dscp({ 'milkflint.cake.dscp_restore': '1' }), { learn: '1', restore: '1' });
  assert.deepEqual(dscp({ 'milkflint.cake.dscp_restore': '0' }), { learn: '0', restore: '0' });
  assert.deepEqual(dscp({}), { learn: '0', restore: '0' });
  assert.deepEqual(dscp({ 'milkflint.cake.dscp_restore': 'yes' }), { learn: '0', restore: '0' });
});

test('cake-dscp: the voice queue’s aggregation is wifi-vo-aggr’s', () => {
  writeFileSync(join(wifiParams, 'vo_aggr'), 'untouched');
  run('cake-dscp', { 'milkflint.cake.dscp_restore': '1' });
  assert.equal(readFileSync(join(wifiParams, 'vo_aggr'), 'utf8'), 'untouched');
});

function voAggr(settings: Record<string, string>): string {
  writeFileSync(join(wifiParams, 'vo_aggr'), '');
  run('wifi-vo-aggr', settings);
  return readFileSync(join(wifiParams, 'vo_aggr'), 'utf8').trim();
}

test('wifi-vo-aggr: on unless it is set to 0, whatever restored DSCP does', () => {
  const restore = 'milkflint.cake.dscp_restore';
  const setting = 'milkflint.wifi.vo_aggr';
  assert.equal(voAggr({}), '1');
  assert.equal(voAggr({ [restore]: '1' }), '1');
  assert.equal(voAggr({ [restore]: '0' }), '1');
  assert.equal(voAggr({ [setting]: '0' }), '0');
  assert.equal(voAggr({ [setting]: '0', [restore]: '1' }), '0');
  assert.equal(voAggr({ [setting]: '1', [restore]: '0' }), '1');
});

test('wifi-vo-aggr: anything but 0 is on, as the page reads it', () => {
  for (const v of ['1', '2', 'on', 'off', '0 ; reboot', '']) {
    assert.equal(voAggr({ 'milkflint.wifi.vo_aggr': v }), '1', v);
    assert.equal(readKnobs((section, option) => (section === 'wifi' && option === 'vo_aggr' ? v : undefined)).voAggr, '', v);
  }
  assert.equal(voAggr({ 'milkflint.wifi.vo_aggr': '0' }), '0');
  assert.equal(readKnobs((section, option) => (section === 'wifi' && option === 'vo_aggr' ? '0' : undefined)).voAggr, '0');
});

test('wifi-vo-aggr: turned off, the sessions already running stop at once; turned on, nothing is stopped', () => {
  const dir = join(radio, 'netdev:phy0-ap0', 'stations', '02:00:00:00:00:01');
  mkdirSync(dir, { recursive: true });
  const status = join(dir, 'agg_status');
  writeFileSync(status, 'untouched');
  voAggr({});
  assert.equal(readFileSync(status, 'utf8'), 'untouched');
  voAggr({ 'milkflint.wifi.vo_aggr': '0' });
  // the last of the two: TIDs 6 and 7
  assert.equal(readFileSync(status, 'utf8').trim(), 'tx stop 7');
  rmSync(join(radio, 'netdev:phy0-ap0'), { recursive: true, force: true });
});

test('wifi-vo-aggr: an image whose driver has no such setting is left alone', () => {
  rmSync(join(wifiParams, 'vo_aggr'), { force: true });
  run('wifi-vo-aggr', { 'milkflint.wifi.vo_aggr': '1' });
  assert.throws(() => readFileSync(join(wifiParams, 'vo_aggr')));
});

test('cake-dscp: sch_cake not loaded yet, or an image without the parameters', () => {
  rmSync(join(cakeParams, 'dscp_restore'), { force: true });
  writeFileSync(join(ctParams, 'dscp_learn'), '');
  run('cake-dscp', { 'milkflint.cake.dscp_restore': '1' });
  assert.equal(readFileSync(join(ctParams, 'dscp_learn'), 'utf8').trim(), '1');
  rmSync(join(ctParams, 'dscp_learn'), { force: true });
  run('cake-dscp', { 'milkflint.cake.dscp_restore': '1' });
});

/** A script's exit status, run as run() runs it */
function status(name: string, settings: Record<string, string>): number {
  try {
    run(name, settings);
    return 0;
  } catch (err) {
    return (err as { status?: number }).status ?? -1;
  }
}

/** Runs @f with sch_cake not loaded: its parameters folder gone, back after */
function withoutCake(f: () => void): void {
  const away = `${cakeParams}.away`;
  renameSync(cakeParams, away);
  try {
    f();
  } finally {
    renameSync(away, cakeParams);
  }
}

test('cake-ecn and cake-dscp: sch_cake not loaded, they say nothing of it was set (exit 1); conntrack’s side still is', () => {
  withoutCake(() => {
    writeFileSync(join(ctParams, 'dscp_learn'), '');
    assert.equal(status('cake-ecn', { 'milkflint.cake.ecn_drop': '16', 'milkflint.cake.l4s': '60' }), 1);
    assert.equal(status('cake-dscp', { 'milkflint.cake.dscp_restore': '1' }), 1);
    assert.equal(status('cake-shaper', { 'milkflint.cake.sparse_ahead': '250' }), 1);
    assert.equal(readFileSync(join(ctParams, 'dscp_learn'), 'utf8').trim(), '1');
  });
  // loaded: done
  writeFileSync(join(cakeParams, 'ecn_fail_count'), '');
  writeFileSync(join(cakeParams, 'l4s_ramp'), '');
  writeFileSync(join(cakeParams, 'dscp_restore'), '');
  assert.equal(status('cake-ecn', { 'milkflint.cake.ecn_drop': '16' }), 0);
  assert.equal(status('cake-dscp', {}), 0);
  assert.equal(status('cake-shaper', {}), 0);
});

const tuningInit = fileURLToPath(new URL('../../../package/milkflint/milkflint-ui/files/features/tuning/init', import.meta.url));

/**
 * milkflint-tuning's apply(), as a start (force) or a reload runs it: the
 * real cake-ecn, cake-dscp, cake-shaper and eth-dim against the pretend /sys, every other command
 * it runs a stand-in that does nothing
 */
function tuningApply(settings: Record<string, string>, force = false, groScript?: string, steeringLog?: string): void {
  const libexec = join(root, 'libexec');
  const initd = join(root, 'init.d');
  mkdirSync(libexec, { recursive: true });
  mkdirSync(initd, { recursive: true });
  for (const name of ['cake-ecn', 'cake-dscp', 'cake-shaper', 'eth-dim', 'ifb-direct']) {
    writeFileSync(join(libexec, name), readFileSync(stage(name), 'utf8'));
    chmodSync(join(libexec, name), 0o755);
  }
  for (const name of [
    'wed',
    'wifi-aql',
    'rx-delay',
    'wifi-vo-aggr',
    'wifi-spr',
    'wifi-twt',
    'wifi-muru',
    'wifi-retries',
    'gro',
    'forwarding',
  ]) {
    writeFileSync(join(libexec, name), name === 'gro' && groScript !== undefined ? groScript : '#!/bin/sh\nexit 0\n');
    chmodSync(join(libexec, name), 0o755);
  }
  // packet_steering disabled: nothing reloaded, unless its reloads are asked for
  writeFileSync(
    join(initd, 'packet_steering'),
    steeringLog === undefined ? '#!/bin/sh\nexit 1\n' : `#!/bin/sh\n[ "$1" = enabled ] || echo "$1" >> "${steeringLog}"\n`,
  );
  chmodSync(join(initd, 'packet_steering'), 0o755);
  const text = readFileSync(tuningInit, 'utf8')
    .replaceAll('/var/run/milkflint-tuning', join(root, 'tuning-run'))
    .replaceAll('/usr/libexec/milkflint/', `${libexec}/`)
    .replaceAll('/etc/init.d/', `${initd}/`);
  writeFileSync(join(root, 'tuning-init'), text);
  execFileSync('sh', ['-c', `. "${join(root, 'tuning-init')}"; ${force ? 'FORCE=1; ' : ''}apply`], {
    env: envOf(settings),
    stdio: 'pipe',
  });
}

/** sch_cake's parameters, as the module has them */
function cakeNow(): string[] {
  return ['ecn_fail_count', 'l4s_ramp', 'dscp_restore', 'sparse_ahead_us', 'wake_slack_us'].map((p) =>
    readFileSync(join(cakeParams, p), 'utf8').trim(),
  );
}

// sch_cake loads at boot (/etc/modules.d/sched-cake), before milkflint-tuning;
// were it loaded later, a run before then must not count as done
test('milkflint-tuning: CAKE’s settings from a run without sch_cake aren’t kept as done; the next reload puts them in', () => {
  const settings = {
    'milkflint.cake.ecn_drop': '16',
    'milkflint.cake.l4s': '60',
    'milkflint.cake.dscp_restore': '1',
    'milkflint.cake.sparse_ahead': '250',
    'milkflint.cake.wake_slack': '300',
  };
  rmSync(join(root, 'tuning-run'), { recursive: true, force: true });
  withoutCake(() => {
    tuningApply(settings, true);
  });
  assert.equal(existsSync(join(root, 'tuning-run', 'cake_ecn')), false);
  assert.equal(existsSync(join(root, 'tuning-run', 'cake_dscp')), false);
  assert.equal(existsSync(join(root, 'tuning-run', 'cake_shaper')), false);
  // another setting it ran is kept as done, as before
  assert.equal(existsSync(join(root, 'tuning-run', 'rx_delay')), true);

  // sch_cake loaded, with its defaults; a reload (the same settings) puts them in
  writeFileSync(join(cakeParams, 'ecn_fail_count'), '8');
  writeFileSync(join(cakeParams, 'l4s_ramp'), '100');
  writeFileSync(join(cakeParams, 'dscp_restore'), '0');
  writeFileSync(join(cakeParams, 'sparse_ahead_us'), '0');
  writeFileSync(join(cakeParams, 'wake_slack_us'), '0');
  tuningApply(settings);
  assert.deepEqual(cakeNow(), ['16', '60', '1', '250', '300']);
  assert.equal(readFileSync(join(root, 'tuning-run', 'cake_ecn'), 'utf8').trim(), '16 60');
  assert.equal(readFileSync(join(root, 'tuning-run', 'cake_dscp'), 'utf8').trim(), '1');
  // how far ahead, how late, the measurement and the allowance (neither set), what the allowance comes to, no device to name
  assert.equal(readFileSync(join(root, 'tuning-run', 'cake_shaper'), 'utf8').trim(), '250 300   0');

  // done: a reload with nothing changed leaves sch_cake alone
  writeFileSync(join(cakeParams, 'ecn_fail_count'), 'untouched');
  tuningApply(settings);
  assert.equal(readFileSync(join(cakeParams, 'ecn_fail_count'), 'utf8').trim(), 'untouched');
  // a changed setting goes in at the next reload
  tuningApply({ ...settings, 'milkflint.cake.ecn_drop': '32' });
  assert.equal(cakeNow()[0], '32');
  // and one cleared is off again, the others left alone
  writeFileSync(join(cakeParams, 'ecn_fail_count'), 'untouched');
  tuningApply({ ...settings, 'milkflint.cake.ecn_drop': '32', 'milkflint.cake.sparse_ahead': '' });
  assert.deepEqual(cakeNow().slice(3), ['0', '300']);
  assert.equal(cakeNow()[0], 'untouched');
});

test('milkflint-tuning: the Ethernet’s moderation switches go in when they change, and only then', () => {
  rmSync(join(root, 'tuning-run'), { recursive: true, force: true });
  writeFileSync(join(ethParams, 'rx_dim_per_ring'), 'N');
  writeFileSync(join(ethParams, 'qdma_tx_dim'), 'N');
  const eth = (): string[] => ['rx_dim_per_ring', 'qdma_tx_dim'].map((p) => readFileSync(join(ethParams, p), 'utf8').trim());
  tuningApply({ 'milkflint.steering.qdma_tx_dim': '1' }, true);
  assert.deepEqual(eth(), ['N', 'Y']);
  writeFileSync(join(ethParams, 'qdma_tx_dim'), 'untouched');
  tuningApply({ 'milkflint.steering.qdma_tx_dim': '1' });
  assert.deepEqual(eth(), ['N', 'untouched']);
  tuningApply({ 'milkflint.steering.rx_dim_per_ring': '1' });
  assert.deepEqual(eth(), ['Y', 'N']);
});

/** how often packet steering was reloaded by an apply() with these settings, after one with the ones before */
function steeringReloads(before: Record<string, string>, after: Record<string, string>): number {
  const log = join(root, 'steering-reloads');
  rmSync(join(root, 'tuning-run'), { recursive: true, force: true });
  tuningApply(before, true, undefined, log);
  writeFileSync(log, '');
  tuningApply(after, false, undefined, log);
  return readFileSync(log, 'utf8')
    .split('\n')
    .filter((l) => l === 'reload').length;
}

const WAN_QUEUE = {
  'sqm.eth1.enabled': '1',
  'sqm.eth1.interface': 'eth1',
  'sqm.eth1.download': '500000',
  'sqm.eth1.upload': '50000',
  'sqm.eth1.use_mq': '0',
};

test('milkflint-tuning: packet steering runs again when who comes first, its layout or its switches change', () => {
  assert.equal(steeringReloads({}, {}), 0);
  assert.equal(steeringReloads({}, { 'milkflint.steering.priority': 'ethernet' }), 1);
  assert.equal(steeringReloads({ 'milkflint.steering.priority': 'ethernet' }, {}), 1);
  assert.equal(steeringReloads({}, { 'milkflint.steering.layout': 'openwrt' }), 1);
  assert.equal(steeringReloads({}, { 'milkflint.steering.rss': '0' }), 1);
  assert.equal(steeringReloads({}, { 'milkflint.steering.pdma_stag': '1' }), 1);
  // two settings' values don't run into each other
  assert.equal(steeringReloads({ 'milkflint.steering.rss': '1' }, { 'milkflint.steering.pdma_stag': '1' }), 1);
});

test('milkflint-tuning: packet steering runs again when Smart Queue goes on or off, moves, or changes its number of CAKEs', () => {
  assert.equal(steeringReloads(WAN_QUEUE, WAN_QUEUE), 0);
  assert.equal(steeringReloads(WAN_QUEUE, { ...WAN_QUEUE, 'sqm.eth1.use_mq': '1' }), 1, 'multi-queue on');
  assert.equal(steeringReloads({ ...WAN_QUEUE, 'sqm.eth1.use_mq': '1' }, WAN_QUEUE), 1, 'multi-queue off');
  assert.equal(steeringReloads(WAN_QUEUE, { ...WAN_QUEUE, 'sqm.eth1.enabled': '0' }), 1, 'off');
  assert.equal(steeringReloads(WAN_QUEUE, { ...WAN_QUEUE, 'sqm.eth1.interface': 'eth1.10' }), 1, 'on a VLAN');
  assert.equal(steeringReloads(WAN_QUEUE, { ...WAN_QUEUE, 'sqm.eth1.download': '0' }), 1, 'upload only');
  assert.equal(steeringReloads({ ...WAN_QUEUE, 'sqm.eth1.download': '0' }, WAN_QUEUE), 1, 'the download too');
  assert.equal(steeringReloads(WAN_QUEUE, {}), 1, 'the queue gone');
});

test('milkflint-tuning: another rate, or CAKE’s other options, leave packet steering alone', () => {
  for (const [option, value] of [
    ['download', '600000'],
    ['download', '1000000'],
    ['upload', '100000'],
    ['iqdisc_opts', 'nat dual-dsthost'],
    ['qdisc_advanced', '1'],
    ['overhead', '44'],
  ] as const)
    assert.equal(steeringReloads(WAN_QUEUE, { ...WAN_QUEUE, [`sqm.eth1.${option}`]: value }), 0, `${option} ${value}`);
});

test('milkflint-tuning: the switches earlier versions had change nothing', () => {
  for (const option of ['steering.wifi_all', 'steering.rings_rt', 'steering.lan_rps', 'steering.dsa_gro'])
    for (const v of ['0', '1']) assert.equal(steeringReloads({}, { [`milkflint.${option}`]: v }), 0, `${option}=${v}`);
});

test('milkflint-tuning: ifb’s hand-back goes off and on when it changes, and only then', () => {
  const param = join(ifbParams, 'direct_xmit');
  const now = (): string => readFileSync(param, 'utf8').trim();
  rmSync(join(root, 'tuning-run'), { recursive: true, force: true });
  writeFileSync(param, 'Y');
  tuningApply({ 'milkflint.cake.ifb_direct': '0' }, true);
  assert.equal(now(), 'N');
  writeFileSync(param, 'untouched');
  tuningApply({ 'milkflint.cake.ifb_direct': '0' });
  assert.equal(now(), 'untouched');
  tuningApply({});
  assert.equal(now(), 'Y');
});

test('milkflint-tuning retries a refused module write even when the chosen value has not changed', () => {
  const settings = {
    'milkflint.cake.ifb_direct': '0',
    'milkflint.cake.wake_slack': '300',
    'milkflint.cake.l4s': '60',
    'milkflint.cake.dscp_restore': '1',
  };
  const params = [
    [join(ifbParams, 'direct_xmit'), 'ifb_direct', 'N'],
    [join(cakeParams, 'wake_slack_us'), 'cake_shaper', '300'],
    [join(cakeParams, 'l4s_ramp'), 'cake_ecn', '60'],
    [join(cakeParams, 'dscp_restore'), 'cake_dscp', '1'],
  ] as const;
  // A path which exists but refuses a write, even for root.
  for (const [path] of params) {
    rmSync(path, { force: true });
    mkdirSync(path);
  }
  try {
    tuningApply(settings, true);
    for (const [, marker] of params) assert.equal(existsSync(join(root, 'tuning-run', marker)), false, marker);
  } finally {
    for (const [path] of params) {
      rmSync(path, { recursive: true });
      writeFileSync(path, '');
    }
  }
  tuningApply(settings);
  for (const [path, , want] of params) assert.equal(readFileSync(path, 'utf8').trim(), want, path);
});

const features = fileURLToPath(new URL('../../../package/milkflint/milkflint-ui/files/features/', import.meta.url));

test('the scripts the tuning service and CAKE’s hotplug script run are all in the package', () => {
  // wed, ports and the rest live beside these; packet-steering.sh is the platform's
  const here = [scripts, join(features, 'startup/bin')].flatMap((dir) => readdirSync(dir));
  const hotplug = readFileSync(join(features, '../cake-ecn.hotplug'), 'utf8');
  const called = [
    ...`${readFileSync(tuningInit, 'utf8')}\n${hotplug}`.matchAll(/^[^#\n]*?\/usr\/libexec\/milkflint\/([a-z-]+)/gm),
  ];
  assert.ok(called.length > 10);
  // the Wi-Fi driver's scripts milkflintd has as programs of its own
  const daemon = new Set(['wifi-spr', 'wifi-twt', 'wifi-muru']);
  for (const [, name] of called) assert.ok(here.includes(name ?? '') || daemon.has(name ?? ''), name);
});

test('what only collects or watches runs below what forwards packets (nice 10)', () => {
  for (const id of ['data-statistics', 'device-control', 'network-quality', 'wifi', 'upgrade']) {
    const init = readFileSync(join(features, id, 'init'), 'utf8');
    // one instance each, with its nice inside it
    const instances = init.split('procd_open_instance').slice(1);
    assert.equal(instances.length, 1, id);
    assert.match(instances[0]?.split('procd_close_instance')[0] ?? '', /^\s*procd_set_param nice 10$/m, id);
  }
});

test('milkflint-tuning: the round trips go in at boot, when a setting changes, and when the devices to name do', () => {
  rmSync(join(root, 'tuning-run'), { recursive: true, force: true });
  const params = (): string[] => RTT_PARAMS.map((p) => readFileSync(join(cakeParams, p), 'utf8').trim());
  const defaults: Record<RttParam, string> = { rtt_track: 'N', rtt_wan: '', rwnd_clamp: '0' };
  for (const p of RTT_PARAMS) writeFileSync(join(cakeParams, p), `${defaults[p]}\n`);
  rttConfigs(ZONES, { eth1: queueOn('eth1') });
  try {
    const on = { ...DHCP, [RTT]: '1', [RWND]: '2' };
    tuningApply(on, true);
    assert.deepEqual(params(), ['Y', 'eth1', '2']);
    // done: a reload with nothing changed leaves them alone
    writeFileSync(join(cakeParams, 'rtt_wan'), 'untouched\n');
    tuningApply(on);
    assert.equal(params()[1], 'untouched');
    // Smart Queue moved to a VLAN on the port: the new device named at the next reload
    rttConfigs(ZONES, { eth1: queueOn('eth1.7') });
    tuningApply({ ...on, 'network.wan.device': 'eth1.7' });
    assert.equal(params()[1], 'eth1.7');
    // an automatic allowance: what it comes to at the queue's latency target, and again when that changes
    const auto = { ...on, 'network.wan.device': 'eth1.7', [RWND]: 'auto' };
    tuningApply(auto);
    assert.equal(params()[2], '2');
    writeFileSync(join(cakeParams, 'rtt_wan'), 'untouched\n');
    tuningApply(auto);
    assert.equal(params()[1], 'untouched');
    rttConfigs(ZONES, { eth1: queueOn('eth1.7', { iqdisc_opts: 'nat rtt 50ms', eqdisc_opts: 'nat rtt 50ms' }) });
    tuningApply(auto);
    assert.deepEqual(params(), ['Y', 'eth1.7', '1']);
    // the measurement turned off: the allowance with it
    tuningApply({ ...DHCP, 'network.wan.device': 'eth1.7', [RWND]: 'auto' });
    assert.deepEqual(params(), ['N', 'eth1.7', '0']);
  } finally {
    rttConfigsGone();
    for (const p of RTT_PARAMS) rmSync(join(cakeParams, p), { force: true });
  }
});

const wifiBin = fileURLToPath(new URL('../../../package/milkflint/milkflint-ui/files/features/wifi/bin/', import.meta.url));

function sprFile(phy: string): string {
  const dir = join(root, 'ieee80211', phy, 'mt76');
  mkdirSync(dir, { recursive: true });
  return join(dir, 'spatial_reuse');
}

function spr(settings: Record<string, string>, args: string[] = []): Record<string, string> {
  const phys = ['phy0', 'phy1', 'phy2'];
  for (const phy of phys) writeFileSync(sprFile(phy), 'untouched');
  run('wifi-spr', settings, args, wifiBin);
  return Object.fromEntries(phys.map((phy) => [phy, readFileSync(sprFile(phy), 'utf8').trim()]));
}

test('wifi-spr: each radio by its band, every one with no argument', () => {
  assert.deepEqual(spr({ 'milkflint.wifi.spr_5g': 'off' }), { phy0: 'auto', phy1: 'off', phy2: 'auto' });
  assert.deepEqual(spr({ 'milkflint.wifi.spr_2g': 'fixed', 'milkflint.wifi.spr_5g': 'off', 'milkflint.wifi.spr_6g': 'fixed' }), {
    phy0: 'fixed',
    phy1: 'off',
    phy2: 'fixed',
  });
  assert.deepEqual(spr({}), { phy0: 'auto', phy1: 'auto', phy2: 'auto' });
});

test('wifi-spr: anything else is auto', () => {
  assert.deepEqual(spr({ 'milkflint.wifi.spr_5g': 'on' }), { phy0: 'auto', phy1: 'auto', phy2: 'auto' });
  assert.deepEqual(spr({ 'milkflint.wifi.spr_5g': 'off; reboot' }), { phy0: 'auto', phy1: 'auto', phy2: 'auto' });
});

test('wifi-spr: only the radios named', () => {
  assert.deepEqual(spr({ 'milkflint.wifi.spr_5g': 'off' }, ['phy1']), { phy0: 'untouched', phy1: 'off', phy2: 'untouched' });
});

test('wifi-spr: a radio whose driver refuses it doesn’t stop the others', () => {
  for (const phy of ['phy1', 'phy2']) writeFileSync(sprFile(phy), 'untouched');
  // a write that fails, as the driver's does when the firmware refuses
  rmSync(sprFile('phy0'), { force: true });
  mkdirSync(sprFile('phy0'));
  run('wifi-spr', { 'milkflint.wifi.spr_5g': 'off', 'milkflint.wifi.spr_6g': 'fixed' }, [], wifiBin);
  assert.equal(readFileSync(sprFile('phy1'), 'utf8').trim(), 'off');
  assert.equal(readFileSync(sprFile('phy2'), 'utf8').trim(), 'fixed');
  rmSync(sprFile('phy0'), { recursive: true, force: true });
});

test('wifi-spr: a driver without the file is left alone', () => {
  rmSync(join(root, 'ieee80211', 'phy1'), { recursive: true, force: true });
  mkdirSync(join(root, 'ieee80211', 'phy1'));
  run('wifi-spr', { 'milkflint.wifi.spr_5g': 'off' }, ['phy1'], wifiBin);
  assert.throws(() => readFileSync(join(root, 'ieee80211', 'phy1', 'mt76', 'spatial_reuse')));
});

function twtFile(phy: string): string {
  const dir = join(root, 'ieee80211', phy, 'mt76');
  mkdirSync(dir, { recursive: true });
  return join(dir, 'twt_policy');
}

function twt(settings: Record<string, string>, phy = 'phy1'): string[] {
  rmSync(twtFile(phy), { force: true });
  writeFileSync(twtFile(phy), '');
  run('wifi-twt', settings, [phy], wifiBin);
  return readFileSync(twtFile(phy), 'utf8').trim().split('\n');
}

const TWT_DEFAULTS = [
  'min_interval_ms 0',
  'max_interval_ms 60000',
  'min_interval_ms 0',
  'min_wake_dur 64',
  'max_flows 16',
  'max_sta_flows 8',
  'trigger allow',
];

test('wifi-twt: nothing set writes the driver’s defaults, so that clearing a setting takes', () => {
  assert.deepEqual(twt({}), TWT_DEFAULTS);
});

test('wifi-twt: the radio’s band’s settings, the shortest cleared first as the driver checks it against the longest', () => {
  assert.deepEqual(
    twt({
      'milkflint.wifi.twt_5g_max_interval': '5000',
      'milkflint.wifi.twt_5g_min_interval': '100',
      'milkflint.wifi.twt_5g_min_wake': '128',
      'milkflint.wifi.twt_5g_flows': '4',
      'milkflint.wifi.twt_5g_sta_flows': '2',
      'milkflint.wifi.twt_5g_trigger': 'never',
      'milkflint.wifi.twt_2g_max_interval': '100',
    }),
    [
      'min_interval_ms 0',
      'max_interval_ms 5000',
      'min_interval_ms 100',
      'min_wake_dur 128',
      'max_flows 4',
      'max_sta_flows 2',
      'trigger never',
    ],
  );
  assert.equal(twt({ 'milkflint.wifi.twt_2g_max_interval': '100' }, 'phy0')[1], 'max_interval_ms 100');
});

test('wifi-twt: what the driver couldn’t take isn’t written', () => {
  assert.deepEqual(
    twt({
      'milkflint.wifi.twt_5g_max_interval': '1; reboot',
      'milkflint.wifi.twt_5g_min_interval': '99999999999',
      'milkflint.wifi.twt_5g_min_wake': '256',
      'milkflint.wifi.twt_5g_flows': '17',
      'milkflint.wifi.twt_5g_sta_flows': '9',
      'milkflint.wifi.twt_5g_trigger': 'sometimes; reboot',
    }),
    TWT_DEFAULTS,
  );
});

test('wifi-twt: a driver without the file is left alone', () => {
  rmSync(join(root, 'ieee80211', 'phy1'), { recursive: true, force: true });
  mkdirSync(join(root, 'ieee80211', 'phy1'));
  run('wifi-twt', { 'milkflint.wifi.twt_5g_flows': '4' }, ['phy1'], wifiBin);
  assert.throws(() => readFileSync(join(root, 'ieee80211', 'phy1', 'mt76', 'twt_policy')));
});

function muruFile(phy: string): string {
  const dir = join(root, 'ieee80211', phy, 'mt76');
  mkdirSync(dir, { recursive: true });
  return join(dir, 'muru');
}

function muru(settings: Record<string, string>, args: string[] = []): Record<string, string> {
  const phys = ['phy0', 'phy1', 'phy2'];
  for (const phy of phys) writeFileSync(muruFile(phy), 'untouched');
  run('wifi-muru', settings, args, wifiBin);
  return Object.fromEntries(phys.map((phy) => [phy, readFileSync(muruFile(phy), 'utf8').trim()]));
}

const MURU_DEFAULT_LINE = 'ofdma_dl=1 ofdma_ul=0 mimo_dl=1 mimo_ul=0';

test('wifi-muru: defaults have download on and upload off, per band', () => {
  assert.deepEqual(muru({}), {
    phy0: MURU_DEFAULT_LINE,
    phy1: MURU_DEFAULT_LINE,
    phy2: MURU_DEFAULT_LINE,
  });
  assert.deepEqual(
    muru({
      'milkflint.wifi.muru_5g_ofdma_dl': '0',
      'milkflint.wifi.muru_5g_mimo_dl': '0',
      'milkflint.wifi.muru_2g_mimo_ul': '1',
      'milkflint.wifi.muru_6g_ofdma_ul': '1',
    }),
    {
      phy0: 'ofdma_dl=1 ofdma_ul=0 mimo_dl=1 mimo_ul=1',
      phy1: 'ofdma_dl=0 ofdma_ul=0 mimo_dl=0 mimo_ul=0',
      phy2: 'ofdma_dl=1 ofdma_ul=1 mimo_dl=1 mimo_ul=0',
    },
  );
});

test('wifi-muru: invalid values fall back to safe defaults', () => {
  assert.deepEqual(
    muru({
      'milkflint.wifi.muru_5g_ofdma_dl': '0; reboot',
      'milkflint.wifi.muru_5g_mimo_ul': '1; reboot',
      'milkflint.wifi.muru_5g_ofdma_ul': 'yes',
    }),
    { phy0: MURU_DEFAULT_LINE, phy1: MURU_DEFAULT_LINE, phy2: MURU_DEFAULT_LINE },
  );
});

test('wifi-muru: only the radios named, and a driver refusal does not stop the others', () => {
  assert.deepEqual(muru({ 'milkflint.wifi.muru_5g_mimo_dl': '0' }, ['phy1']), {
    phy0: 'untouched',
    phy1: 'ofdma_dl=1 ofdma_ul=0 mimo_dl=0 mimo_ul=0',
    phy2: 'untouched',
  });
  for (const phy of ['phy1', 'phy2']) writeFileSync(muruFile(phy), 'untouched');
  rmSync(muruFile('phy0'), { force: true });
  mkdirSync(muruFile('phy0'));
  run('wifi-muru', { 'milkflint.wifi.muru_5g_ofdma_dl': '0', 'milkflint.wifi.muru_6g_mimo_ul': '1' }, [], wifiBin);
  assert.equal(readFileSync(muruFile('phy1'), 'utf8').trim(), 'ofdma_dl=0 ofdma_ul=0 mimo_dl=1 mimo_ul=0');
  assert.equal(readFileSync(muruFile('phy2'), 'utf8').trim(), 'ofdma_dl=1 ofdma_ul=0 mimo_dl=1 mimo_ul=1');
  rmSync(muruFile('phy0'), { recursive: true, force: true });
});

test('wifi-muru: a driver without the file is left alone', () => {
  rmSync(join(root, 'ieee80211', 'phy1'), { recursive: true, force: true });
  mkdirSync(join(root, 'ieee80211', 'phy1'));
  run('wifi-muru', { 'milkflint.wifi.muru_5g_mimo_dl': '0' }, ['phy1'], wifiBin);
  assert.throws(() => readFileSync(join(root, 'ieee80211', 'phy1', 'mt76', 'muru')));
});

const wifiHotplug = fileURLToPath(
  new URL('../../../package/milkflint/milkflint-ui/files/features/wifi/hotplug.d/ieee80211/', import.meta.url),
);

/**
 * The ieee80211 hotplug, sourced as hotplug-call does, against the pretend /sys; it
 * runs wifi-muru in the background, which here it does in the foreground.
 * What each radio's muru file holds after.
 */
function muruHotplug(env: Record<string, string>, settings: Record<string, string> = {}): Record<string, string> {
  const phys = ['phy0', 'phy1', 'phy2'];
  for (const phy of phys) writeFileSync(muruFile(phy), 'untouched');
  const helper = stage('wifi-muru', wifiBin);
  const original = readFileSync(join(wifiHotplug, '35-milkflint-muru-flags'), 'utf8');
  const text = original
    .replaceAll('/sys/kernel/debug/ieee80211', join(root, 'ieee80211'))
    .replaceAll('/usr/libexec/milkflint/wifi-muru', `sh ${helper}`)
    .replace(') > /dev/null 2>&1 &\n', ') > /dev/null 2>&1\n');
  assert.notEqual(text, original);
  assert.ok(!text.includes('2>&1 &'), 'the hotplug still leaves its job in the background');
  const path = join(root, 'muru.hotplug');
  writeFileSync(path, text);
  execFileSync('sh', ['-c', `. ${path}`], { env: envOf(settings, env), stdio: 'pipe' });
  return Object.fromEntries(phys.map((phy) => [phy, readFileSync(muruFile(phy), 'utf8').trim()]));
}

const UNTOUCHED = { phy0: 'untouched', phy1: 'untouched', phy2: 'untouched' };

test('muru hotplug: only a radio that appears, and only with a setting of its own', () => {
  const set = { 'milkflint.wifi.muru_5g_mimo_dl': '0' };
  assert.deepEqual(muruHotplug({ ACTION: 'remove', DEVICENAME: 'phy1' }, set), UNTOUCHED);
  // none set: the driver starts on the defaults, nothing to write
  assert.deepEqual(muruHotplug({ ACTION: 'add', DEVICENAME: 'phy1' }), UNTOUCHED);
  // another feature's settings don't count
  assert.deepEqual(muruHotplug({ ACTION: 'add', DEVICENAME: 'phy1' }, { 'milkflint.wifi.twt_5g_flows': '4' }), UNTOUCHED);
  assert.deepEqual(muruHotplug({ ACTION: 'add', DEVICENAME: 'phy1' }, set), {
    ...UNTOUCHED,
    phy1: 'ofdma_dl=1 ofdma_ul=0 mimo_dl=0 mimo_ul=0',
  });
});

test('muru hotplug: the radio from DEVPATH when there is no DEVICENAME', () => {
  assert.deepEqual(
    muruHotplug(
      { ACTION: 'add', DEVPATH: '/devices/platform/soc/18000000.wifi/ieee80211/phy2' },
      { 'milkflint.wifi.muru_6g_mimo_ul': '1' },
    ),
    { ...UNTOUCHED, phy2: 'ofdma_dl=1 ofdma_ul=0 mimo_dl=1 mimo_ul=1' },
  );
});

test('forwarding experiments are independent and restore boot and administrator defaults', () => {
  const controls = [
    ['steering.defer_udp', 'bridge', 'defer_udp'],
    ['steering.wifi_fdb', 'bridge', 'wifi_fdb'],
    ['steering.cached_xmit', 'neighbour', 'cached_xmit'],
    ['steering.upload_hash', 'nf_flow_table', 'upload_hash'],
    ['wifi.tx_segments', 'mac80211', 'tx_segments'],
  ] as const;
  const files = controls.map(([, module, knob]) => {
    const dir = join(root, 'forward-sys', module, 'parameters');
    mkdirSync(dir, { recursive: true });
    const path = join(dir, knob);
    writeFileSync(path, 'N');
    return path;
  });
  const actual = (): string => files.map((f) => readFileSync(f, 'utf8').trim()).join('');
  const fdb = files[1];
  const tx = files[4];
  assert.ok(fdb !== undefined && tx !== undefined);
  writeFileSync(fdb, 'Y');
  run('forwarding', {});
  assert.equal(actual(), 'NYNNN');
  const settings = Object.fromEntries(controls.map(([key], i) => ['milkflint.' + key, i === 1 ? '0' : '1']));
  run('forwarding', settings);
  run('forwarding', settings);
  assert.equal(actual(), 'YNYYY');
  run('forwarding', {});
  assert.equal(actual(), 'NYNNN');
  assert.throws(() => {
    run('forwarding', { 'milkflint.wifi.tx_segments': 'invalid' });
  });
  assert.equal(actual(), 'NYNNN');
  rmSync(tx);
  assert.throws(() => {
    run('forwarding', { 'milkflint.wifi.tx_segments': '1' });
  });
  run('forwarding', {});
});

/** The real GRO script against a pretend /etc/config/sqm and WAN port. */
function groScript(queues: Record<string, Record<string, string>>): string {
  const r = join(root, 'gro');
  rmSync(r, { recursive: true, force: true });
  for (const d of [
    'etc/config',
    'lib/functions',
    'sys/class/net/eth1/device',
    'sys/class/net/br-guest',
    'proc/sys/net/core',
    'sys/class/net/wg_out',
    'var/run',
  ])
    mkdirSync(join(r, d), { recursive: true });
  writeFileSync(join(r, 'etc/config/sqm'), uciExport('sqm', 'queue', queues));
  writeFileSync(join(r, 'lib/functions.sh'), functionsSh(join(r, 'etc/config')));
  writeFileSync(join(r, 'lib/functions/network.sh'), 'network_get_physdev() { eval "$1=eth1"; }\n');
  return readFileSync(join(scripts, 'gro'), 'utf8')
    .replaceAll('. /lib/functions.sh', `. ${join(r, 'lib/functions.sh')}`)
    .replaceAll('. /lib/functions/network.sh', `. ${join(r, 'lib/functions/network.sh')}`)
    .replaceAll('/sys/class/net', join(r, 'sys/class/net'))
    .replaceAll('/proc/sys/net/core', join(r, 'proc/sys/net/core'))
    .replaceAll('/var/run/milkflint-tuning', join(r, 'var/run'));
}

function groShow(queues: Record<string, Record<string, string>>, uci: Record<string, string> = {}): string {
  const r = join(root, 'gro');
  writeFileSync(join(r, 'gro'), groScript(queues));
  return execFileSync('dash', [join(r, 'gro'), 'show'], {
    env: { PATH: `${join(root, 'bin')}:/usr/bin:/bin`, ...uci },
    encoding: 'utf8',
  }).trim();
}

const NO_QUEUE = 'dev=eth1 mode=fraglist auto=fraglist udp=0 max=65536 whole=0 offload=0';
const WHOLE = 'dev=eth1 mode=fraglist auto=fraglist udp=0 max=16384 whole=1 offload=0';
const WHOLE_PLAIN = 'dev=eth1 mode=plain auto=fraglist udp=1 max=16384 whole=1 offload=0';
const wanQueue = { enabled: '1', interface: 'eth1', download: '650000', iqdisc_opts: 'no-split-gso' };
const vpnQueue = { enabled: '1', interface: 'wg_out', download: '70000', iqdisc_opts: 'dual-dsthost nat' };
const guestQueue = { enabled: '1', interface: 'br-guest', download: '25000', iqdisc_opts: 'dual-srchost' };

test('gro: the internet queue’s download options decide, whatever comes before it', () => {
  assert.equal(groShow({}), NO_QUEUE);
  assert.equal(groShow({ wan: wanQueue }), WHOLE);
  assert.equal(groShow({ guest: guestQueue, vpn: vpnQueue, wan: wanQueue }), WHOLE);
});

test('gro: automatic is bounded fraglist; explicit plain groups forwarded UDP unless set', () => {
  const offload = { UCI_firewall__defaults_0__flow_offloading: '1' };
  const plain = { UCI_milkflint_gro_mode: 'plain' };
  assert.equal(groShow({ wan: wanQueue }, offload), WHOLE.replace('offload=0', 'offload=1'));
  assert.equal(groShow({ wan: wanQueue }, { ...offload, ...plain }), WHOLE_PLAIN.replace('offload=0', 'offload=1'));
  assert.equal(
    groShow({ wan: wanQueue }, { ...offload, ...plain, UCI_milkflint_gro_udp_fwd: '0' }),
    'dev=eth1 mode=plain auto=fraglist udp=0 max=16384 whole=1 offload=1',
  );
  // fraglist GRO groups UDP anyway: forwarding stays off
  assert.equal(groShow({}, offload), NO_QUEUE.replace('offload=0', 'offload=1'));
  // explicit fraglist with whole-group CAKE still defaults to 16 KB unless overridden
  assert.equal(
    groShow({ wan: wanQueue }, { UCI_milkflint_gro_mode: 'fraglist' }),
    'dev=eth1 mode=fraglist auto=fraglist udp=0 max=16384 whole=1 offload=0',
  );
  assert.equal(
    groShow({ wan: wanQueue }, { UCI_milkflint_gro_mode: 'fraglist', UCI_milkflint_gro_max_size: '32768' }),
    'dev=eth1 mode=fraglist auto=fraglist udp=0 max=32768 whole=1 offload=0',
  );
});

test('gro: with the internet queue off, a guest network’s or the VPN’s options don’t count', () => {
  const off = { ...wanQueue, enabled: '0' };
  assert.equal(groShow({ wan: off, vpn: { ...vpnQueue, iqdisc_opts: 'no-split-gso' } }), NO_QUEUE);
  assert.equal(groShow({ wan: off, guest: { ...guestQueue, iqdisc_opts: 'no-split-gso' } }), NO_QUEUE);
});

test('explicit UDP lists follow plain bounded GRO and restore only a managed setting', () => {
  const script = groScript({ wan: wanQueue });
  const knob = join(root, 'gro/proc/sys/net/core/gro_udp_fwd_fraglist');
  const active = { 'milkflint.gro.mode': 'plain', 'milkflint.gro.udp_fraglist': '1' };
  const get = (): string => readFileSync(knob, 'utf8').trim();
  for (const tool of ['ip', 'ethtool']) {
    const path = join(root, 'bin', tool);
    writeFileSync(path, '#!/bin/sh\nexit 0\n');
    chmodSync(path, 0o755);
  }
  writeFileSync(knob, '0');
  tuningApply(active, true, script);
  assert.equal(get(), '1');
  // switching back to automatic (fraglist) releases the plain-mode sysctl override
  tuningApply({ 'milkflint.gro.udp_fraglist': '1' }, false, script);
  assert.equal(get(), '0');
  tuningApply(active, false, script);
  assert.equal(get(), '1');
  tuningApply({ ...active, 'milkflint.gro.max_size': '65536' }, false, script);
  assert.equal(get(), '0');
  tuningApply(active, false, script);
  assert.equal(get(), '1');
  tuningApply({}, false, script);
  assert.equal(get(), '0');
  writeFileSync(knob, '1');
  tuningApply(active, true, script);
  tuningApply({}, false, script);
  assert.equal(get(), '1');
});

test('gro: a partially applied port change releases the UDP override until a successful retry', () => {
  const script = groScript({ wan: wanQueue });
  const knob = join(root, 'gro/proc/sys/net/core/gro_udp_fwd_fraglist');
  const cache = join(root, 'tuning-run', 'gro');
  const active = { 'milkflint.gro.mode': 'plain', 'milkflint.gro.udp_fraglist': '1' };
  for (const tool of ['ip', 'ethtool']) {
    const path = join(root, 'bin', tool);
    writeFileSync(path, `#!/bin/sh\n[ "$UCI_reject" != "${tool}" ]\n`);
    chmodSync(path, 0o755);
  }
  writeFileSync(knob, '0');
  for (const reject of ['ip', 'ethtool']) {
    tuningApply(active, true, script);
    assert.equal(readFileSync(knob, 'utf8').trim(), '1');
    tuningApply({ ...active, reject, 'milkflint.gro.max_size': '8192' }, false, script);
    assert.equal(existsSync(cache), false);
    assert.equal(readFileSync(knob, 'utf8').trim(), '0');
    tuningApply(active, false, script);
    assert.equal(readFileSync(knob, 'utf8').trim(), '1');
    tuningApply({}, false, script);
    assert.equal(readFileSync(knob, 'utf8').trim(), '0');
  }
});

test('gro: a rejected change stays pending until a reload succeeds', () => {
  const script = groScript({ wan: wanQueue });
  const cache = join(root, 'tuning-run', 'gro');
  const calls = join(root, 'gro', 'calls');
  const settings = { 'milkflint.gro.mode': 'plain', 'milkflint.gro.udp_fwd': '0' };
  for (const tool of ['ethtool', 'ip']) {
    const file = join(root, 'bin', tool);
    writeFileSync(
      file,
      `#!/bin/sh
echo "${tool} $*" >> "${calls}"
case "$UCI_reject $*" in
  "udp -K eth1 rx-udp-gro-forwarding off"|"size link set "*) exit 1 ;;
esac
`,
    );
    chmodSync(file, 0o755);
  }
  tuningApply({ ...settings, reject: 'udp' }, true, script);
  assert.equal(existsSync(cache), false);
  assert.match(readFileSync(calls, 'utf8'), /ip link set dev eth1 gro_max_size 16384 gro_ipv4_max_size 16384/);
  tuningApply({ ...settings, reject: 'size' }, false, script);
  assert.equal(existsSync(cache), false);
  tuningApply(settings, false, script);
  assert.equal(readFileSync(cache, 'utf8').trim(), WHOLE_PLAIN.replace('udp=1', 'udp=0'));
  const applied = readFileSync(calls, 'utf8');
  assert.equal(applied.match(/rx-udp-gro-forwarding off/g)?.length, 3);
  tuningApply(settings, false, script);
  assert.equal(readFileSync(calls, 'utf8'), applied);
});
