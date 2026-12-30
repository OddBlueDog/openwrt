// The Network Quality page's DNS servers: a name for each (the DNS page's
// provider when it's one of them) and a chart line for each, from the
// probe's samples or history.

import { tx } from '@/i18n/core';
import { parseLocalKey, programCaches, programName } from '../dns/programs.ts';
import { type DnsProvider, providers } from '../dns/providers.ts';

/** The host of an encrypted DNS address: "tls://one.one.one.one" → "one.one.one.one". */
function hostOf(url: string): string | undefined {
  return /^[a-z]+:\/\/([^/:]+)/.exec(url)?.[1];
}

/**
 * A DNS server's name from its key (host name or address): the provider,
 * with the server's name unless it's the provider's first ("Cloudflare",
 * "Cloudflare Family"); undefined when it's none of the DNS page's.
 */
export function providerName(key: string): string | undefined {
  // the probe's line for AdGuard Home on the router, in front of the servers
  if (key === 'adguardhome') return tx('network-quality', 'dns.thisRouter', { name: 'AdGuard Home' });
  // a DNS program on the router set up outside MilkFlint (ctrld, ...): timed through it
  const local = parseLocalKey(key);
  if (local !== undefined)
    return local.program === undefined
      ? tx('network-quality', 'dns.port', { port: local.port })
      : tx('network-quality', 'dns.thisRouter', { name: programName(local.program) });
  const all: readonly DnsProvider[] = Object.values(providers);
  for (const p of all) {
    for (const [i, s] of p.servers.entries()) {
      const hosts = [s.doh, s.dot, s.doq ?? ''].map(hostOf);
      if (hosts.includes(key) || s.v4.includes(key) || s.v6.includes(key))
        return i === 0 ? p.label : tx('network-quality', 'dns.providerServer', { provider: p.label, server: s.name });
    }
  }
  return undefined;
}

/**
 * The notes under the DNS rows, from the servers' keys (the main one first):
 * the encrypted servers' are asked over plain DNS; which one the score uses;
 * a program on the router answering repeat lookups from its own cache; what
 * it means for a server that its address wasn't found (`unknown`).
 */
export function dnsNotes(keys: readonly string[], unknown: readonly string[] = []): string[] {
  const local = keys.map(parseLocalKey);
  // an encrypted server: keyed by its host name
  const encrypted = keys.some((k, i) => local[i] === undefined && k !== 'adguardhome' && !/^[0-9.:#]+$/.test(k));
  const notes: string[] = [];
  if (keys.length > 1)
    notes.push(encrypted ? tx('network-quality', 'dns.note.encrypted') : tx('network-quality', 'dns.note.first'));
  const caching = new Set(
    local.flatMap((l) => (l?.program !== undefined && programCaches(l.program) ? [programName(l.program)] : [])),
  );
  for (const name of caching) notes.push(tx('network-quality', 'dns.note.cache', { name }));
  if (unknown.length > 0)
    notes.push(
      tx('network-quality', 'dnsLines.addressNotFoundTheRouterCouldntLook', {
        value: keys.every((k) => unknown.includes(k))
          ? tx('network-quality', 'dnsLines.withNoServersAddressKnownDNSCounts')
          : keys.slice(0, 1).some((k) => unknown.includes(k))
            ? tx('network-quality', 'dnsLines.dNSIsLeftOutOfTheScore')
            : '',
      }),
    );
  return notes;
}

export interface DnsLine {
  /** The DNS server's key, or '' for the line from before the probe asked each server. */
  key: string;
  label: string;
  /** One of the servers asked now. */
  current: boolean;
  values: (number | undefined)[];
}

/**
 * A line per DNS server asked now (`order`, the main one first) over
 * `points` (samples or history buckets, oldest first). A server taken off
 * the DNS page has no line, even where the span has its times; points from
 * before the probe asked each server (no per-server values) make a last
 * line of their own, "DNS (earlier)".
 */
export function dnsLines<P>(
  points: readonly P[],
  servers: (p: P) => Record<string, number | null | undefined> | undefined,
  single: (p: P) => number | null | undefined,
  order: readonly string[],
): DnsLine[] {
  const lines: DnsLine[] = [...new Set(order)].map((k) => ({
    key: k,
    label: providerName(k) ?? k,
    current: true,
    values: points.map((p) => servers(p)?.[k] ?? undefined),
  }));
  if (points.some((p) => servers(p) === undefined && single(p) !== null && single(p) !== undefined)) {
    lines.push({
      key: '',
      label: tx('network-quality', 'dns.earlier'),
      current: false,
      values: points.map((p) => (servers(p) === undefined ? (single(p) ?? undefined) : undefined)),
    });
  }
  return lines;
}
