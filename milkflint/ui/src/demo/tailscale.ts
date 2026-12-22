// The demo's tailnet: what Tailscale says as the page's settings change.
// Signing in happens by itself a few seconds after it's asked for, as if it
// were done on a phone, and so does approving what's shared; there is no
// real sign-in page to open.
import { rangeOf } from '@/features/tailscale/api';
import type { CheckReply, ExitNode, Peer, PingReply, TailscaleStatus } from '@/features/tailscale/model';
import { bool, list, type Section, str } from '@/lib/api/uci';

/** How long the pretend person at the phone takes. */
const SIGN_IN_MS = 8000;
const APPROVE_MS = 10_000;

const SUFFIX = 'tail-demo.ts.net';
const OWNER = 'sam@example.com';

function peer(id: number, name: string, os: string, change: Partial<Peer> = {}): Peer {
  return {
    id: `demo-${String(id)}`,
    name,
    dns_name: `${name}.${SUFFIX}`,
    addresses: [`100.64.0.${String(id)}`, `fd7a:115c:a1e0::${id.toString(16)}`],
    os,
    owner: OWNER,
    tags: [],
    online: true,
    active: false,
    via: null,
    through: null,
    rx: 0,
    tx: 0,
    last_seen: null,
    expired: false,
    shared_in: false,
    exit_option: false,
    routes: [],
    ...change,
  };
}

const PEERS: readonly Peer[] = [
  peer(2, 'sams-phone', 'iOS', { active: true, via: 'direct', through: '198.51.100.24:41641', rx: 48_200_000, tx: 3_900_000 }),
  peer(3, 'work-laptop', 'macOS', { active: true, via: 'relay', through: 'lhr', rx: 6_100_000, tx: 820_000 }),
  peer(4, 'server', 'linux', { exit_option: true, owner: null, tags: ['tag:server'], rx: 912_000, tx: 144_000 }),
  peer(5, 'cabin-router', 'linux', { routes: ['192.168.20.0/24'], rx: 2_400_000, tx: 310_000 }),
  peer(6, 'old-tablet', 'android', { online: false, last_seen: '2026-01-04T18:20:00Z' }),
];

/** The saved config, a section at a time. */
export type Read = (config: string, section: string) => Section | undefined;

export class DemoTailnet {
  private readonly read: Read;
  /** when signing in was asked for; undefined: not yet, or signed out since */
  private askedAt: number | undefined;
  /** when each shared range was first seen, to approve it a little later */
  private readonly offeredAt = new Map<string, number>();

  constructor(read: Read) {
    this.read = read;
  }

  /** The answer to a call of `milkflint.tailscale`; undefined for a method it hasn't got. */
  answer(method: string, now: number): unknown {
    switch (method) {
      case 'status':
        return this.status(now);
      case 'link':
        return { auth_url: this.link(now) };
      case 'login':
        this.askedAt ??= now;
        return { ok: true, auth_url: this.link(now), error: null, detail: null };
      case 'logout':
        this.askedAt = undefined;
        this.offeredAt.clear();
        return { ok: true, detail: null };
      case 'exit_nodes':
        return {
          nodes: PEERS.filter((p) => p.exit_option).map((p): ExitNode => ({
            address: p.addresses[0] ?? '',
            name: p.name,
            online: p.online,
            country: null,
            city: null,
          })),
        };
      case 'ping':
        return {
          ok: true,
          ms: 18.2,
          via: 'direct',
          through: '198.51.100.24:41641',
          error: null,
          detail: null,
        } satisfies PingReply;
      case 'check':
        return {
          ok: true,
          udp: true,
          ipv4: '203.0.113.20:41641',
          ipv6: null,
          hard_nat: false,
          relays: [
            { code: 'lhr', name: 'London', ms: 9.4 },
            { code: 'par', name: 'Paris', ms: 16.8 },
            { code: 'fra', name: 'Frankfurt', ms: 24.1 },
          ],
        } satisfies CheckReply;
      default:
        return undefined;
    }
  }

  private signedIn(now: number): boolean {
    return this.askedAt !== undefined && now - this.askedAt >= SIGN_IN_MS;
  }

  /** The page to sign in on: none once that's done. */
  private link(now: number): string | null {
    return this.askedAt === undefined || this.signedIn(now) ? null : 'https://login.example.com/a/demo';
  }

  private approved(what: string, now: number): boolean {
    const since = this.offeredAt.get(what) ?? now;
    this.offeredAt.set(what, since);
    return now - since >= APPROVE_MS;
  }

  private status(now: number): TailscaleStatus {
    const s = this.read('milkflint', 'tailscale');
    const base: TailscaleStatus = {
      installed: true,
      state: 'off',
      by_hand: false,
      version: '1.106.4',
      sign_in: false,
      me: null,
      tailnet: null,
      exit_node: null,
      peers: [],
      peers_total: 0,
      problems: [],
      applied: null,
    };
    if (!bool(s, 'enabled')) return base;
    if (!this.signedIn(now)) return { ...base, state: 'needs_login', sign_in: this.link(now) !== null };
    const name = str(s, 'hostname') ?? 'milkflint';
    const ranges = bool(s, 'share')
      ? [...list(s, 'share_net').flatMap((n) => rangeOf(this.read('network', n)) ?? []), ...list(s, 'share_range')]
      : [];
    const exit = bool(s, 'use_exit') ? PEERS.find((p) => p.addresses.includes(str(s, 'exit_node') ?? '')) : undefined;
    return {
      ...base,
      state: 'running',
      me: {
        name,
        dns_name: `${name}.${SUFFIX}`,
        addresses: ['100.64.0.1', 'fd7a:115c:a1e0::1'],
        owner: OWNER,
        tags: [],
        key_expiry: new Date(now + 150 * 86_400_000).toISOString(),
        expired: false,
        relay: 'lhr',
        routes: ranges.map((range) => ({ range, approved: this.approved(range, now) })),
        exit_approved: bool(s, 'offer_exit') && this.approved('exit', now),
      },
      tailnet: { name: OWNER, suffix: SUFFIX, names: true },
      exit_node:
        exit === undefined ? null : { name: exit.name, address: exit.addresses[0] ?? null, online: exit.online, gone: false },
      peers: [...PEERS],
      peers_total: PEERS.length,
      applied: { ok: true, error: null },
    };
  }
}
