// The USB connection's hotplug hooks, run for real with pretend sysfs and
// init scripts: usbmuxd runs only while an iPhone is plugged in, and the
// router's side hears of the devices that can carry the internet, no others.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

const feature = fileURLToPath(new URL('../../../package/milkflint/milkflint-ui/files/features/usb-internet', import.meta.url));
const hooks = join(feature, 'hotplug.d');

/** What the hook `subsystem` ran, for this event on a router with these USB devices. */
function hook(subsystem: string, env: Record<string, string>, devices: Record<string, [string, string]> = {}): string {
  const root = mkdtempSync(join(tmpdir(), 'usb-hotplug-'));
  try {
    const log = join(root, 'log');
    const program = (path: string): void => {
      mkdirSync(dirname(join(root, path)), { recursive: true });
      writeFileSync(join(root, path), `#!/bin/sh\necho "${path.split('/').pop() ?? ''} $*" >> ${log}\n`);
      chmodSync(join(root, path), 0o755);
    };
    program('etc/init.d/usbmuxd');
    program('usr/libexec/milkflint/usb-internet');
    for (const [name, [vendor, product]] of Object.entries(devices)) {
      const dir = join(root, 'sys/bus/usb/devices', name);
      mkdirSync(dir, { recursive: true });
      writeFileSync(join(dir, 'idVendor'), `${vendor}\n`);
      writeFileSync(join(dir, 'idProduct'), `${product}\n`);
    }
    if (env['DRIVER'] !== undefined) {
      const dir = join(root, 'sys', env['DEVPATH'] ?? '', 'device');
      mkdirSync(dir, { recursive: true });
      symlinkSync(`/sys/bus/usb/drivers/${env['DRIVER']}`, join(dir, 'driver'));
    }
    const script = readFileSync(join(hooks, subsystem, '20-milkflint-usb-internet'), 'utf8')
      .replaceAll('/sys/', `${root}/sys/`)
      .replaceAll('"/sys$', `"${root}/sys$`)
      .replaceAll('/etc/init.d/', `${root}/etc/init.d/`)
      .replaceAll('/usr/libexec/', `${root}/usr/libexec/`);
    // sourced, as hotplug-call does it; `wait` for what it left in the background
    writeFileSync(join(root, 'hook'), script);
    execFileSync('sh', ['-c', `. ${join(root, 'hook')}; wait`], { env: { PATH: process.env['PATH'] ?? '', ...env } });
    return existsSync(log) ? readFileSync(log, 'utf8') : '';
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

const iphone = { ACTION: 'add', DEVTYPE: 'usb_device', PRODUCT: '5ac/12a8/1203' };

test('usbmuxd starts with an iPhone and stops with the last one', () => {
  assert.equal(hook('usb', iphone), 'usbmuxd start\n');
  assert.equal(hook('usb', { ...iphone, ACTION: 'remove' }), 'usbmuxd stop\n');
  assert.equal(hook('usb', { ...iphone, ACTION: 'remove' }, { '1-1.2': ['05ac', '12a8'] }), '');
  // an Apple keyboard left in the hub isn't one
  assert.equal(hook('usb', { ...iphone, ACTION: 'remove' }, { '1-1.2': ['05ac', '024f'] }), 'usbmuxd stop\n');
});

test('usbmuxd is left alone by everything else', () => {
  assert.equal(hook('usb', { ...iphone, PRODUCT: '18d1/4ee4/440' }), '');
  assert.equal(hook('usb', { ...iphone, PRODUCT: '5ac/24f/100' }), '');
  assert.equal(hook('usb', { ...iphone, DEVTYPE: 'usb_interface' }), '');
});

test('a phone’s network device, or a modem’s control device, is reported', () => {
  const net = { ACTION: 'add', DEVPATH: '/devices/usb1/1-1/net/usb0' };
  for (const DRIVER of ['rndis_host', 'cdc_ether', 'cdc_ncm', 'ipheth'])
    assert.equal(hook('net', { ...net, DRIVER }), 'usb-internet attach\n', DRIVER);
  assert.equal(hook('net', { ...net, DRIVER: 'r8152' }), '');
  assert.equal(hook('net', { ...net, ACTION: 'remove', DRIVER: 'rndis_host' }), '');
  assert.equal(hook('usbmisc', { ACTION: 'add', DEVICENAME: 'cdc-wdm0' }), 'usb-internet attach\n');
  assert.equal(hook('usbmisc', { ACTION: 'add', DEVICENAME: 'lp0' }), '');
});

test('the first start after an update leaves usbmuxd running for an iPhone that’s plugged in', () => {
  // the drivers load before the first start's scripts run, so the hook above
  // can have started it already
  const root = mkdtempSync(join(tmpdir(), 'usb-first-start-'));
  try {
    const init = join(root, 'usbmuxd');
    const log = join(root, 'log');
    writeFileSync(init, `#!/bin/sh\n# respawn\necho "$*" >> ${log}\n`);
    chmodSync(init, 0o755);
    const script = readFileSync(join(feature, 'uci-defaults'), 'utf8').replaceAll('/etc/init.d/usbmuxd', init);
    execFileSync('sh', ['-c', script]);
    assert.equal(readFileSync(log, 'utf8'), 'disable\n');
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
