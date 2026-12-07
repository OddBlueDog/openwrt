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
  new Date(epoch * 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });

const OFF: TunnelLive = {
  tone: 'off',
  word: 'Off',
  text: 'Its devices go out directly, or through the next tunnel that names them.',
};

function wireguardLive(t: TunnelForm, wg: WgStatus | undefined): TunnelLive {
  const now = wg?.now ?? 0;
  const peer = wg?.interfaces.find((i) => i.name === t.name)?.peers[0];
  const watch = wg?.tunnels[t.name]?.state ?? (t.name === 'wg_out' ? (wg?.tunnel ?? null) : null);
  const line = tunnelLine(watch, t.killSwitch, clockText);
  if (peer === undefined)
    return {
      tone: 'warn',
      word: 'Not up',
      text: 'The router can’t bring it up: check the server’s address, which it has to find first.',
    };
  const traffic = { down: peer.rx_bytes, up: peer.tx_bytes };
  if (isConnected(peer, now))
    return {
      tone: 'ok',
      word: 'Connected',
      text: `Last answer from ${peer.endpoint ?? serverText(t)} ${formatDuration(now - peer.latest_handshake)} ago.`,
      traffic,
      note: line,
    };
  if (peer.latest_handshake === 0)
    return {
      tone: 'warn',
      word: 'No answer',
      text: 'No answer from the server yet: check the keys and the server’s address and port.',
    };
  return {
    tone: 'warn',
    word: 'No answer',
    text:
      line ??
      `No answer from the server for ${formatDuration(now - peer.latest_handshake)}. ${
        t.killSwitch
          ? 'With the kill switch on, its devices have no internet meanwhile.'
          : 'Its devices go out directly meanwhile.'
      }`,
    traffic,
  };
}

function openvpnLive(t: TunnelForm, wg: WgStatus | undefined, ovpn: OvpnStatus | undefined): TunnelLive {
  if (ovpn !== undefined && !ovpn.installed)
    return { tone: 'warn', word: 'Not installed', text: 'This firmware has no OpenVPN: upgrade MilkFlint to run this tunnel.' };
  const inst = ovpn?.instances[t.name];
  const now = ovpn?.now ?? wg?.now ?? 0;
  const watch = wg?.tunnels[t.name]?.state ?? null;
  const rx = inst?.rx ?? null;
  const tx = inst?.tx ?? null;
  const traffic = rx !== null && tx !== null ? { down: rx, up: tx } : undefined;
  const client = inst?.client ?? null;
  if (client?.up === true) {
    const since = client.since ?? watch?.since;
    // "Use VPN's DNS" with none entered and none from the server: the router's own DNS answers, outside the tunnel
    const noDns =
      t.useVpnDns && activeDnsOf(t).length === 0 && client.dns.length === 0
        ? 'Its server gave no DNS servers, so its devices’ lookups go to this router’s DNS, outside the tunnel: enter the VPN’s DNS in its settings to keep them inside.'
        : undefined;
    return {
      tone: 'ok',
      word: 'Connected',
      text: `Connected to ${client.remote ?? serverText(t)}${since === undefined ? '' : ` for ${formatDuration(Math.max(0, now - since))}`}.`,
      traffic,
      note: noDns ?? tunnelLine(watch, t.killSwitch, clockText),
      mtu: inst?.mtu ?? undefined,
    };
  }
  const dropped = t.killSwitch
    ? 'With the kill switch on, its devices have no internet until it connects.'
    : 'Its devices go out directly until it connects.';
  const problem = inst?.problem ?? null;
  if (problem !== null) return { tone: 'warn', word: 'Not connected', text: `${problemText(problem.code)} ${dropped}`, traffic };
  if (inst?.running === true) return { tone: 'wait', word: 'Connecting', text: `Connecting to ${serverText(t)}… ${dropped}` };
  return {
    tone: 'warn',
    word: 'Not running',
    text: `OpenVPN isn’t running for it yet. ${dropped}`,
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
      badge: 'None',
      headline: 'No VPN set up yet',
      text: 'Add a tunnel with your VPN provider’s WireGuard or OpenVPN file: you check who uses it before it’s saved.',
    };
  const on = tunnels.filter((t) => t.enabled);
  if (on.length === 0)
    return {
      tone: 'off',
      badge: 'Off',
      headline: 'Every device goes out directly',
      text: tunnels.length === 1 ? 'Its tunnel is off.' : 'Every tunnel is off.',
    };
  const live = (t: TunnelForm): TunnelLive => lives.get(t.name) ?? OFF;
  const trouble = on.filter((t) => live(t).tone === 'warn');
  const waiting = on.filter((t) => live(t).tone === 'wait');
  const [first] = trouble;
  if (first !== undefined) {
    return {
      tone: 'warn',
      badge: trouble.length === 1 ? 'Not connected' : `${String(trouble.length)} not connected`,
      headline: trouble.length === 1 ? `${labelOf(first)} isn’t connected` : `${String(trouble.length)} tunnels aren’t connected`,
      text: trouble.length === 1 ? live(first).text : 'Open each one below to see why.',
    };
  }
  const [wait] = waiting;
  if (wait !== undefined)
    return {
      tone: 'wait',
      badge: 'Connecting',
      headline: waiting.length === 1 ? `Connecting ${labelOf(wait)}…` : 'Connecting…',
      text: 'It usually takes a few seconds.',
    };
  const [only] = on;
  return on.length === 1 && only !== undefined
    ? { tone: 'ok', badge: 'Connected', headline: `Connected through ${labelOf(only)}`, text: live(only).text }
    : {
        tone: 'ok',
        badge: 'Connected',
        headline: `${String(on.length)} tunnels connected`,
        text: 'Each carries the devices it names; a device two of them name goes through the one higher in the list.',
      };
}
