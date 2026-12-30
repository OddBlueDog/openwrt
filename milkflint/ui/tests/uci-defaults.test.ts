// The Smart Queue part of the package's first-boot script (uci-defaults.sh):
// what a new install's queues get, and what an upgrade changes once. The
// script's own text runs here, from the threshold functions to the last of
// the sqm defaults, with a uci of shell functions over one file of
// config.section.option=value lines.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, test } from 'node:test';
import { takesWhole } from '../src/features/sqm/gso.ts';
import { usesMultiQueue } from '../src/features/sqm/multi-queue.ts';
import { priorityOf } from '../src/lib/steering-priority.ts';

const script = readFileSync(new URL('../../../package/milkflint/milkflint-ui/files/uci-defaults.sh', import.meta.url), 'utf8');
const root = mkdtempSync(join(tmpdir(), 'uci-defaults-'));
after(() => {
  rmSync(root, { recursive: true, force: true });
});

/** the script from one line up to another, both found once */
function part(from: string, to: string): string {
  const a = script.indexOf(from);
  const b = script.indexOf(to);
  assert.ok(a >= 0 && b > a, `${from} ... ${to}`);
  assert.equal(script.indexOf(from, a + 1), -1, from);
  return script.slice(a, b);
}
const FIRST = "# Automatic multi-queue's threshold for queue $1's line";
const sqmPart = part(FIRST, '# 5 GHz Wi-Fi: under a big download');

// uci, as far as this part of the script uses it. Sections are lines without
// an option (sqm.wan=queue); batch reads its commands from stdin.
const UCI = `
uci_line() {
	local want="$1" line
	while IFS= read -r line; do
		[ "\${line%%=*}" = "$want" ] && { echo "\${line#*=}"; return 0; }
	done < "$STATE"
	return 1
}
uci_drop() {
	local want="$1" line found=1
	while IFS= read -r line; do
		if [ "\${line%%=*}" = "$want" ]; then found=0; else echo "$line"; fi
	done < "$STATE" > "$STATE.new"
	cat "$STATE.new" > "$STATE"
	return $found
}
uci() {
	local cmd line key value
	[ "$1" = -q ] && shift
	cmd=$1
	[ $# -eq 0 ] || shift
	case "$cmd" in
	get) uci_line "$1" ;;
	show)
		while IFS= read -r line; do
			case "$line" in "$1".*) echo "$line" ;; esac
		done < "$STATE"
		;;
	set)
		key=\${1%%=*} value=\${1#*=}
		# an option needs its section
		case "$key" in *.*.*) uci_line "\${key%.*}" > /dev/null || { echo "no section: $1" >> "$STATE.errors"; return 1; } ;; esac
		uci_drop "$key"
		echo "$key=$value" >> "$STATE"
		;;
	delete) uci_drop "$1" ;;
	commit) echo "$1" >> "$STATE.commits" ;;
	batch)
		while read -r cmd line; do
			key=\${line%%=*} value=\${line#*=}
			value=\${value#\\'} value=\${value%\\'}
			case "$cmd" in
			'') ;;
			set) uci set "$key=$value" ;;
			delete) uci delete "$key" ;;
			commit) uci commit "$line" ;;
			*) echo "batch: $cmd" >> "$STATE.errors" ;;
			esac
		done
		;;
	*) echo "uci $cmd" >> "$STATE.errors"; return 1 ;;
	esac
}
`;

type Options = Record<string, string>;
interface Router {
  /** sqm's queues */
  queues: Record<string, Options>;
  /** milkflint's sections; none: a new install */
  milkflint?: Record<string, Options>;
  proto?: string;
}

