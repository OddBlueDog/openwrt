// The AdGuard Home page's model: what its state means in words, the sign-in
// form's checks and the networks it can tell apart.
// AdGuard Home does the filtering, set in its own web interface; MilkFlint
// turns it on and off and keeps the DNS chain around it (the router's
// adguardhome feature).
import { z } from 'zod';
import { intToIp, ipToInt } from '@/lib/api/network';
import type { AdGuardStatus, Network, Setting, State } from './api';

/** MilkFlint's own account in AdGuard Home (for its figures); not for people. */
export const API_USER = 'milkflint';
const USER = /^[A-Za-z0-9._@-]{1,64}$/;

const credentialFields = z.object({ user: z.string(), password: z.string(), again: z.string() });

export type Credentials = z.infer<typeof credentialFields>;

/** AdGuard Home's own sign-in: a user name, and a password typed twice. */
export const credentialsSchema: z.ZodType<Credentials, Credentials> = credentialFields.superRefine((c, ctx) => {
  const issue = (path: keyof Credentials, message: string): void => {
    ctx.addIssue({ code: 'custom', path: [path], message });
  };
  if (!USER.test(c.user)) issue('user', 'Letters, digits and . _ @ -, up to 64.');
  else if (c.user === API_USER) issue('user', 'That one is MilkFlint’s own: choose another.');
  // bcrypt uses 72 bytes of a password; golang's refuses longer ones
  const bytes = new TextEncoder().encode(c.password).length;
  if (c.password.length < 8) issue('password', 'At least 8 characters.');
  else if (bytes > 72) issue('password', 'At most 72 bytes (fewer characters with accents or emoji).');
  else if (/[\r\n]/.test(c.password)) issue('password', 'On one line.');
  if (c.again !== c.password) issue('again', 'The two don’t match.');
});

export type Tone = 'success' | 'warning' | 'muted' | 'info';

/** Its state as a badge and a sentence. */
export function describeState(s: AdGuardStatus): { tone: Tone; label: string; text: string } {
  const state: State = s.enabled === true ? (s.state ?? 'starting') : 'off';
  if (s.mode === 'ap')
    return { tone: 'muted', label: 'Not used', text: 'In access point mode the main router answers your devices’ DNS lookups.' };
  switch (state) {
    case 'active':
      return {
        tone: 'success',
        label: 'Filtering',
        text: 'Your devices’ lookups go through AdGuard Home, then to the DNS page’s servers.',
      };
    case 'starting':
      return {
        tone: 'info',
        label: 'Starting',
        text: 'It’s loading its lists. Until it answers, the router answers your devices’ lookups itself, unfiltered.',
      };
    case 'fallback':
      return {
        tone: 'warning',
        label: s.reason === 'stopped' ? 'Stopped' : 'Not answering',
        text:
          s.reason === 'stopped'
            ? 'AdGuard Home stopped. Your devices still get answers, unfiltered, from the router itself; it’s started again every few minutes.'
            : 'AdGuard Home isn’t answering. Your devices still get answers, unfiltered, from the router itself, until it does again.',
      };
    case 'blocking':
      return {
        tone: 'warning',
        label: s.reason === 'stopped' ? 'Stopped' : 'Not answering',
        text:
          s.reason === 'stopped'
            ? 'AdGuard Home stopped. Your devices’ lookups fail until it’s back, so nothing gets through unfiltered; it’s started again every 30 seconds.'
            : 'AdGuard Home isn’t answering. Your devices’ lookups fail until it does again, so nothing gets through unfiltered.',
      };
    case 'off':
      return { tone: 'muted', label: 'Off', text: 'Your devices’ lookups go straight to the DNS page’s servers, unfiltered.' };
  }
}

/**
 * Whether to warn: on, and lookups are going round it (fallback) or failing
 * until it's back (blocking), or a setting breaks the chain.
 */
export function needsAttention(s: AdGuardStatus | undefined): { fallback: boolean; blocking: boolean; broken: Setting[] } {
  if (s?.installed !== true || s.enabled !== true || s.mode === 'ap') return { fallback: false, blocking: false, broken: [] };
  return {
    fallback: s.state === 'fallback',
    blocking: s.state === 'blocking',
    broken: (s.settings ?? []).filter((x) => x.breaks),
  };
}

/** The share of lookups it blocked, e.g. "12.4%"; undefined before any. */
export function blockedShare(stats: AdGuardStatus['stats']): string | undefined {
  return stats === null || stats === undefined ? undefined : shareOf(stats.blocked, stats.queries);
}

/** What share of the lookups were blocked, as its dashboard says it: "4.2%", "12%". */
export function shareOf(blocked: number, queries: number): string | undefined {
  if (queries <= 0) return undefined;
  const p = (blocked / queries) * 100;
  return `${p < 10 ? p.toFixed(1) : p.toFixed(0)}%`;
}

