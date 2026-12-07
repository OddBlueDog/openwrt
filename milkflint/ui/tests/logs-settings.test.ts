// The Logs page's settings as uci changes: the memory error checker
// (KFENCE) is written with the rest, and leaves dnsmasq alone; what's kept
// after a restart, nlbwmon's database folder only when its switch changes.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { type LogSettings, logSettingsChanges, onStorage } from '../src/features/logs/api.ts';

const before: LogSettings = {
  persist: false,
  keepNetquality: false,
  keepUsage: false,
  keepSeen: false,
  size: '3',
  wifi: true,
  interval: '10',
  channel: true,
  mu: true,
  rrm: true,
  net: true,
  radar: true,
  counters: false,
  snapshot: false,
  dns: false,
  kfence: false,
  dnsmasq: 'cfg01411c',
  nlbwmon: 'cfg01b4e8',
};

function logs(f: LogSettings): Record<string, string | string[]> | undefined {
  const c = logSettingsChanges(f, before).find((x) => x.op === 'set' && x.config === 'milkflint' && x.section === 'logs');
  return c?.op === 'set' ? c.values : undefined;
}

test('the checker is off as the defaults have it', () => {
  assert.equal(logs(before)?.['kfence'], '0');
});

test('turning the checker on writes it, and only milkflint changes', () => {
  const f = { ...before, kfence: true };
  assert.equal(logs(f)?.['kfence'], '1');
  assert.deepEqual(
    logSettingsChanges(f, before).map((c) => c.config),
    ['milkflint'],
  );
});

test('nothing is kept after a restart as the defaults have it, and nlbwmon is left alone', () => {
  assert.equal(logs(before)?.['persist_netquality'], '0');
  assert.equal(logs(before)?.['persist_seen'], '0');
  assert.deepEqual(
    logSettingsChanges({ ...before, keepNetquality: true, keepSeen: true }, before).map((c) => c.config),
    ['milkflint'],
  );
});

test('Data usage kept moves nlbwmon’s database to the storage, and back', () => {
  const on = logSettingsChanges({ ...before, keepUsage: true }, before).find((c) => c.config === 'nlbwmon');
  assert.deepEqual(on, { op: 'set', config: 'nlbwmon', section: 'cfg01b4e8', values: { database_directory: '/etc/nlbwmon' } });
  const kept = { ...before, keepUsage: true };
  const off = logSettingsChanges(before, kept).find((c) => c.config === 'nlbwmon');
  assert.deepEqual(off, {
    op: 'set',
    config: 'nlbwmon',
    section: 'cfg01b4e8',
    values: { database_directory: '/var/lib/nlbwmon' },
  });
  // without nlbwmon there's nothing to write
  assert.deepEqual(
    logSettingsChanges({ ...before, keepUsage: true, nlbwmon: undefined }, { ...before, nlbwmon: undefined }).map(
      (c) => c.config,
    ),
    ['milkflint'],
  );
});

test('RAM is /tmp and /var', () => {
  for (const d of ['/tmp', '/tmp/x', '/var/lib/nlbwmon', '/var']) assert.equal(onStorage(d), false, d);
  for (const d of ['/etc/nlbwmon', '/mnt/usb/nlbwmon', '/variable']) assert.equal(onStorage(d), true, d);
});
