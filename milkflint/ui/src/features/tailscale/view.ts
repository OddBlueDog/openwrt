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
  if (me.expired) return { tone: 'destructive', text: 'This router’s sign-in has expired, so your tailnet can’t reach it.' };
  if (me.key_expiry === null) return undefined;
  const left = (Date.parse(me.key_expiry) - now) / 1000;
  if (Number.isNaN(left) || left > EXPIRY_NOTICE_DAYS * 86_400) return undefined;
  return left <= 0
    ? { tone: 'destructive', text: 'This router’s sign-in has expired, so your tailnet can’t reach it.' }
    : {
        tone: 'warning',
        text: `This router’s sign-in runs out in ${formatDurationShort(left)}. Then your tailnet can’t reach it.`,
      };
}

/** How a device is reached. */
export function wayText(peer: Pick<Peer, 'via' | 'through'>): string | undefined {
  if (peer.via === null) return undefined;
  if (peer.via === 'direct') return 'Direct';
  if (peer.via === 'peer_relay') return 'Through another device';
  return peer.through === null ? 'Relayed' : `Relayed (${peer.through})`;
}

/** How a device in the list is reached now: idle while nothing is said, and nothing at all of one that's away. */
export function reachedText(peer: Peer): string {
  return wayText(peer) ?? (peer.online ? 'Idle' : '');
}

/** "Online", "Seen 3d 2h ago", "Sign-in expired": a device's state in a word or three. */
export function peerState(peer: Peer, now: number): { tone: 'success' | 'secondary' | 'warning'; text: string } {
  if (peer.expired) return { tone: 'warning', text: 'Sign-in expired' };
  if (peer.online) return { tone: 'success', text: 'Online' };
  const seen = peer.last_seen === null ? Number.NaN : (now - Date.parse(peer.last_seen)) / 1000;
  return { tone: 'secondary', text: Number.isNaN(seen) ? 'Offline' : `Seen ${formatDurationShort(Math.max(seen, 0))} ago` };
}

/** What a ping found, as a sentence. */
export function pingText(r: PingReply): string {
  if (r.ok && r.ms !== null) {
    const ms = r.ms < 10 ? r.ms.toFixed(1) : String(Math.round(r.ms));
    const way = wayText(r);
    return `${ms} ms${way === undefined ? '' : `, ${way.toLowerCase()}`}.`;
  }
  if (r.error === 'no_answer') return 'No answer. It may be asleep or offline.';
  if (r.error === 'not_running') return 'Tailscale isn’t running.';
  return r.detail ?? 'It couldn’t be pinged.';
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
    title: 'Starting Tailscale',
    badge: 'Starting',
    tone: 'info',
    text: 'It takes a few seconds. If it stays like this, check the router’s internet connection, then turn Tailscale off and on again.',
  };
  if (!saved.enabled)
    return {
      title: 'Tailscale is off',
      badge: 'Off',
      tone: 'secondary',
      text: 'The router is out of your tailnet for now. If it was signed in, it still is, and your blocks are kept.',
    };
  if (status === undefined) return { ...starting, title: 'Asking Tailscale', badge: 'Checking' };
  switch (status.state) {
    case 'running':
      return {
        title: status.tailnet === null ? 'Connected' : `Connected to ${status.tailnet.name}`,
        badge: status.applied?.ok === false && status.applied.error === null ? 'Updating' : 'On',
        tone: 'success',
        text: 'Your devices reach what the blocks below allow, from anywhere, encrypted from end to end.',
      };
    case 'needs_login':
      return {
        title: 'Not signed in',
        badge: 'Signed out',
        tone: 'warning',
        text: 'Your tailnet can’t reach this router until it’s signed in again.',
      };
    case 'needs_approval':
      return {
        title: 'Waiting for approval',
        badge: 'Waiting',
        tone: 'info',
        text: 'The router is signed in, and one step is left.',
      };
    case 'stopped':
      return { title: 'Disconnected', badge: 'Stopped', tone: 'warning', text: 'The router is signed in but not connected.' };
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
    form.hostname !== '' && `named ${form.hostname}`,
    !form.direct && 'no open port',
    form.port !== DEFAULT_PORT && `port ${form.port}`,
    !form.snat && 'devices’ own addresses at home',
  ].filter((x) => x !== false);
  return parts.length === 0 ? undefined : parts.join(', ');
}
