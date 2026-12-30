import { formatLocale } from '@/i18n/intl';
import { tx } from '@/i18n/core';
// How each tunnel is doing, in words, from the router's live state:
// WireGuard's own (the server's last answer, what went through it) and
// OpenVPN's (connected, connecting, or the latest thing that went wrong),
// with the VPN watcher's word on top (when the server stopped answering,
// whether the VPN's DNS answers). The page's answer, its list and a tunnel's
// sheet all say it the same way.
import { type OvpnStatus, problemText } from '@/lib/api/openvpn';
import { isConnected, type WgStatus } from '@/lib/api/wireguard';
import { formatDuration } from '@/lib/format';
import { activeDnsOf, labelOf, serverText, tunnelLine, type TunnelForm } from './model';

export type LiveTone = 'ok' | 'warn' | 'wait' | 'off';

export interface TunnelLive {
  tone: LiveTone;
  /** a word or two: Connected, No answer, Connecting, Off */
  word: string;
  /** a line on it: since when, what's wrong and what to check */
  text: string;
  /** what went through it since it came up, when the router says */
  traffic?: { down: number; up: number } | undefined;
  /** the watcher's word, when it adds to the line (the VPN's DNS not answering) */
  note?: string | undefined;
  /** an OpenVPN tunnel's MTU while it's connected, as the router set it */
  mtu?: number | undefined;
}

export const clockText = (epoch: number): string =>
  new Date(epoch * 1000).toLocaleTimeString(formatLocale(), { hour: '2-digit', minute: '2-digit' });

const OFF: TunnelLive = {
  tone: 'off',
  get word(): string {
    return tx('vpn-client', 'conn.off.badge');
  },
  get text(): string {
    return tx('vpn-client', 'live.itsDevicesGoOutDirectlyOrThrough');
  },
};

function wireguardLive(t: TunnelForm, wg: WgStatus | undefined): TunnelLive {
  const now = wg?.now ?? 0;
  const peer = wg?.interfaces.find((i) => i.name === t.name)?.peers[0];
  const watch = wg?.tunnels[t.name]?.state ?? (t.name === 'wg_out' ? (wg?.tunnel ?? null) : null);
  const line = tunnelLine(watch, t.killSwitch, clockText);
  if (peer === undefined)
    return {
      tone: 'warn',
      word: tx('vpn-client', 'conn.down.badge'),
      text: tx('vpn-client', 'live.theRouterCantBringItUpCheck'),
    };
  const traffic = { down: peer.rx_bytes, up: peer.tx_bytes };
  // the watcher's word goes before a handshake up to three minutes old
  if (watch?.up !== false && isConnected(peer, now))
    return {
      tone: 'ok',
      word: tx('vpn-client', 'conn.up.badge'),
      text: tx('vpn-client', 'live.lastAnswerFromAgo', {
        value: peer.endpoint ?? serverText(t),
        value2: formatDuration(now - peer.latest_handshake),
      }),
      traffic,
      note: line,
    };
  if (peer.latest_handshake === 0)
    return {
      tone: 'warn',
      word: tx('vpn-client', 'conn.silent.badge'),
      text: tx('vpn-client', 'live.noAnswerFromTheServerYetCheck'),
    };
  return {
    tone: 'warn',
    word: tx('vpn-client', 'conn.silent.badge'),
    text:
      line ??
      tx('vpn-client', 'live.noAnswerFromTheServerFor', {
        value: formatDuration(now - peer.latest_handshake),
        value2: t.killSwitch ? tx('vpn-client', 'conn.silent.textKill') : tx('vpn-client', 'conn.silent.text'),
      }),
    traffic,
  };
}