let runs = 0;
/** the router after the script, run once per entry of `between` more, each after its uci commands */
function boot(router: Router, between: string[] = []) {
  const state = join(root, `state-${runs++}`);
  const lines = [`network.wan=interface`, `network.wan.proto=${router.proto ?? 'dhcp'}`];
  const add = (config: string, type: string | undefined, sections: Record<string, Options>): void => {
    for (const [name, options] of Object.entries(sections)) {
      lines.push(`${config}.${name}=${type ?? name}`);
      for (const [k, v] of Object.entries(options)) lines.push(`${config}.${name}.${k}=${v}`);
    }
  };
  add('sqm', 'queue', router.queues);
  add('milkflint', undefined, router.milkflint ?? {});
  writeFileSync(state, `${lines.join('\n')}\n`);
  // as the script has it: ping_off is the oldest mark (and set before this part)
  const once = `
fresh=
[ -n "$(uci -q get milkflint.defaults.ping_off)" ] || fresh=1
[ -z "$fresh" ] || { uci set milkflint.defaults=defaults; uci set milkflint.defaults.ping_off=1; }
${sqmPart}`;
  execFileSync('sh', ['-c', [UCI, once, ...between.flatMap((change) => [change, once])].join('\n')], {
    env: { PATH: '/usr/bin:/bin', STATE: state },
    stdio: ['ignore', 'pipe', 'inherit'],
  });
  const read = (path: string): string => {
    try {
      return readFileSync(path, 'utf8');
    } catch {
      return '';
    }
  };
  assert.equal(read(`${state}.errors`), '');
  const saved = new Map(
    read(state)
      .trim()
      .split('\n')
      .map((l) => [l.slice(0, l.indexOf('=')), l.slice(l.indexOf('=') + 1)] as const),
  );
  return {
    get: (key: string): string | undefined => saved.get(key),
    queue: (name: string) => ({ opts: saved.get(`sqm.${name}.iqdisc_opts`), mq: saved.get(`sqm.${name}.use_mq`) }),
    commits: read(`${state}.commits`).trim().split('\n'),
  };
}

const RECIPE = 'nat dual-dsthost ingress';
/** an upgrade from the release before: everything up to it has run */
const before = (more: Record<string, Options> = {}): Record<string, Options> => ({
  ...more,
  defaults: {
    ping_off: '1',
    cake_mq: '1',
    cake_mq_egress: '1',
    cake_mq_auto: '1',
    cake_mq_eth_1g: '1',
    sqm_gso: '1',
    rwnd_auto: '1',
    guest_nonat: '1',
    sqm_link: '1',
    sqm_fair: '1',
  },
});
const line = (mbit: number, options: Options = {}): Options => ({
  enabled: '1',
  interface: 'eth1',
  download: String(mbit * 1000),
  upload: '50000',
  iqdisc_opts: mbit >= 500 ? `${RECIPE} no-split-gso` : RECIPE,
  eqdisc_opts: 'nat dual-srchost ack-filter',
  use_mq: mbit >= 1000 ? '1' : '0',
  ...options,
});
/** what an upgrade makes of one internet queue */
const upgraded = (queue: Options, milk: Record<string, Options> = {}, proto = 'dhcp') =>
  boot({ queues: { wan: queue }, milkflint: before(milk), proto }).queue('wan');

test('a new install and the web interface agree on both thresholds, for each kind of line', () => {
  for (const [proto, device] of [
    ['dhcp', 'eth1'],
    ['pppoe', 'eth1'],
    ['pppoe', 'pppoe-wan'],
    ['static', 'pppoe-isp'],
    ['', 'eth1.10'],
  ] as const) {
    const pppoe = proto === 'pppoe' || device.startsWith('pppoe-');
    const speeds = [100, 499, 500, 599, 600, 999, 1000, 2500].map((m) => m * 1000);
    const r = boot({
      queues: Object.fromEntries(
        speeds.map((kbit) => [
          `q${kbit}`,
          { enabled: '0', interface: device, download: String(kbit), upload: '50000', use_mq: '1' },
        ]),
      ),
      proto,
    });
    for (const kbit of speeds) {
      const { opts, mq } = r.queue(`q${kbit}`);
      const what = `${proto} ${device} ${kbit}`;
      // with no priority set, as the web interface reads it
      assert.equal(opts?.split(' ').includes('no-split-gso'), takesWhole(kbit, 'auto', priorityOf(undefined)), what);
      assert.equal(mq === '1', usesMultiQueue(kbit, 'auto', pppoe, priorityOf(undefined)), what);
    }
  }
});

test('a new install: a queue as sqm ships it gets the fair share without ingress mode', () => {
  const r = boot({
    queues: { eth1: { enabled: '0', interface: 'eth1', download: '85000', upload: '10000', linklayer: 'none' } },
  });
  // no use_mq is one CAKE
  assert.deepEqual(r.queue('eth1'), { opts: 'nat dual-dsthost', mq: undefined });
  assert.equal(r.get('sqm.eth1.eqdisc_opts'), 'nat dual-srchost ack-filter');
  assert.equal(r.get('sqm.eth1.qdisc_really_really_advanced'), '1');
  assert.equal(r.get('milkflint.defaults.wired_defaults_v1'), '1');
  assert.equal(r.get('milkflint.steering.priority'), undefined, 'Wi-Fi first is what unset means');
});

