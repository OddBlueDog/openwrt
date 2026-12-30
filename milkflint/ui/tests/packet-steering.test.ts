// The router's packet steering run for real against a pretend /proc and /sys as
// on the GL-MT6000 with four RX rings, which no VM has (mtk_eth is hardware):
// where each interrupt and Wi-Fi thread goes, in each layout. The Ethernet's NAPI
// has no threads: it runs where its interrupts do. The pretend files are what
// the router has; ethtool and taskset are logged, not run.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { after, test } from 'node:test';
import { fileURLToPath } from 'node:url';

const script = fileURLToPath(new URL('../../../package/milkflint/milkflint-ui/files/packet-steering.sh', import.meta.url));

const THREADS: Record<string, string> = {
  '1156': 'napi/phy0-10',
  '1157': 'napi/phy0-15',
  '1183': 'mt76-tx phy0',
  '900': 'kworker/0:1',
};
const WIFI = ['1156', '1157', '1183'];

const INTERRUPTS = `           CPU0       CPU1       CPU2       CPU3
119:      65580          0          0          0     GICv3 221 Level     15100000.ethernet
120:          0    4625019          0          0     GICv3 222 Level     15100000.ethernet
121:          0          0    3555013          0     GICv3 223 Level     15100000.ethernet
122:          0          0          0    3590472     GICv3 224 Level     15100000.ethernet
123:    3991841          0          0          0     GICv3 229 Level     15100000.ethernet
130:          1          0          0          0     GICv3 230 Level     other.device
`;
const IRQS = ['119', '120', '121', '122', '123', '130'];
/** the affinity a run leaves: rings 0-3, what was sent (GIC 229), and another device's, never touched */
const irqs = (rings: [string, string, string, string], tx: string): Record<string, string> => ({
  '119': rings[0],
  '120': rings[1],
  '121': rings[2],
  '122': rings[3],
  '123': tx,
  '130': 'untouched',
});
/** ring N on CPU N, what was sent on CPU0 */
const RSS_IRQS = irqs(['1', '2', '4', '8'], '1');
/** every flow on ring 0, on CPU0 */
const RPS_IRQS = irqs(['1', '1', '1', '1'], '1');
const ANY_CPU = irqs(['f', 'f', 'f', 'f'], 'f');

interface Result {
  /** each thread's CPU mask, from taskset */
  mask: Record<string, string>;
  /** ethtool's -X calls */
  rss: string[];
  affinity: Record<string, string>;
  rps: Record<string, string>;
  /** packet-steering.uc's arguments, when it was handed over to */
  openwrt: string | undefined;
  /** xps_cpus of every ifb's queues, as "<ifb>/<queue>" */
  xps: Record<string, string>;
  /** mtk_eth's parameters after the run (those the image has) */
  ethParams: Record<string, string>;
}

interface Setup {
  arg?: string;
  uci?: Record<string, string>;
  /** the Ethernet has four rings (ethtool -x says so) */
  rings?: boolean;
  /** ethtool -X refuses */
  rssRefused?: boolean;
  noEthtool?: boolean;
  /** how many CPUs /proc/cpuinfo has (4) */
  cpus?: number;
  interrupts?: string;
  /** devices on top of another (802.1Q VLANs, as netifd names them): name → the device under it */
  vlans?: Record<string, string>;
  /** a PPPoE session up with Smart Queue on it: pppoe-wan (a PPP device) and its four-queue ifb, plus eth1's ifb */
  pppIfb?: boolean;
  /** Smart Queue's download with multi-queue on an Ethernet WAN: eth1's four-queue ifb */
  ethIfb?: boolean;
  /** a WireGuard device's four-queue ifb (its packets aren't RPS'd: no sub-queue per CPU) */
  wgIfb?: boolean;
  /** OpenWrt's packet-steering.uc sets eth1's RPS (all CPUs; none when off), as it does */
  openwrtRps?: boolean;
  /** the four-queue ifb of a device made by vlans (a VLAN WAN's) */
  vlanIfb?: string;
  /** lan1 a DSA port of eth0, as on the router: lan1's lower is eth0, which has DSA's tagging attribute */
  dsa?: boolean;
  /** mtk_eth's parameters the image has (pdma_stag, dsa_gro), with what they hold before the run: dsa_gro on, as the driver has it */
  ethParams?: Record<string, string>;
}