function openvpnLive(t: TunnelForm, wg: WgStatus | undefined, ovpn: OvpnStatus | undefined): TunnelLive {
  if (ovpn !== undefined && !ovpn.installed)
    return {
      tone: 'warn',
      word: tx('vpn-client', 'live.notInstalled'),
      text: tx('vpn-client', 'live.thisFirmwareHasNoOpenVPNUpgradeMilkFlint'),
    };
  const inst = ovpn?.instances[t.name];
  const now = ovpn?.now ?? wg?.now ?? 0;
  const watch = wg?.tunnels[t.name]?.state ?? null;
  const rx = inst?.rx ?? null;
  const sent = inst?.tx ?? null;
  const traffic = rx !== null && sent !== null ? { down: rx, up: sent } : undefined;
  const client = inst?.client ?? null;
  if (inst?.running === true && client?.up === true) {
    const since = client.since ?? watch?.since;
    // "Use VPN's DNS" with none entered and none from the server: the router's own DNS answers, outside the tunnel
    const noDns =
      t.useVpnDns && activeDnsOf(t).length === 0 && client.dns.length === 0
        ? tx('vpn-client', 'live.itsServerGaveNoDNSServersSo')
        : undefined;
    const line = tunnelLine(watch, t.killSwitch, clockText);
    const mtu = inst.mtu ?? undefined;
    // OpenVPN may not have noticed yet
    if (watch?.up === false && line !== undefined)
      return { tone: 'warn', word: tx('vpn-client', 'conn.silent.badge'), text: line, traffic, note: noDns, mtu };
    return {
      tone: 'ok',
      word: tx('vpn-client', 'conn.up.badge'),
      text:
        since === undefined
          ? tx('vpn-client', 'live.connected', { server: client.remote ?? serverText(t) })
          : tx('vpn-client', 'live.connectedFor', {
              server: client.remote ?? serverText(t),
              duration: formatDuration(Math.max(0, now - since)),
            }),
      traffic,
      note: noDns ?? line,
      mtu,
    };
  }
  const dropped = t.killSwitch
    ? tx('vpn-client', 'live.withTheKillSwitchOnItsDevices')
    : tx('vpn-client', 'live.itsDevicesGoOutDirectlyUntilIt');
  const problem = inst?.problem ?? null;
  if (problem !== null)
    return {
      tone: 'warn',
      word: tx('vpn-client', 'live.notConnected'),
      text: `${problemText(problem.code)} ${dropped}`,
      traffic,
    };
  if (inst?.running === true)
    return {
      tone: 'wait',
      word: tx('vpn-client', 'live.connecting'),
      text: tx('vpn-client', 'live.connectingTo', { value: serverText(t), dropped }),
    };
  return {
    tone: 'warn',
    word: tx('vpn-client', 'live.notRunning'),
    text: tx('vpn-client', 'live.openVPNIsntRunningForItYet', { dropped }),
  };
}

/** How a saved tunnel is doing. */
export function tunnelLive(t: TunnelForm, wg: WgStatus | undefined, ovpn: OvpnStatus | undefined): TunnelLive {
  if (!t.enabled) return OFF;
  return t.kind === 'openvpn' ? openvpnLive(t, wg, ovpn) : wireguardLive(t, wg);
}

export interface Answer {
  tone: LiveTone;
  badge: string;
  headline: string;
  text: string;
}

/** The page's answer: how the tunnels that are on are doing, all together. */
export function answerOf(tunnels: readonly TunnelForm[], lives: ReadonlyMap<string, TunnelLive>): Answer {
  if (tunnels.length === 0)
    return {
      tone: 'off',
      badge: tx('vpn-client', 'live.none'),
      headline: tx('vpn-client', 'answer.blank'),
      text: tx('vpn-client', 'live.addATunnelWithYourVPNProviders'),
    };
  const on = tunnels.filter((t) => t.enabled);
  if (on.length === 0)
    return {
      tone: 'off',
      badge: tx('vpn-client', 'conn.off.badge'),
      headline: tx('vpn-client', 'conn.off.headline'),
      text: tunnels.length === 1 ? tx('vpn-client', 'live.itsTunnelIsOff') : tx('vpn-client', 'live.everyTunnelIsOff'),
    };
  const live = (t: TunnelForm): TunnelLive => lives.get(t.name) ?? OFF;
  const trouble = on.filter((t) => live(t).tone === 'warn');
  const waiting = on.filter((t) => live(t).tone === 'wait');
  const [first] = trouble;
  if (first !== undefined) {
    return {
      tone: 'warn',
      badge:
        trouble.length === 1
          ? tx('vpn-client', 'live.notConnected')
          : tx('vpn-client', 'live.notConnected2', { length: String(trouble.length) }),
      headline:
        trouble.length === 1
          ? tx('vpn-client', 'live.isntConnected', { value: labelOf(first) })
          : tx('vpn-client', 'live.tunnelsArentConnected', { length: String(trouble.length) }),
      text: trouble.length === 1 ? live(first).text : tx('vpn-client', 'live.openEachOneBelowToSeeWhy'),
    };
  }
  const [wait] = waiting;
  if (wait !== undefined)
    return {
      tone: 'wait',
      badge: tx('vpn-client', 'live.connecting'),
      headline:
        waiting.length === 1
          ? tx('vpn-client', 'live.connecting2', { value: labelOf(wait) })
          : tx('vpn-client', 'live.connecting3'),
      text: tx('vpn-client', 'live.itUsuallyTakesAFewSeconds'),
    };
  const [only] = on;
  return on.length === 1 && only !== undefined
    ? {
        tone: 'ok',
        badge: tx('vpn-client', 'conn.up.badge'),
        headline: tx('vpn-client', 'live.connectedThrough', { value: labelOf(only) }),
        text: live(only).text,
      }
    : {
        tone: 'ok',
        badge: tx('vpn-client', 'conn.up.badge'),
        headline: tx('vpn-client', 'live.tunnelsConnected', { length: String(on.length) }),
        text: tx('vpn-client', 'live.eachCarriesTheDevicesItNamesA'),
      };
}
