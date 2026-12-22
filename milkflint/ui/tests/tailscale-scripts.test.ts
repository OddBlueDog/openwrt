// Tailscale's init script and first-boot step, run for real with pretend
// uci, ubus and services: OpenWrt's own tailscale service follows the page's
// switch, one that runs isn't started over, and a Tailscale set up by hand
// before the page existed is left alone.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const file = (name: string): string =>
  readFileSync(
    fileURLToPath(new URL(`../../../package/milkflint/milkflint-ui/files/features/tailscale/${name}`, import.meta.url)),
    'utf8',
  );

interface Router {
  /** uci options, by config.section.option */
  uci?: Record<string, string>;
  /** the port tailscaled runs with; undefined: it doesn't run */
  running?: string;
  /** started at boot */
  enabled?: boolean;
  /** Tailscale has run: its state file has something in it, in its usual place or another its config names */
  state?: 'usual' | 'elsewhere';
  /** Tailscale isn't in the image */
  missing?: boolean;
}

/** What a script called, in order: "tailscale start", "keeper tidy", "instance", "uci set …". */
function run(router: Router, script: (paths: { daemon: string; lib: string; root: string }) => string): string[] {
  const root = mkdtempSync(join(tmpdir(), 'tailscale-'));
  try {
    const log = join(root, 'log');
    const bin = join(root, 'bin');
    mkdirSync(bin);
    const put = (path: string, body: string): string => {
      writeFileSync(path, `#!/bin/sh\n${body}\n`);
      chmodSync(path, 0o755);
      return path;
    };
    const daemon = join(root, 'tailscale');
    if (router.missing !== true)
      put(
        daemon,
        `case "$1" in
running) exit ${router.running === undefined ? '1' : '0'} ;;
enabled) exit ${router.enabled === true ? '0' : '1'} ;;
esac
echo "tailscale $1" >> ${log}`,
      );
    put(join(root, 'tailscale-keeper'), `echo "keeper $1" >> ${log}`);
    put(join(root, 'milkflint-tailscale'), `echo "milkflint-tailscale $1" >> ${log}`);
    const elsewhere = router.state === 'elsewhere' ? join(root, 'elsewhere.state') : undefined;
    const uci = { ...router.uci, ...(elsewhere === undefined ? {} : { 'tailscale.settings.state_file': elsewhere }) };
    const answers = Object.entries(uci).map(([k, v]) => `${k}) echo '${v}'; exit 0 ;;`);
    put(
      join(bin, 'uci'),
      `[ "$1" = -q ] && shift
if [ "$1" = get ]; then case "$2" in ${answers.join(' ')} esac; exit 1; fi
echo "uci $*" >> ${log}`,
    );
    put(join(bin, 'ubus'), 'echo "{}"');
    put(join(bin, 'jsonfilter'), `cat > /dev/null; echo '${router.running ?? ''}'`);
    if (router.state !== undefined) writeFileSync(elsewhere ?? join(root, 'tailscaled.state'), '{}');
    writeFileSync(join(root, 'run.sh'), script({ daemon, lib: root, root }));
    execFileSync('/bin/sh', [join(root, 'run.sh')], { env: { PATH: `${bin}:/usr/bin:/bin` }, stdio: ['ignore', 'pipe', 'pipe'] });
    return existsSync(log) ? readFileSync(log, 'utf8').trim().split('\n') : [];
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

/** The init script's start, with procd's functions noting an instance. */
const start = (router: Router): string[] =>
  run(
    router,
    ({ daemon, lib, root }) => `${file('init')
      .replace('LIB=/usr/libexec/milkflint', `LIB=${lib}`)
      .replace('DAEMON=/etc/init.d/tailscale', `DAEMON=${daemon}`)}
procd_open_instance() { echo "instance $1" >> ${join(root, 'log')}; }
procd_set_param() { :; }
procd_close_instance() { :; }
start_service`,
  );

/** The first-boot step. */
const firstBoot = (router: Router): string[] =>
  run(router, ({ daemon, root }) =>
    file('uci-defaults')
      .replaceAll('/etc/init.d/tailscale', daemon)
      .replaceAll('/etc/init.d/milkflint-tailscale', join(root, 'milkflint-tailscale'))
      .replaceAll('/etc/tailscale/tailscaled.state', join(root, 'tailscaled.state')),
  );

const ON = { 'milkflint.tailscale.enabled': '1', 'tailscale.settings.port': '41641' };
const OFF = { 'milkflint.tailscale.enabled': '0' };

test('turned on: Tailscale starts, at boot too, with the keeper beside it', () => {
  assert.deepEqual(start({ uci: ON }), ['tailscale enable', 'tailscale start', 'instance keeper']);
});

test('a save while it runs leaves it running; another port restarts it', () => {
  assert.deepEqual(start({ uci: ON, running: '41641', enabled: true }), ['instance keeper']);
  assert.deepEqual(start({ uci: { ...ON, 'tailscale.settings.port': '41700' }, running: '41641', enabled: true }), [
    'tailscale restart',
    'instance keeper',
  ]);
  // no port in its config is OpenWrt's default
  assert.deepEqual(start({ uci: { 'milkflint.tailscale.enabled': '1' }, running: '41641', enabled: true }), ['instance keeper']);
});

test('turned off, or an access point: stopped, not started at boot, and dnsmasq tidied', () => {
  const off = ['tailscale disable', 'tailscale stop', 'keeper tidy'];
  assert.deepEqual(start({ uci: OFF, running: '41641', enabled: true }), off);
  assert.deepEqual(start({ uci: { ...ON, 'milkflint.mode.mode': 'ap' }, running: '41641', enabled: true }), off);
  // off already, at boot
  assert.deepEqual(start({ uci: OFF }), ['keeper tidy']);
});

test('turned off while it keeps failing: procd doesn’t start it once more', () => {
  assert.deepEqual(start({ uci: OFF, enabled: true }), ['tailscale disable', 'tailscale stop', 'keeper tidy']);
});

test('set up by hand and never on the page: left as it is', () => {
  assert.deepEqual(start({ running: '41641', enabled: true }), []);
});

test('nothing without Tailscale in the image', () => {
  assert.deepEqual(start({ uci: ON, missing: true }), []);
  assert.deepEqual(firstBoot({ missing: true }), []);
});

test('a new router: OpenWrt’s own service not started at boot, and nothing said for the page', () => {
  // said to be off, it would be turned off again when someone sets it up by hand
  assert.deepEqual(firstBoot({}), ['milkflint-tailscale enable', 'tailscale disable']);
});

test('an upgrade keeps what the page last said', () => {
  assert.deepEqual(firstBoot({ uci: ON, state: 'usual' }), ['milkflint-tailscale enable']);
  assert.deepEqual(firstBoot({ uci: OFF, state: 'usual' }), ['milkflint-tailscale enable', 'tailscale disable']);
});

test('set up by hand: left running, wherever it keeps its state', () => {
  assert.deepEqual(firstBoot({ state: 'usual' }), ['milkflint-tailscale enable']);
  assert.deepEqual(firstBoot({ state: 'elsewhere' }), ['milkflint-tailscale enable']);
  // its usual place says nothing when it has another
  assert.deepEqual(firstBoot({ state: 'usual', uci: { 'tailscale.settings.state_file': '/nowhere' } }), [
    'milkflint-tailscale enable',
    'tailscale disable',
  ]);
});
