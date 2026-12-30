import { tx } from '@/i18n/core';
// What the page says about Tailscale's state, in words: pure, so it's
// tested without drawing.
import { formatDurationShort } from '@/lib/format';
import { isTailscaleCom, type Peer, type PingReply, type TailscaleForm, type TailscaleStatus } from './model';
import { DEFAULT_PORT } from './sections';

const CONSOLE = 'https://login.tailscale.com/admin';

/** Tailscale's admin console, where this router is approved; undefined with a control server of one's own. */
export function consoleLink(
  form: Pick<TailscaleForm, 'loginServer'>,
  place: 'machine' | 'dns' | 'acls' | 'keys',
  status?: TailscaleStatus,
): string | undefined {
  if (!isTailscaleCom(form)) return undefined;
  if (place === 'keys') return `${CONSOLE}/settings/keys`;
  if (place !== 'machine') return `${CONSOLE}/${place}`;
  const address = status?.me?.addresses[0];
  return address === undefined ? `${CONSOLE}/machines` : `${CONSOLE}/machines/${address}`;
}

/** Days before a key's end that the page starts to say so. */
const EXPIRY_NOTICE_DAYS = 14;

/** What to say of the router's own key: undefined while there's nothing to do. */
export function keyNotice(status: TailscaleStatus, now: number): { tone: 'warning' | 'destructive'; text: string } | undefined {
  const me = status.me;
  if (me === null) return undefined;
  if (me.expired) return { tone: 'destructive', text: tx('tailscale', 'view.thisRoutersSignInHasExpiredSo') };
  if (me.key_expiry === null) return undefined;
  const left = (Date.parse(me.key_expiry) - now) / 1000;
  if (Number.isNaN(left) || left > EXPIRY_NOTICE_DAYS * 86_400) return undefined;
  return left <= 0
    ? { tone: 'destructive', text: tx('tailscale', 'view.thisRoutersSignInHasExpiredSo') }
    : {
        tone: 'warning',
        text: tx('tailscale', 'view.thisRoutersSignInRunsOutIn', { value: formatDurationShort(left) }),
      };
}

/** How a device is reached. */
export function wayText(peer: Pick<Peer, 'via' | 'through'>): string | undefined {
  if (peer.via === null) return undefined;
  if (peer.via === 'direct') return tx('tailscale', 'statusCard.direct');
  if (peer.via === 'peer_relay') return tx('tailscale', 'view.throughAnotherDevice');
  return peer.through === null ? tx('tailscale', 'view.relayed') : tx('tailscale', 'view.relayed2', { through: peer.through });
}

/** How a device in the list is reached now: idle while nothing is said, and nothing at all of one that's away. */
export function reachedText(peer: Peer): string {
  return wayText(peer) ?? (peer.online ? tx('tailscale', 'view.idle') : '');
}

/** "Online", "Seen 3d 2h ago", "Sign-in expired": a device's state in a word or three. */
export function peerState(peer: Peer, now: number): { tone: 'success' | 'secondary' | 'warning'; text: string } {
  if (peer.expired) return { tone: 'warning', text: tx('tailscale', 'view.signInExpired') };
  if (peer.online) return { tone: 'success', text: tx('tailscale', 'view.online') };
  const seen = peer.last_seen === null ? Number.NaN : (now - Date.parse(peer.last_seen)) / 1000;
  return {
    tone: 'secondary',
    text: Number.isNaN(seen)
      ? tx('tailscale', 'view.offline')
      : tx('tailscale', 'view.seenAgo', { value: formatDurationShort(Math.max(seen, 0)) }),
  };
}

/** What a ping found, as a sentence. */
export function pingText(r: PingReply): string {
  if (r.ok && r.ms !== null) {
    const ms = r.ms < 10 ? r.ms.toFixed(1) : String(Math.round(r.ms));
    const way = wayText(r);
    return `${ms} ms${way === undefined ? '' : `, ${way.toLowerCase()}`}.`;
  }
  if (r.error === 'no_answer') return tx('tailscale', 'view.noAnswerItMayBeAsleepOr');
  if (r.error === 'not_running') return tx('tailscale', 'view.tailscaleIsntRunning');
  return r.detail ?? tx('tailscale', 'view.itCouldntBePinged');
}

export interface Headline {
  title: string;
  badge: string;
  tone: 'success' | 'secondary' | 'info' | 'warning' | 'destructive';
  text: string;
}

/** The page's opening answer: where the router stands, in a line and a sentence. */
export function headline(status: TailscaleStatus | undefined, saved: Pick<TailscaleForm, 'enabled'>): Headline {
  const starting: Headline = {
    title: tx('tailscale', 'view.startingTailscale'),
    badge: tx('tailscale', 'view.starting'),
    tone: 'info',
    text: tx('tailscale', 'view.itTakesAFewSecondsIfIt'),
  };
  if (!saved.enabled)
    return {
      title: tx('tailscale', 'view.tailscaleIsOff'),
      badge: tx('tailscale', 'view.off'),
      tone: 'secondary',
      text: tx('tailscale', 'view.theRouterIsOutOfYourTailnet'),
    };
  if (status === undefined)
    return { ...starting, title: tx('tailscale', 'view.askingTailscale'), badge: tx('tailscale', 'more.checking') };
  switch (status.state) {
    case 'running':
      return {
        title:
          status.tailnet === null
            ? tx('tailscale', 'view.connected')
            : tx('tailscale', 'view.connectedTo', { name: status.tailnet.name }),
        badge:
          status.applied?.ok === false && status.applied.error === null
            ? tx('tailscale', 'view.updating')
            : tx('tailscale', 'view.on'),
        tone: 'success',
        text: tx('tailscale', 'view.yourDevicesReachWhatTheBlocksBelow'),
      };
    case 'needs_login':
      return {
        title: tx('tailscale', 'view.notSignedIn'),
        badge: tx('tailscale', 'view.signedOut'),
        tone: 'warning',
        text: tx('tailscale', 'view.yourTailnetCantReachThisRouterUntil'),
      };
    case 'needs_approval':
      return {
        title: tx('tailscale', 'view.waitingForApproval'),
        badge: tx('tailscale', 'view.waiting'),
        tone: 'info',
        text: tx('tailscale', 'view.theRouterIsSignedInAndOne'),
      };
    case 'stopped':
      return {
        title: tx('tailscale', 'view.disconnected'),
        badge: tx('tailscale', 'view.stopped'),
        tone: 'warning',
        text: tx('tailscale', 'view.theRouterIsSignedInButNot'),
      };
    // off: the save that turned it on hasn't reached Tailscale yet
    case 'off':
    case 'starting':
      return starting;
  }
}

const systems: Record<string, string> = {
  linux: 'Linux',
  windows: 'Windows',
  macos: 'macOS',
  ios: 'iOS',
  tvos: 'Apple TV',
  android: 'Android',
  freebsd: 'FreeBSD',
};

/** A device's system by its usual name. */
export function systemName(os: string): string {
  return systems[os.toLowerCase()] ?? os;
}

/** The settings under the fold that aren't at their usual value, so nothing unusual hides there. */
export function unusual(form: TailscaleForm): string | undefined {
  const parts = [
    form.hostname !== '' && tx('tailscale', 'view.named', { hostname: form.hostname }),
    !form.direct && tx('tailscale', 'view.noOpenPort'),
    form.port !== DEFAULT_PORT && tx('tailscale', 'view.port', { port: form.port }),
    !form.snat && tx('tailscale', 'view.devicesOwnAddressesAtHome'),
  ].filter((x) => x !== false);
  return parts.length === 0 ? undefined : parts.join(', ');
}
