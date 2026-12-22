// Tailscale's status as the router gives it, for the page's tests: signed
// in, with a NAS online and a laptop away.
import type { Peer, TailscaleStatus } from '../src/features/tailscale/model.ts';

export const NOW = Date.parse('2026-06-01T12:00:00Z');

export function peer(change: Partial<Peer> = {}): Peer {
  return {
    id: 'nNAS',
    name: 'nas',
    dns_name: 'nas.tail1234.ts.net',
    addresses: ['100.64.0.2', 'fd7a:115c:a1e0::2'],
    os: 'linux',
    owner: 'sam@example.com',
    tags: [],
    online: true,
    active: true,
    via: 'direct',
    through: '198.51.100.4:41641',
    rx: 1_200_000,
    tx: 90_000,
    last_seen: null,
    expired: false,
    shared_in: false,
    exit_option: false,
    routes: [],
    ...change,
  };
}

export const laptop = (change: Partial<Peer> = {}): Peer =>
  peer({
    id: 'nLAPTOP',
    name: 'laptop',
    dns_name: 'laptop.tail1234.ts.net',
    addresses: ['100.64.0.3'],
    os: 'windows',
    online: false,
    active: false,
    via: null,
    through: null,
    last_seen: '2026-05-30T12:00:00Z',
    ...change,
  });

export function status(change: Partial<TailscaleStatus> = {}): TailscaleStatus {
  const peers = change.peers ?? [peer(), laptop()];
  return {
    installed: true,
    state: 'running',
    by_hand: false,
    version: '1.106.4',
    sign_in: false,
    me: {
      name: 'home-router',
      dns_name: 'home-router.tail1234.ts.net',
      addresses: ['100.64.0.1', 'fd7a:115c:a1e0::1'],
      owner: 'sam@example.com',
      tags: [],
      key_expiry: null,
      expired: false,
      relay: 'lhr',
      routes: [],
      exit_approved: false,
    },
    tailnet: { name: 'sam@example.com', suffix: 'tail1234.ts.net', names: true },
    exit_node: null,
    peers,
    peers_total: peers.length,
    problems: [],
    applied: { ok: true, error: null },
    ...change,
  };
}
