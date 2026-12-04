// Home's VPN widget: a tunnel's state in a word, and what the widget says
// when no tunnel carries a device.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { quietNote, stateOf, widgetRows } from '../src/features/dashboard/vpn-state.ts';
import type { VpnTunnel } from '../src/features/dashboard/reads.ts';
import type { WgStatus } from '../src/lib/api/wireguard.ts';

const NOW = 1_800_000_000;
const tunnel = (name: string): VpnTunnel => ({ name, kind: 'wireguard', label: name, server: undefined });
type Entry = WgStatus['tunnels'][string];
const entry = (over: Partial<Entry>): Entry => ({
  kind: 'wireguard',
  slot: 1,
  on: true,
  wanted: true,
  killswitch: true,
  state: null,
  forwarder: false,
  ...over,
});
const status = (tunnels: Record<string, Entry>): WgStatus => ({
  installed: true,
  now: NOW,
  interfaces: [],
  tunnel: null,
  tunnels,
});

test('a tunnel’s state: off, on with no device, connecting, then the watcher’s word', () => {
  const of = (e: Partial<Entry>) => stateOf(status({ wg_out: entry(e) }), tunnel('wg_out'));
  assert.equal(of({ on: false, wanted: false }), 'off');
  // a tunnel higher up takes all its devices, or an access point
  assert.equal(of({ wanted: false }), 'idle');
  assert.equal(of({}), 'connecting');
  assert.equal(of({ state: { up: true, since: NOW, reason: null, dns_ok: true } }), 'up');
  assert.equal(of({ state: { up: false, since: NOW, reason: 'no-answer', dns_ok: null } }), 'down');
});

test('the widget lists the tunnels that are on, and counts those that carry devices', () => {
  const rows = [
    { name: 'a', state: 'up' as const },
    { name: 'b', state: 'idle' as const },
    { name: 'c', state: 'off' as const },
  ];
  const { shown, active } = widgetRows(rows);
  assert.deepEqual(
    shown.map((r) => r.name),
    ['a', 'b'],
  );
  assert.deepEqual(
    active.map((r) => r.name),
    ['a'],
  );
});

test('with no tunnel carrying a device, the widget says whether they are off or on and unused', () => {
  assert.equal(quietNote(0, 0), 'Sends your devices’ traffic through a VPN provider’s server.');
  assert.equal(quietNote(1, 0), 'Its tunnel is off: your devices go out directly.');
  assert.equal(quietNote(2, 0), 'Every tunnel is off: your devices go out directly.');
  assert.equal(quietNote(2, 1), 'A tunnel is on, but no device goes through it: your devices go out directly.');
  assert.equal(quietNote(2, 2), 'Tunnels are on, but no device goes through them: your devices go out directly.');
});