test('a new install goes by the speed: GRO whole from 500 Mbit/s, more than one CPU from 1 Gbit/s', () => {
  for (const [mbit, opts, mq] of [
    [499, 'nat dual-dsthost', '0'],
    [500, 'no-split-gso nat dual-dsthost', '0'],
    [999, 'no-split-gso nat dual-dsthost', '0'],
    [1000, 'no-split-gso nat dual-dsthost', '1'],
  ] as const) {
    const wan = { enabled: '0', interface: 'eth1', download: String(mbit * 1000), upload: '50000', use_mq: '1' };
    assert.deepEqual(boot({ queues: { wan } }).queue('wan'), { opts, mq }, `${mbit}`);
  }
});

test("a new install over a sqm config of its owner's: a queue that's on keeps its options", () => {
  const own = { enabled: '1', interface: 'eth1', download: '400000', upload: '50000' };
  for (const opts of [RECIPE, `${RECIPE} no-split-gso`, 'no-split-gso', 'besteffort ingress'])
    assert.equal(boot({ queues: { wan: { ...own, iqdisc_opts: opts } } }).queue('wan').opts, opts);
});

test('an upgrade: the fair share loses ingress mode at every speed, and nothing else changes', () => {
  for (const mbit of [80, 499, 500, 600, 999, 1000, 2300])
    for (const [proto, device] of [
      ['dhcp', 'eth1'],
      ['pppoe', 'pppoe-wan'],
      ['pppoe', 'eth1'],
    ] as const)
      for (const use_mq of ['0', '1']) {
        const queue = line(mbit, { interface: device, use_mq });
        assert.deepEqual(
          upgraded(queue, {}, proto),
          { opts: mbit >= 500 ? 'nat dual-dsthost no-split-gso' : 'nat dual-dsthost', mq: use_mq },
          `${mbit} Mbit/s, ${device}, use_mq ${use_mq}`,
        );
      }
});

test("an upgrade leaves the rest of the queue, and Performance Tuning's and Smart Queue's choices", () => {
  const wan = line(700, { squash_dscp: '1', linklayer: 'ethernet', overhead: '44' });
  const milkflint = before({ gro: { whole: '1' }, cake: { multi_queue: '0', rwnd_clamp: 'auto' }, steering: { rss: '1' } });
  const r = boot({ queues: { wan }, milkflint });
  for (const [option, value] of Object.entries({ ...wan, iqdisc_opts: 'nat dual-dsthost no-split-gso' }))
    assert.equal(r.get(`sqm.wan.${option}`), value, option);
  for (const [section, options] of Object.entries(milkflint))
    for (const [option, value] of Object.entries(options)) assert.equal(r.get(`milkflint.${section}.${option}`), value, option);
  assert.equal(r.get('milkflint.steering.priority'), undefined);
});

test('ingress mode goes from the recipe only, whatever else MilkFlint wrote beside it', () => {
  const now = (opts: string, mbit = 100): string | undefined => upgraded(line(mbit, { iqdisc_opts: opts })).opts;
  for (const [was, is] of [
    [RECIPE, 'nat dual-dsthost'],
    [`rtt 50ms ${RECIPE}`, 'rtt 50ms nat dual-dsthost'],
    [`${RECIPE} rtt 200ms`, 'nat dual-dsthost rtt 200ms'],
    [`ptm ${RECIPE}`, 'ptm nat dual-dsthost'],
    [`${RECIPE} split-gso`, 'nat dual-dsthost split-gso'],
    [`${RECIPE} diffserv4 wash`, 'nat dual-dsthost diffserv4 wash'],
    [`ptm rtt 50ms ${RECIPE} diffserv4 wash`, 'ptm rtt 50ms nat dual-dsthost diffserv4 wash'],
  ] as const)
    assert.equal(now(was), is, was);
  // set up by hand: another order, more or fewer words
  for (const own of [
    'ingress',
    'ingress nat dual-dsthost',
    'nat dual-dsthost',
    `${RECIPE} besteffort`,
    `${RECIPE} memlimit 32mb`,
    `docsis ${RECIPE}`,
    `${RECIPE} diffserv3`,
    'nat triple-isolate ingress',
    'nonat dual-dsthost ingress',
    // "rtt" takes the next word, whatever it is
    'rtt nat dual-dsthost ingress',
  ])
    assert.equal(now(own), own);
});

test('a queue without options, or without a speed, is no trouble', () => {
  const bare = line(700);
  Reflect.deleteProperty(bare, 'iqdisc_opts');
  assert.deepEqual(upgraded(bare), { opts: undefined, mq: '0' });
  for (const download of ['0', '', 'auto', '-5'])
    assert.equal(upgraded({ ...line(100), download }).opts, 'nat dual-dsthost', download);
});