// The router's programs, once for every run (macOS takes its time over an
// executable it hasn't seen): $ROOT is the run's folder, with its log and its uci
const tools = mkdtempSync(join(tmpdir(), 'steering-tools-'));
after(() => {
  rmSync(tools, { recursive: true, force: true });
});
for (const [name, text] of Object.entries({
  'bin/uci': `if [ "$2" = show ]; then grep "^$3\\." "$ROOT/uci.show"; exit 0; fi
while IFS= read -r l; do case "$l" in "$3="*) echo "\${l#"$3="}"; exit 0 ;; esac; done < "$ROOT/uci.get"
exit 1`,
  'bin/taskset': 'echo "taskset $*" >> "$ROOT/log"',
  'ethtool/ethtool': `case "$1" in
-x) echo "RX flow hash indirection table for $2 with $RINGS RX ring(s):" ;;
-X) echo "ethtool $*" >> "$ROOT/log"; exit "$RSS_REFUSED" ;;
esac`,
  'libexec/milkflint/ports': 'echo eth1',
  'libexec/network/packet-steering.uc': `echo "openwrt $*" >> "$ROOT/log"
[ -n "$OPENWRT_RPS" ] || exit 0
eval "last=\\\${$#}"; [ "$last" = 0 ] && m=0 || m=f
echo $m > "$ROOT/sys/class/net/eth1/queues/rx-0/rps_cpus"`,
})) {
  mkdirSync(dirname(join(tools, name)), { recursive: true });
  writeFileSync(join(tools, name), `#!/bin/sh\n${text}\n`);
  chmodSync(join(tools, name), 0o755);
}

// the Ethernet driver's own switches (990-18, 990-19)
const ETH_PARAMS = { pdma_stag: 'N', dsa_gro: 'Y' };

