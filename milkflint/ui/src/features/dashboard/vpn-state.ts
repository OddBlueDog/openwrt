// Home's VPN widget: how each client tunnel is doing, in a word.
import { isConnected, type WgStatus } from '@/lib/api/wireguard';
import type { VpnTunnel } from './reads';

/** idle: on, but no device goes through it (a tunnel higher up takes them all, or an access point) */
export type TunnelState = 'up' | 'down' | 'connecting' | 'idle' | 'off';

export const STATE_WORD: Record<TunnelState, string> = {
  up: 'Connected',
  down: 'Not answering',
  connecting: 'Connecting',
  idle: 'No devices',
  off: 'Off',
};

export const STATE_TONE = { up: 'success', down: 'warning', connecting: 'info', idle: 'off', off: 'off' } as const;

/** A tunnel's state: the watcher's word, or a WireGuard peer's last answer before the watcher has one. */
export function stateOf(status: WgStatus | undefined, t: VpnTunnel): TunnelState {
  const s = status?.tunnels[t.name];
  if (s !== undefined) {
    if (!s.on) return 'off';
    if (!s.wanted) return 'idle';
    if (s.state === null) return 'connecting';
    return s.state.up ? 'up' : 'down';
  }
  // an older router's status: only wg_out has a watcher, and the interface says the rest
  const peer = status?.interfaces.find((i) => i.name === t.name)?.peers[0];
  if (peer === undefined) return 'off';
  return isConnected(peer, status?.now ?? 0) ? 'up' : 'down';
}

/** The tunnels the widget lists (those on), and those of them that carry devices. */
export function widgetRows<T extends { state: TunnelState }>(rows: readonly T[]): { shown: T[]; active: T[] } {
  const shown = rows.filter((r) => r.state !== 'off');
  return { shown, active: shown.filter((r) => r.state !== 'idle') };
}

/** The widget's note when no tunnel carries a device. */
export function quietNote(tunnels: number, shown: number): string {
  if (tunnels === 0) return 'Sends your devices’ traffic through a VPN provider’s server.';
  if (shown === 0) return `${tunnels === 1 ? 'Its tunnel is' : 'Every tunnel is'} off: your devices go out directly.`;
  return `${shown === 1 ? 'A tunnel is on, but no device goes through it' : 'Tunnels are on, but no device goes through them'}: your devices go out directly.`;
}