export interface NetworkRow {
  label: string;
  subnets: string[];
}

/** The networks it can tell apart, each with the subnets to give AdGuard Home's clients (it knows devices by address, not MAC). */
export function networkRows(
  networks: readonly Network[] | undefined,
  guestLabel: (zone: string) => string | undefined,
): NetworkRow[] {
  // the home network first, the remote access tunnels last
  const order = (n: Network): number => (n.zone === 'lan' ? 0 : n.zone === 'wg_in' ? 2 : n.zone === 'ovpn_in' ? 3 : 1);
  return [...(networks ?? [])]
    .sort((a, b) => (order(a) !== order(b) ? order(a) - order(b) : a.interface.localeCompare(b.interface)))
    .map((n) => ({
      label:
        n.zone === 'lan'
          ? 'Home network'
          : n.zone === 'wg_in'
            ? 'Remote access (WireGuard)'
            : n.zone === 'ovpn_in'
              ? 'Remote access (OpenVPN)'
              : (guestLabel(n.zone) ?? n.interface),
      subnets: [...n.ipv4.map(networkOf), ...n.ipv6],
    }))
    .filter((r) => r.subnets.length > 0);
}

/** 192.168.1.1/24 → 192.168.1.0/24: the subnet, not the router's address. */
export function networkOf(cidr: string): string {
  const [ip, len] = cidr.split('/');
  const n = ipToInt(ip ?? '');
  const bits = Number(len);
  if (n === undefined || !Number.isInteger(bits) || bits < 0 || bits > 32) return cidr;
  const size = 2 ** (32 - bits);
  return `${intToIp(n - (n % size))}/${String(bits)}`;
}

const IPV4 = /^[0-9]+(?:\.[0-9]+){3}$/;
const HOSTNAME = /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]*[a-z0-9])?)*$/i;

/**
 * Where to open AdGuard Home so the session cookie set on `pageHostname`
 * reaches it (cookies are shared across ports on one host, not across
 * different IP addresses). A router name like `milkflint.lan` resolves to
 * the router's home address, so it swaps in cleanly; a different IP (e.g. a
 * WireGuard tunnel address or IPv6) can't carry the cookie to `url`'s IP.
 */
export function adGuardOpenTarget(url: string, pageHostname: string): { url: string; sameHost: boolean; host: string } {
  try {
    const u = new URL(url);
    const host = pageHostname.trim().toLowerCase();
    if (host === u.hostname.toLowerCase()) return { url: u.toString(), sameHost: true, host: u.hostname };
    // A DNS name (not localhost, not an IPv4/IPv6 literal): e.g. milkflint.lan
    if (host !== '' && host !== 'localhost' && !host.includes(':') && !IPV4.test(host) && HOSTNAME.test(host)) {
      u.hostname = host;
      return { url: u.toString(), sameHost: true, host };
    }
    return { url: u.toString(), sameHost: false, host: u.hostname };
  } catch {
    return { url, sameHost: false, host: '' };
  }
}

// ---- what it's seeing (its statistics) ----

/** One slot of its series: an hour, or a day. */
export function slotSeconds(unit: 'hours' | 'days' | undefined): number {
  return unit === 'days' ? 86_400 : 3_600;
}

/** Its window in words: "24 hours", "7 days". */
export function windowText(slots: number, unit: 'hours' | 'days' | undefined): string {
  const word = unit === 'days' ? 'day' : 'hour';
  return `${String(slots)} ${word}${slots === 1 ? '' : 's'}`;
}

/**
 * When each slot of a series ends, oldest first: the last one is the slot going
 * on now, which ends at `at`, so the line reaches "now". Slots are whole hours
 * (or days) of the router's clock, as AdGuard Home counts them.
 */
export function slotTimes(count: number, unit: 'hours' | 'days' | undefined, at: number): number[] {
  const step = slotSeconds(unit);
  const current = Math.floor(at / step) * step;
  return Array.from({ length: count }, (_, i) => (i === count - 1 ? at : current - (count - 2 - i) * step));
}

/** Address → the name the router knows a device by (host hints: leases, neighbours, /etc/ethers). */
export function namesByAddress(
  hints: Readonly<Record<string, { name?: string | undefined; ipaddrs?: string[] | undefined; ip6addrs?: string[] | undefined }>>,
): Map<string, string> {
  const out = new Map<string, string>();
  for (const h of Object.values(hints)) {
    const name = h.name?.split('.')[0];
    if (name === undefined || name === '') continue;
    for (const ip of [...(h.ipaddrs ?? []), ...(h.ip6addrs ?? [])]) out.set(ip.toLowerCase(), name);
  }
  return out;
}