function run(setup: Setup = {}): Result {
  const root = mkdtempSync(join(tmpdir(), 'steering-'));
  try {
    const log = join(root, 'log');
    for (const name of ['proc', 'sys/class/net']) mkdirSync(join(root, name), { recursive: true });
    writeFileSync(join(root, 'proc/interrupts'), setup.interrupts ?? INTERRUPTS);
    writeFileSync(
      join(root, 'proc/cpuinfo'),
      Array.from({ length: setup.cpus ?? 4 }, (_, n) => `processor : ${String(n)}\n`).join(''),
    );
    for (const [pid, comm] of Object.entries(THREADS)) {
      mkdirSync(join(root, 'proc', pid));
      writeFileSync(join(root, 'proc', pid, 'comm'), `${comm}\n`);
    }
    for (const irq of IRQS) {
      mkdirSync(join(root, 'proc/irq', irq), { recursive: true });
      writeFileSync(join(root, 'proc/irq', irq, 'smp_affinity'), 'untouched\n');
    }
    // eth1: the MAC with RSS; lan1: the switch's; phy1-ap0: Wi-Fi, no driver link
    const driver = join(root, 'drivers/mtk_soc_eth');
    mkdirSync(driver, { recursive: true });
    for (const [dev, queues, isEth] of [
      ['eth0', 2, true],
      ['eth1', 4, true],
      ['lan1', 1, false],
      ['phy1-ap0', 1, false],
    ] as const) {
      for (let q = 0; q < queues; q++) {
        mkdirSync(join(root, 'sys/class/net', dev, 'queues', `rx-${String(q)}`), { recursive: true });
        writeFileSync(join(root, 'sys/class/net', dev, 'queues', `rx-${String(q)}`, 'rps_cpus'), 'unset\n');
      }
      if (isEth) {
        mkdirSync(join(root, 'sys/class/net', dev, 'device'));
        symlinkSync(driver, join(root, 'sys/class/net', dev, 'device/driver'));
      }
    }
    if (setup.dsa === true) {
      mkdirSync(join(root, 'sys/class/net/eth0/dsa'));
      writeFileSync(join(root, 'sys/class/net/eth0/dsa/tagging'), 'mtk\n');
      symlinkSync(join(root, 'sys/class/net/eth0'), join(root, 'sys/class/net/lan1/lower_eth0'));
    }
    const ethParams = join(root, 'sys/module/mtk_eth/parameters');
    mkdirSync(ethParams, { recursive: true });
    for (const [name, v] of Object.entries(setup.ethParams ?? ETH_PARAMS)) writeFileSync(join(ethParams, name), `${v}\n`);
    for (const [vlan, under] of Object.entries(setup.vlans ?? {})) {
      mkdirSync(join(root, 'sys/class/net', vlan, 'queues/rx-0'), { recursive: true });
      writeFileSync(join(root, 'sys/class/net', vlan, 'queues/rx-0/rps_cpus'), 'unset\n');
      symlinkSync(join(root, 'sys/class/net', under), join(root, 'sys/class/net', vlan, `lower_${under}`));
    }
    const ifbs: string[] = [];
    if (setup.pppIfb === true) {
      mkdirSync(join(root, 'sys/class/net/pppoe-wan/queues/rx-0'), { recursive: true });
      writeFileSync(join(root, 'sys/class/net/pppoe-wan/type'), '512\n');
      ifbs.push('ifb4pppoe-wan', 'ifb4eth1');
    }
    if (setup.ethIfb === true) ifbs.push('ifb4eth1');
    if (setup.vlanIfb !== undefined) ifbs.push(`ifb4${setup.vlanIfb}`);
    if (setup.wgIfb === true) {
      mkdirSync(join(root, 'sys/class/net/wg0/queues/rx-0'), { recursive: true });
      writeFileSync(join(root, 'sys/class/net/wg0/queues/rx-0/rps_cpus'), '0\n');
      writeFileSync(join(root, 'sys/class/net/wg0/type'), '65534\n');
      ifbs.push('ifb4wg0');
    }
    for (const ifb of new Set(ifbs)) {
      for (let q = 0; q < 4; q++) {
        mkdirSync(join(root, 'sys/class/net', ifb, 'queues', `tx-${String(q)}`), { recursive: true });
        writeFileSync(join(root, 'sys/class/net', ifb, 'queues', `tx-${String(q)}`, 'xps_cpus'), 'unset\n');
      }
      writeFileSync(join(root, 'sys/class/net', ifb, 'type'), '1\n');
    }
    // what uci -q get and uci -q show print
    const settings = Object.entries(setup.uci ?? {});
    writeFileSync(join(root, 'uci.get'), settings.map(([k, v]) => `${k}=${v}\n`).join(''));
    // (show prints a section's type without quotes)
    writeFileSync(
      join(root, 'uci.show'),
      settings.map(([k, v]) => `${k}=${k.split('.').length === 2 ? v : `'${v}'`}\n`).join(''),
    );

    const text = readFileSync(script, 'utf8')
      .replaceAll('/proc/', `${root}/proc/`)
      .replaceAll('/sys/class/net', `${root}/sys/class/net`)
      .replaceAll('/sys/module/', `${root}/sys/module/`)
      .replaceAll('/usr/libexec/', `${tools}/libexec/`);
    const scriptCopy = join(root, 'steer.sh');
    writeFileSync(scriptCopy, text);
    writeFileSync(log, '');
    execFileSync('/bin/sh', [scriptCopy, ...(setup.arg === undefined ? [] : [setup.arg])], {
      env: {
        PATH: `${setup.noEthtool === true ? '' : `${tools}/ethtool:`}${tools}/bin:/usr/bin:/bin`,
        ROOT: root,
        RINGS: setup.rings === false ? '1' : '4',
        RSS_REFUSED: setup.rssRefused === true ? '1' : '0',
        OPENWRT_RPS: setup.openwrtRps === true ? '1' : '',
      },
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
    });

    const lines = readFileSync(log, 'utf8')
      .split('\n')
      .filter((l) => l !== '');
    const mask: Record<string, string> = {};
    for (const l of lines) {
      const m = /^taskset -p (\S+) (\d+)$/.exec(l);
      if (m?.[1] !== undefined && m[2] !== undefined) mask[m[2]] = m[1];
    }
    const rps: Record<string, string> = {};
    for (const [dev, q] of [
      ['eth0', 0],
      ['eth0', 1],
      ['eth1', 0],
      ['eth1', 3],
      ['lan1', 0],
      ['phy1-ap0', 0],
    ] as const) {
      rps[`${dev}/${String(q)}`] = readFileSync(
        join(root, 'sys/class/net', dev, 'queues', `rx-${String(q)}`, 'rps_cpus'),
        'utf8',
      ).trim();
    }
    return {
      mask,
      rss: lines.filter((l) => l.startsWith('ethtool ')).map((l) => l.slice(8)),
      affinity: Object.fromEntries(
        IRQS.map((irq) => [irq, readFileSync(join(root, 'proc/irq', irq, 'smp_affinity'), 'utf8').trim()]),
      ),
      rps,
      openwrt: lines.find((l) => l.startsWith('openwrt '))?.slice(8),
      xps: Object.fromEntries(
        [...new Set(ifbs)].flatMap((ifb) =>
          [0, 1, 2, 3].map((q) => [
            `${ifb}/${String(q)}`,
            readFileSync(join(root, 'sys/class/net', ifb, 'queues', `tx-${String(q)}`, 'xps_cpus'), 'utf8').trim(),
          ]),
        ),
      ),
      ethParams: Object.fromEntries(
        Object.keys(setup.ethParams ?? ETH_PARAMS).map((name) => [name, readFileSync(join(ethParams, name), 'utf8').trim()]),
      ),
    };
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

const NO_RPS = { 'eth0/0': '0', 'eth0/1': '0', 'eth1/0': '0', 'eth1/3': '0', 'lan1/0': '0', 'phy1-ap0/0': '0' };
/** the RPS layout's: what the WAN port receives, over CPUs 1-3 */
const WAN_RPS = { ...NO_RPS, 'eth1/0': 'e', 'eth1/3': 'e' };
/** RSS chosen with PPPoE on the WAN port: its ring 0 only */
const PPPOE_RPS = { ...NO_RPS, 'eth1/0': 'e' };
const SPREAD = '-X eth1 weight 0 1 1 1';
const ONE_RING = '-X eth1 weight 0 1 0 0';
const RING0 = '-X eth1 equal 1';
const ETHERNET_FIRST = { 'milkflint.steering.priority': 'ethernet' };
// RSS chosen on the page, whatever the line, or turned off
const RSS = { 'milkflint.steering.rss': '1' };
const NO_RSS = { 'milkflint.steering.rss': '0' };
const OPENWRT = { 'milkflint.steering.layout': 'openwrt' };
// RSS can't hash inside PPPoE: a PPPoE session's packets all arrive on its
// port's ring 0, on CPU0, as the switch's (eth0's) do anyway
const PPPOE = { 'network.wan.proto': 'pppoe', 'network.wan.device': 'eth1' };

function assertWifi(r: Result, mask: string, why?: string): void {
  for (const pid of WIFI) assert.equal(r.mask[pid], mask, why ?? pid);
  assert.equal(r.mask['900'], undefined, 'only the Wi-Fi threads move');
}

/** a queue of sqm's, as uci has it: 300 Mbit/s down on eth1 with one CAKE unless told otherwise */
const queue = (name: string, options: Record<string, string> = {}): Record<string, string> =>
  Object.fromEntries([
    [`sqm.${name}`, 'queue'],
    ...Object.entries({ enabled: '1', interface: 'eth1', download: '300000', use_mq: '0', ...options }).map(([k, v]) => [
      `sqm.${name}.${k}`,
      v,
    ]),
  ]) as Record<string, string>;

test('with four rings by default: WAN flows on rings 1-3, each on its own CPU, the LAN ports’ and what is sent on CPU0', () => {
  const r = run({ dsa: true });
  assert.deepEqual(r.rss, [SPREAD]);
  assert.deepEqual(r.affinity, RSS_IRQS);
  assert.deepEqual(r.rps, NO_RPS);
  assertWifi(r, 'f');
  assert.equal(r.openwrt, undefined);
});

test('RSS needs no Ethernet NAPI threads: none are there, and none are looked for', () => {
  assert.ok(!Object.values(THREADS).some((t) => t.includes('mtk_eth')));
  assert.doesNotMatch(readFileSync(script, 'utf8'), /napi\/mtk_eth|rtprio/);
});

function assertRpsLayout(r: Result, wifi = 'f'): void {
  assert.deepEqual(r.rss, [RING0]);
  assert.deepEqual(r.affinity, RPS_IRQS);
  assertWifi(r, wifi);
  // what the WAN port receives over CPUs 1-3, and nothing of the LAN ports'
  assert.deepEqual(r.rps, WAN_RPS);
}

test('RSS turned off: the RPS layout, every flow on ring 0, on CPU0', () => {
  assertRpsLayout(run({ uci: NO_RSS }));
  assertRpsLayout(run({ uci: NO_RSS, dsa: true }));
});

test('an Ethernet without the rings: the RPS layout', () => {
  assertRpsLayout(run({ rings: false }));
});

test('RSS the driver refuses: the RPS layout, not half of each', () => {
  const r = run({ rssRefused: true });
  assert.deepEqual(r.rss, [SPREAD, RING0]);
  assert.deepEqual(r.affinity, RPS_IRQS);
  assert.deepEqual(r.rps, WAN_RPS);
  // with one CAKE too, and then the Wi-Fi threads get CPU1 back where Ethernet comes first
  const one = run({ rssRefused: true, uci: { ...ETHERNET_FIRST, ...queue('wan') } });
  assert.deepEqual(one.rss, [ONE_RING, RING0]);
  assert.deepEqual(one.affinity, RPS_IRQS);
  assert.deepEqual(one.rps, WAN_RPS);
  assertWifi(one, 'e');
});

test('no fourth ring’s interrupt: no RSS', () => {
  const interrupts = INTERRUPTS.split('\n')
    .filter((l) => !l.includes(' 224 '))
    .join('\n');
  const r = run({ interrupts });
  assert.deepEqual(r.rss, [RING0]);
  assert.deepEqual(r.affinity, { ...RPS_IRQS, '122': 'untouched' });
});

test('no interrupt for what was sent (another image’s): the rest of the layout as usual', () => {
  const interrupts = INTERRUPTS.split('\n')
    .filter((l) => !l.includes(' 229 '))
    .join('\n');
  const r = run({ interrupts });
  assert.deepEqual(r.rss, [SPREAD]);
  assert.deepEqual(r.affinity, { ...RSS_IRQS, '123': 'untouched' });
});

test('no ethtool in the image: the RPS layout, no failure', () => {
  const r = run({ noEthtool: true });
  assert.equal(r.rss.length, 0);
  assert.deepEqual(r.rps, WAN_RPS);
  assert.deepEqual(r.affinity, RPS_IRQS);
});

test('off: every interrupt and Wi-Fi thread on any CPU, no RPS, one ring, whoever comes first', () => {
  for (const uci of [{}, ETHERNET_FIRST, queue('wan'), PPPOE]) {
    const r = run({ arg: '0', uci });
    assert.deepEqual(r.rss, [RING0]);
    assert.deepEqual(r.affinity, ANY_CPU);
    assertWifi(r, 'f');
    assert.deepEqual(r.rps, NO_RPS);
  }
});

// --- one CAKE, one CPU -------------------------------------------------------

test('Smart Queue with one CAKE on the WAN port: its downloads on ring 1 alone', () => {
  const r = run({ uci: queue('wan') });
  assert.deepEqual(r.rss, [ONE_RING]);
  assert.deepEqual(r.affinity, RSS_IRQS, 'the interrupts stay where they are, so multi-queue needs only the table');
  assert.deepEqual(r.rps, NO_RPS);
  assertWifi(r, 'f');
  // with Ethernet first the Wi-Fi threads leave it that CPU, and nothing else differs
  const eth = run({ uci: { ...ETHERNET_FIRST, ...queue('wan') } });
  assertWifi(eth, 'c');
  assert.deepEqual([eth.rss, eth.affinity, eth.rps], [r.rss, r.affinity, r.rps]);
});

test('Smart Queue with multi-queue: rings 1-3, one for each sub-queue', () => {
  const r = run({ uci: queue('wan', { use_mq: '1' }) });
  assert.deepEqual(r.rss, [SPREAD]);
  assertWifi(r, 'f');
  assertWifi(run({ uci: { ...ETHERNET_FIRST, ...queue('wan', { use_mq: '1' }) } }), 'e');
});

test('a queue without use_mq set is one CAKE, as sqm reads it', () => {
  const uci = queue('wan');
  Reflect.deleteProperty(uci, 'sqm.wan.use_mq');
  assert.deepEqual(run({ uci }).rss, [ONE_RING]);
});

test('an unnamed queue (LuCI’s own) counts as a named one does', () => {
  assert.deepEqual(run({ uci: queue('@queue[0]') }).rss, [ONE_RING]);
  assert.deepEqual(run({ uci: queue('@queue[0]', { use_mq: '1' }) }).rss, [SPREAD]);
});

test('nothing shapes the download: rings 1-3', () => {
  const off: Record<string, Record<string, string>> = {
    'no queue': {},
    'a queue that is off': queue('wan', { enabled: '0' }),
    'upload only (no download rate)': queue('wan', { download: '0' }),
    'upload only (an empty one)': queue('wan', { download: '' }),
    'no device': queue('wan', { interface: '' }),
  };
  for (const [why, uci] of Object.entries(off)) {
    const r = run({ uci: { ...ETHERNET_FIRST, ...uci } });
    assert.deepEqual(r.rss, [SPREAD], why);
    assertWifi(r, 'e', why);
  }
});

test('a guest network’s, a VPN’s or a LAN port’s queue says nothing about the WAN’s downloads', () => {
  for (const dev of ['br-guest', 'br-net3', 'wg_out1', 'ovpn_out2', 'ifb4eth1', 'lan1', 'eth0', 'phy1-ap0']) {
    const r = run({ dsa: true, uci: { ...ETHERNET_FIRST, ...queue('other', { interface: dev }) } });
    assert.deepEqual(r.rss, [SPREAD], dev);
    assertWifi(r, 'e', dev);
  }
  // before or after the WAN's own, and whatever their use_mq
  for (const [guest, wan] of [
    ['a_guest', 'b_wan'],
    ['b_guest', 'a_wan'],
  ] as const) {
    assert.deepEqual(
      run({ uci: { ...queue(guest, { interface: 'br-guest', use_mq: '1' }), ...queue(wan) } }).rss,
      [ONE_RING],
      guest,
    );
    assert.deepEqual(
      run({ uci: { ...queue(guest, { interface: 'br-guest' }), ...queue(wan, { use_mq: '1' }) } }).rss,
      [SPREAD],
      guest,
    );
  }
});

test('an old queue left off before the one that runs: only the one that runs counts', () => {
  assert.deepEqual(run({ uci: { ...queue('a', { enabled: '0', use_mq: '1' }), ...queue('b') } }).rss, [ONE_RING]);
  assert.deepEqual(run({ uci: { ...queue('a', { enabled: '0' }), ...queue('b', { use_mq: '1' }) } }).rss, [SPREAD]);
});

test('two lines on VLANs of the WAN port: one ring only when neither has multi-queue', () => {
  const vlans = { 'eth1.10': 'eth1', 'eth1.20': 'eth1' };
  const both = (mq: string): Record<string, string> => ({
    ...queue('a', { interface: 'eth1.10' }),
    ...queue('b', { interface: 'eth1.20', use_mq: mq }),
  });
  assert.deepEqual(run({ vlans, uci: both('0') }).rss, [ONE_RING]);
  assert.deepEqual(run({ vlans, uci: both('1') }).rss, [SPREAD]);
});

test('one CAKE on a VLAN of the WAN port, by any name, or before netifd has made it: ring 1', () => {
  assert.deepEqual(run({ vlans: { 'eth1.10': 'eth1' }, uci: queue('wan', { interface: 'eth1.10' }) }).rss, [ONE_RING]);
  assert.deepEqual(run({ vlans: { wan_vlan: 'eth1' }, uci: queue('wan', { interface: 'wan_vlan' }) }).rss, [ONE_RING]);
  assert.deepEqual(run({ uci: queue('wan', { interface: 'eth1.10' }) }).rss, [ONE_RING]);
});

test('RSS chosen with PPPoE: one CAKE leaves the rings and the Wi-Fi threads alone, as RPS spreads its packets', () => {
  for (const dev of ['pppoe-wan', 'eth1']) {
    const r = run({ uci: { ...ETHERNET_FIRST, ...PPPOE, ...RSS, ...queue('wan', { interface: dev }) }, pppIfb: true });
    assert.deepEqual(r.rss, [SPREAD], dev);
    assert.deepEqual(r.rps, PPPOE_RPS, dev);
    assertWifi(r, 'e', dev);
  }
});

test('one CAKE in the RPS layout: nothing changes there', () => {
  assertRpsLayout(run({ uci: { ...queue('wan'), ...NO_RSS } }));
  assertRpsLayout(run({ uci: { ...queue('wan', { interface: 'pppoe-wan' }), ...PPPOE } }));
});

// --- who comes first ---------------------------------------------------------

test('Ethernet first: the Wi-Fi threads off CPU0 in every layout, and nothing else moves', () => {
  for (const uci of [{}, NO_RSS, PPPOE, queue('wan', { use_mq: '1' })] as Record<string, string>[]) {
    const wifi = run({ uci });
    const eth = run({ uci: { ...uci, ...ETHERNET_FIRST } });
    assertWifi(wifi, 'f');
    assertWifi(eth, 'e');
    assert.deepEqual([eth.rss, eth.affinity, eth.rps], [wifi.rss, wifi.affinity, wifi.rps]);
  }
  assertRpsLayout(run({ uci: { ...ETHERNET_FIRST, ...NO_RSS } }), 'e');
  assertRpsLayout(run({ uci: { ...ETHERNET_FIRST, ...PPPOE } }), 'e');
});

test('Wi-Fi first: unset, as the page writes it, or anything unknown', () => {
  for (const v of ['wifi', '', 'Ethernet', '1'])
    assertWifi(run({ uci: { 'milkflint.steering.priority': v, ...queue('wan') } }), 'f', v);
});

test('fewer CPUs than the MT7986’s four (a VM): no mask names one that isn’t there', () => {
  const two = run({ cpus: 2, uci: { ...ETHERNET_FIRST, ...queue('wan') } });
  assertWifi(two, '2');
  assertWifi(run({ cpus: 2 }), '3');
  assertWifi(run({ cpus: 2, arg: '0' }), '3');
  assert.equal(run({ cpus: 2, uci: NO_RSS }).rps['eth1/0'], '2');
});

// --- the retired switches ----------------------------------------------------

test('switches earlier versions kept in the config change nothing any more', () => {
  const plain = run({ dsa: true });
  for (const option of ['wifi_all', 'rings_rt', 'lan_rps', 'dsa_gro'])
    for (const v of ['0', '1'])
      assert.deepEqual(run({ dsa: true, uci: { [`milkflint.steering.${option}`]: v } }), plain, `${option}=${v}`);
});

// --- the Ethernet driver's switches ------------------------------------------

test('the special tag (pdma_stag): on only with "1", as the page writes it, in every layout', () => {
  const on = { 'milkflint.steering.pdma_stag': '1' };
  assert.equal(run({ uci: on }).ethParams['pdma_stag'], 'Y');
  assert.equal(run({ uci: on, arg: '0' }).ethParams['pdma_stag'], 'Y');
  assert.equal(run({ uci: { ...on, ...OPENWRT } }).ethParams['pdma_stag'], 'Y');
  for (const v of ['0', 'yes', 'on', 'Y', ''])
    assert.equal(
      run({ ethParams: { pdma_stag: 'Y', dsa_gro: 'Y' }, uci: { 'milkflint.steering.pdma_stag': v } }).ethParams['pdma_stag'],
      'N',
      v,
    );
});

test('one-pass LAN receive (dsa_gro) is the driver’s own: read, never written', () => {
  for (const v of ['Y', 'N'])
    for (const uci of [{}, { 'milkflint.steering.dsa_gro': v === 'Y' ? '0' : '1' }, OPENWRT])
      assert.equal(run({ dsa: true, uci, ethParams: { pdma_stag: 'N', dsa_gro: v } }).ethParams['dsa_gro'], v);
});

test('an image without the Ethernet driver’s switches: nothing made, the same layout', () => {
  const r = run({ dsa: true, ethParams: {}, uci: { 'milkflint.steering.pdma_stag': '1' } });
  assert.deepEqual(r.ethParams, {});
  assert.deepEqual(r.rps, NO_RPS);
  assert.deepEqual(r.rss, [SPREAD]);
});

// PPPoE over a port of the switch: what it receives comes in on eth0's ring 0
const LAN_PPPOE = { 'network.wan.proto': 'pppoe', 'network.wan.device': 'lan1' };

test('PPPoE on a LAN port: RPS there with one-pass receive, on the switch port without', () => {
  for (const uci of [LAN_PPPOE, { ...LAN_PPPOE, ...RSS }, { ...LAN_PPPOE, ...NO_RSS }]) {
    const wan = (uci as Record<string, string>)['milkflint.steering.rss'] === '1' ? '0' : 'e';
    const rps = { ...NO_RPS, 'eth1/0': wan, 'eth1/3': wan };
    assert.deepEqual(run({ dsa: true, uci }).rps, { ...rps, 'lan1/0': 'e' });
    assert.deepEqual(run({ dsa: true, uci, ethParams: { pdma_stag: 'N', dsa_gro: 'N' } }).rps, { ...rps, 'eth0/0': 'e' });
    assert.deepEqual(run({ dsa: true, uci, arg: '0' }).rps, NO_RPS);
  }
});

test('one-pass LAN receive: a device that isn’t a DSA port keeps its own mask', () => {
  // lan1 without a switch port under it (no DSA tagging on eth0): a port of its own
  assert.deepEqual(run({ uci: LAN_PPPOE }).rps, { ...WAN_RPS, 'lan1/0': 'e' });
  assert.equal(run({ uci: NO_RSS }).rps['lan1/0'], '0');
});

// --- PPPoE -------------------------------------------------------------------

test('a PPPoE WAN, automatic: the RPS layout, as RSS would spread nothing', () => {
  assertRpsLayout(run({ uci: PPPOE }));
});

test('a PPPoE interface by another name than wan, or on a VLAN device: the RPS layout too', () => {
  assertRpsLayout(run({ uci: { 'network.fttp.proto': 'pppoe', 'network.fttp.device': 'eth1', 'network.wan.proto': 'dhcp' } }));
  assertRpsLayout(run({ uci: { ...PPPOE, 'network.wan.device': 'wan_vlan' }, vlans: { wan_vlan: 'eth1' } }));
});

test('a DHCP WAN, automatic or RSS chosen: RSS', () => {
  for (const uci of [{ 'network.wan.proto': 'dhcp', 'network.wan.device': 'eth1' }, RSS]) {
    const r = run({ uci });
    assert.deepEqual(r.rss, [SPREAD]);
    assert.deepEqual(r.rps, NO_RPS);
  }
});

test('RSS chosen on a PPPoE WAN: RSS, with its port’s ring 0 spread over CPUs 1-3, rings 1-3 still without RPS', () => {
  const r = run({ uci: { ...PPPOE, ...RSS } });
  assert.deepEqual(r.rss, [SPREAD]);
  assert.deepEqual(r.affinity, RSS_IRQS);
  assert.deepEqual(r.rps, PPPOE_RPS);
});

test('RSS chosen on a PPPoE WAN on a VLAN: the port under the VLAN', () => {
  assert.equal(run({ uci: { ...PPPOE, ...RSS, 'network.wan.device': 'eth1.101' } }).rps['eth1/0'], 'e');
});

test('RSS chosen on a PPPoE WAN on a VLAN device with a name of its own: the port under it', () => {
  const r = run({ uci: { ...PPPOE, ...RSS, 'network.wan.device': 'wan_vlan' }, vlans: { wan_vlan: 'eth1' } });
  assert.deepEqual(r.rps, PPPOE_RPS);
});

test('RSS chosen, a PPPoE interface by another name than wan: its port too', () => {
  const r = run({
    uci: { 'network.fttp.proto': 'pppoe', 'network.fttp.device': 'eth1', 'network.wan.proto': 'dhcp', ...RSS },
  });
  assert.deepEqual(r.rps, PPPOE_RPS);
});

/** an ifb's four queues' xps_cpus: a sub-queue per CPU, or each "0" (the kernel's choice by receive queue) */
const PER_CPU = ['1', '2', '4', '8'];
const KERNELS = ['0', '0', '0', '0'];
const xpsOf = (ifb: string, v: readonly string[]): Record<string, string> =>
  Object.fromEntries(v.map((x, q) => [`${ifb}/${String(q)}`, x]));

// sqm-scripts' 109 gives a PPP device's ifb a sub-queue per CPU, and 110 an
// RPS-spread port's, which holds only while each flow stays on one CPU
test('a PPPoE session’s ifb: a sub-queue per CPU while steering is on; its port’s, RPS-spread, too', () => {
  const r = run({ uci: PPPOE, pppIfb: true });
  assert.deepEqual(r.xps, { ...xpsOf('ifb4pppoe-wan', PER_CPU), ...xpsOf('ifb4eth1', PER_CPU) });
});

test('a PPPoE session’s ifb with steering off: no sub-queue per CPU (the threads move between CPUs)', () => {
  const off = { ...xpsOf('ifb4pppoe-wan', KERNELS), ...xpsOf('ifb4eth1', KERNELS) };
  assert.deepEqual(run({ uci: PPPOE, pppIfb: true, arg: '0' }).xps, off);
  assert.deepEqual(run({ uci: { ...PPPOE, 'milkflint.steering.layout': 'openwrt' }, pppIfb: true, arg: '0' }).xps, off);
});

// RSS off on an Ethernet WAN: every packet comes in on ring 0, RPS spreads
// them over CPUs 1-3, and without XPS the kernel would hand all of them to
// the ifb's queue 0, one cake_mq sub-queue fed by three CPUs
test('an Ethernet WAN’s ifb with RSS off (the RPS layout): a sub-queue per CPU', () => {
  const r = run({ uci: { 'milkflint.steering.rss': '0' }, ethIfb: true });
  assert.equal(r.rps['eth1/0'], 'e');
  assert.deepEqual(r.xps, xpsOf('ifb4eth1', PER_CPU));
});

test('an Ethernet WAN’s ifb with RSS: the kernel’s choice by ring (ring N, sub-queue N), as before', () => {
  const r = run({ ethIfb: true });
  assert.deepEqual(r.rss, ['-X eth1 weight 0 1 1 1']);
  assert.deepEqual(r.xps, xpsOf('ifb4eth1', KERNELS));
  // and cleared again when RSS comes back after the RPS layout
  assert.deepEqual(run({ ethIfb: true, uci: { 'milkflint.steering.rss': '1' } }).xps, xpsOf('ifb4eth1', KERNELS));
});

test('an Ethernet WAN’s ifb with steering off: the kernel’s choice', () => {
  assert.deepEqual(run({ ethIfb: true, uci: { 'milkflint.steering.rss': '0' }, arg: '0' }).xps, xpsOf('ifb4eth1', KERNELS));
});

test('an Ethernet WAN’s ifb in OpenWrt’s layout: a sub-queue per CPU once its RPS is set, none when off', () => {
  const on = run({ ethIfb: true, openwrtRps: true, uci: { 'milkflint.steering.layout': 'openwrt' }, arg: '1' });
  assert.equal(on.openwrt, '1');
  assert.deepEqual(on.xps, xpsOf('ifb4eth1', PER_CPU));
  const off = run({ ethIfb: true, openwrtRps: true, uci: { 'milkflint.steering.layout': 'openwrt' }, arg: '0' });
  assert.deepEqual(off.xps, xpsOf('ifb4eth1', KERNELS));
});

// a VLAN's own queue gets no RPS: the port under it does, where packets come in
test('a VLAN WAN’s ifb: a sub-queue per CPU when RPS spreads the port under it; the kernel’s choice with RSS', () => {
  const vlan = { vlans: { 'eth1.10': 'eth1' }, vlanIfb: 'eth1.10' };
  const rps = run({ ...vlan, uci: { 'milkflint.steering.rss': '0' } });
  assert.equal(rps.rps['eth1/0'], 'e');
  assert.deepEqual(rps.xps, xpsOf('ifb4eth1.10', PER_CPU));
  assert.deepEqual(run(vlan).xps, xpsOf('ifb4eth1.10', KERNELS));
  assert.deepEqual(run({ ...vlan, uci: { 'milkflint.steering.rss': '0' }, arg: '0' }).xps, xpsOf('ifb4eth1.10', KERNELS));
});

test('a device without RPS (WireGuard’s): its ifb keeps the kernel’s choice in every layout', () => {
  for (const setup of [{}, { uci: { 'milkflint.steering.rss': '0' } }, { uci: PPPOE }]) {
    const r = run({ ...setup, wgIfb: true });
    assert.deepEqual(r.xps, xpsOf('ifb4wg0', KERNELS));
  }
});

test('a PPPoE WAN with RSS turned off: the RPS layout', () => {
  assertRpsLayout(run({ uci: { ...PPPOE, 'milkflint.steering.rss': '0' } }));
});

test('a PPPoE WAN, steering off: no RPS', () => {
  assert.deepEqual(run({ uci: PPPOE, arg: '0' }).rps, NO_RPS);
});

// OpenWrt's script knows the Ethernet's NAPI by its threads: without them it puts
// the ports' packets on CPU0, and Wi-Fi on CPUs 1 and 2
test('OpenWrt’s layout: handed over, one ring, the Ethernet’s interrupts on the CPU it leaves free', () => {
  const r = run({ uci: { ...OPENWRT, ...queue('wan') }, arg: '1' });
  assert.equal(r.openwrt, '1');
  assert.deepEqual(r.rss, [RING0]);
  assert.deepEqual(r.affinity, irqs(['8', '8', '8', '8'], '8'));
  assert.deepEqual(r.mask, {}, 'nothing of ours moved');
  assert.deepEqual(run({ uci: { ...OPENWRT, 'network.@globals[0].steering_flows': '128' }, arg: '2' }).openwrt, '-l 128 2');
});

test('OpenWrt’s layout, off: every interrupt on any CPU', () => {
  const r = run({ uci: OPENWRT, arg: '0' });
  assert.equal(r.openwrt, '0');
  assert.deepEqual(r.affinity, ANY_CPU);
});