test("only the internet's queues change, every one of them, on or off", () => {
  const others = Object.fromEntries(
    ['br-guest', 'br-guest2', 'br-net3', 'wg_out', 'ovpn_out'].map((dev, i) => [`other${i}`, line(700, { interface: dev })]),
  );
  const r = boot({
    queues: { ...others, wan: line(700), off: line(700, { enabled: '0' }), vlan: line(700, { interface: 'eth1.10' }) },
    milkflint: before(),
  });
  for (const name of Object.keys(others)) assert.deepEqual(r.queue(name), { opts: `${RECIPE} no-split-gso`, mq: '0' }, name);
  for (const name of ['wan', 'off', 'vlan'])
    assert.deepEqual(r.queue(name), { opts: 'nat dual-dsthost no-split-gso', mq: '0' }, name);
});

test('the retired switches go, whatever they were set to, and nothing beside them', () => {
  const milkflint = before({
    steering: { layout: 'balanced', rss: '0', wifi_all: '1', rings_rt: '1', lan_rps: '0', dsa_gro: '1', defer_udp: '1' },
    cake: { ifb_direct: '0', rtt_track: '1', dscp_restore: '1' },
  });
  const r = boot({ queues: {}, milkflint });
  for (const gone of ['steering.wifi_all', 'steering.rings_rt', 'steering.lan_rps', 'steering.dsa_gro', 'cake.ifb_direct'])
    assert.equal(r.get(`milkflint.${gone}`), undefined, gone);
  for (const [key, value] of [
    ['steering.layout', 'balanced'],
    ['steering.rss', '0'],
    ['steering.defer_udp', '1'],
    ['cake.rtt_track', '1'],
    ['cake.dscp_restore', '1'],
  ] as const)
    assert.equal(r.get(`milkflint.${key}`), value, key);
  assert.ok(r.commits.includes('milkflint') && r.commits.includes('sqm'));
});

test('an upgrade without any of it to change runs clean, and is marked', () => {
  const r = boot({ queues: {}, milkflint: before() });
  assert.equal(r.get('milkflint.defaults.wired_defaults_v1'), '1');
});

test('once: what is chosen after it stays over the next upgrades', () => {
  const chosen = `
uci set milkflint.cake=cake
uci set milkflint.cake.ifb_direct=0
uci set milkflint.cake.wake_slack=300
uci set "sqm.wan.iqdisc_opts=${RECIPE} no-split-gso"`;
  const r = boot({ queues: { wan: line(700) }, milkflint: before() }, [chosen, '']);
  assert.deepEqual(r.queue('wan'), { opts: `${RECIPE} no-split-gso`, mq: '0' });
  assert.equal(r.get('milkflint.cake.ifb_direct'), '0');
  assert.equal(r.get('milkflint.cake.wake_slack'), '300');
});

test('a new install that sets a line up later keeps it over the next upgrade', () => {
  const setUp = `
uci set sqm.wan=queue
uci set sqm.wan.interface=eth1
uci set sqm.wan.download=700000
uci set "sqm.wan.iqdisc_opts=${RECIPE}"
uci set sqm.wan.use_mq=0`;
  assert.deepEqual(boot({ queues: {} }, [setUp]).queue('wan'), { opts: RECIPE, mq: '0' });
});

test('an upgrade from before multi-queue went with the line: its threshold of today', () => {
  const older = { ...before()['defaults'] };
  Reflect.deleteProperty(older, 'cake_mq_eth_1g');
  const old = (mbit: number, proto = 'dhcp') =>
    boot({
      queues: { wan: line(mbit, { use_mq: '1' }), guest: line(550, { interface: 'br-guest', use_mq: '1' }) },
      milkflint: { defaults: older },
      proto,
    });
  assert.equal(old(700).queue('wan').mq, '0');
  assert.equal(old(1200).queue('wan').mq, '1');
  assert.equal(old(700, 'pppoe').queue('wan').mq, '1');
  assert.equal(old(700).queue('guest').mq, '1');
});

test('an upgrade from before any of these defaults ends up as a new install does', () => {
  const r = boot({
    queues: { wan: line(850, { enabled: '0', iqdisc_opts: '', eqdisc_opts: '', use_mq: '1' }) },
    milkflint: { defaults: { ping_off: '1' } },
  });
  assert.deepEqual(r.queue('wan'), { opts: 'no-split-gso nat dual-dsthost', mq: '0' });
  assert.equal(r.get('milkflint.cake.multi_queue'), undefined);
});
