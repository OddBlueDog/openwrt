import { tx } from '@/i18n/core';
// Home's VPN widget: how each client tunnel is doing, in a word.
import { isConnected, type WgStatus } from '@/lib/api/wireguard';
import type { VpnTunnel } from './reads';

/** idle: on, but no device goes through it (a tunnel higher up takes them all, or an access point) */
export type TunnelState = 'up' | 'down' | 'connecting' | 'idle' | 'off';

export const STATE_WORD: Record<TunnelState, string> = {
  get up(): string {
    return tx('dashboard', 'state.connected');
  },
  get down(): string {
    return tx('dashboard', 'responsiveness.notAnswering');
  },
  get connecting(): string {
    return tx('dashboard', 'vpnCards.connecting');
  },
  get idle(): string {
    return tx('dashboard', 'vpnState.noDevices');
  },
  get off(): string {
    return tx('dashboard', 'state.off');
  },
};

export const STATE_TONE = { up: 'success', down: 'warning', connecting: 'info', idle: 'off', off: 'off' } as const;

/** A tunnel's state: the watcher's word, or a WireGuard peer's last answer before the watcher has one. */
export function stateOf(status: WgStatus | undefined, t: Pick<VpnTunnel, 'name'>): TunnelState {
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
  if (tunnels === 0) return tx('dashboard', 'vpn.intro');
  if (shown === 0)
    return tx('dashboard', 'vpnState.offYourDevicesGoOutDirectly', {
      value: tunnels === 1 ? tx('dashboard', 'vpnState.itsTunnelIs') : tx('dashboard', 'vpnState.everyTunnelIs'),
    });
  return tx('dashboard', 'vpnState.yourDevicesGoOutDirectly', {
    value:
      shown === 1 ? tx('dashboard', 'vpnState.aTunnelIsOnButNoDevice') : tx('dashboard', 'vpnState.tunnelsAreOnButNoDeviceGoes'),
  });
}
