import { tx } from '@/i18n';
import { listFormat } from '@/i18n/intl';
// The DNS page's servers: one, or up to five from different providers (or
// custom), all asked at once or the first with the others as backups. What
// dnsproxy gets (its upstreams, fallbacks, bootstrap and mode) and dnsmasq
// (plain DNS), and what to warn about when they don't filter the same sites
// or one doesn't check DNSSEC; and how long expired answers are reused
// (dnsproxy's optimistic cache).
// No imports from the app, so the tests (ui/tests) load it as it is.

import {
  type Block,
  blockLabel,
  type DnsServer,
  type Proto,
  protoCarriers,
  protoLabels,
  protoOf,
  type ProviderId,
  providers,
  urlFor,
} from './providers.ts';

/** A provider's server (by name), or a custom address. */
export interface ServerPick {
  provider: ProviderId | 'custom';
  server: string;
  custom: string;
}

/**
 * How the servers after the first are used: `parallel` asks them all and
 * takes the first answer, `fallback` asks them (all at once, as dnsproxy's
 * fallbacks; one after another for dnsmasq) only when the main server fails
 * or times out.
 */
export type BackupUse = 'parallel' | 'fallback';

/** The most servers the page sends lookups to: each one asked at once is another copy of every lookup. */
export const MAX_SERVERS = 5;

/** "A", "A and B", "A, B and C". */
export function joinNames(names: readonly string[]): string {
  if (names.length <= 1) return names[0] ?? '';
  return listFormat().format(names);
}

const splitList = (v: string): string[] => v.split(/[\s,]+/).filter((x) => x !== '');

/** A custom server's name in a sentence: its host (dns.example), or its addresses for plain DNS; undefined when it has neither (empty, a DNS stamp). */
function customName(custom: string): string | undefined {
  const v = custom.trim();
  if (v === '') return undefined;
  // a DNS stamp's host is inside its encoding
  if (v.startsWith('sdns://')) return undefined;
  if (v.includes('://')) return /^[a-z0-9]+:\/\/(\[[^\]]+\]|[^/:?#\s]+)/i.exec(v)?.[1];
  return splitList(v).join(', ');
}

/** How long dnsproxy waits for an answer before it gives up on a server, in seconds. */
export const TIMEOUT_S = 3;

export function serversOf(provider: ProviderId | 'custom'): readonly DnsServer[] {
  return provider === 'custom' ? [] : providers[provider].servers;
}

/** The chosen server of a provider (the first if the saved one is gone). */
export function serverOf(pick: ServerPick): DnsServer | undefined {
  const servers = serversOf(pick.provider);
  return servers.find((s) => s.name === pick.server) ?? servers[0];
}

/** The server of a provider that filters the same as `blocks`, else its first. */
export function matchingServer(provider: ProviderId, blocks: readonly Block[] | undefined): string {
  const servers = providers[provider].servers;
  const same = blocks === undefined ? undefined : servers.find((s) => sameBlocks(s.blocks, blocks));
  return (same ?? servers[0]).name;
}

function sameBlocks(a: readonly Block[], b: readonly Block[]): boolean {
  return a.length === b.length && a.every((x) => b.includes(x));
}

/** The encrypted address to use: the provider's for `proto`, or DoH where it has none. */
export function encryptedUrl(pick: ServerPick, proto: Proto): string | undefined {
  if (pick.provider === 'custom') return pick.custom.trim() === '' ? undefined : pick.custom.trim();
  const server = serverOf(pick);
  return server === undefined ? undefined : (urlFor(server, proto) ?? server.doh);
}

/** The backup's encryption type: the main server's, from its address when that's custom. */
export function backupProto(main: ServerPick, proto: Proto): Proto {
  if (main.provider !== 'custom') return proto;
  const p = protoOf(main.custom.trim());
  return p === undefined || p === 'sdns' ? 'doh' : p;
}

/**
 * What the lookups are carried over ("HTTP/3"), from the addresses dnsproxy
 * is given; undefined when the servers differ (one falls back to DNS over
 * HTTPS) or an address doesn't say (a DNS stamp).
 */
export function carrierOf(picks: readonly ServerPick[], proto: Proto): string | undefined {
  const main = picks[0];
  if (main === undefined) return undefined;
  const of = (url: string | undefined): Proto | undefined => {
    const p = url === undefined ? undefined : protoOf(url);
    return p === 'sdns' ? undefined : p;
  };
  // the main server's own type, or the custom main server's for the rest
  const kinds = picks.map((p, i) => of(encryptedUrl(p, i === 0 ? proto : backupProto(main, proto))));
  const a = kinds[0];
  return a === undefined || kinds.some((k) => k !== a) ? undefined : protoCarriers[a];
}

export interface ProxyServers {
  upstream: string[];
  fallback: string[];
  /** Plain DNS servers dnsproxy asks for the encrypted servers' own addresses. */
  bootstrap: string[];
  /** dnsproxy's upstream_mode; undefined leaves its default (one server at a time). */
  mode: 'parallel' | undefined;
}

/**
 * What dnsproxy is set to for the servers, the main one first: alone, all as
 * upstreams asked at once, or the rest as its fallbacks (which it asks all at
 * once when the main one fails).
 */
export function proxyServers(picks: readonly ServerPick[], proto: Proto, use: BackupUse): ProxyServers {
  const plain = (pick: ServerPick): readonly string[] =>
    pick.provider === 'custom' ? ['1.1.1.1', '9.9.9.9'] : (serverOf(pick)?.v4 ?? []);
  const bootstrap = [...new Set(picks.flatMap(plain))].map((ip) => `${ip}:53`);
  const main = picks[0];
  const mainUrl = main === undefined ? undefined : encryptedUrl(main, proto);
  if (main === undefined || mainUrl === undefined) return { upstream: [], fallback: [], bootstrap, mode: undefined };
  const rest = [
    ...new Set(
      picks.slice(1).flatMap((p) => {
        const url = encryptedUrl(p, backupProto(main, proto));
        return url === undefined || url === mainUrl ? [] : [url];
      }),
    ),
  ];
  if (rest.length === 0) return { upstream: [mainUrl], fallback: [], bootstrap, mode: undefined };
  return use === 'parallel'
    ? { upstream: [mainUrl, ...rest], fallback: [], bootstrap, mode: 'parallel' }
    : { upstream: [mainUrl], fallback: rest, bootstrap, mode: undefined };
}

/** A server's name for a sentence: "Cloudflare Family", a custom one's host, or "the custom server". */
export function serverLabel(pick: ServerPick): string {
  if (pick.provider === 'custom') return customName(pick.custom) ?? tx('dns', 'server.custom.label');
  const server = serverOf(pick);
  return server === undefined ? providers[pick.provider].label : `${providers[pick.provider].label} ${server.name}`;
}

function blockList(blocks: readonly Block[]): string {
  return blocks.length === 0 ? tx('dns', 'block.nothing') : listFormat().format(blocks.map(blockLabel));
}

const blocksOf = (p: ServerPick): readonly Block[] | undefined => (p.provider === 'custom' ? undefined : serverOf(p)?.blocks);

/**
 * Why the servers may let blocked sites through, if they can: with all asked
 * at once whichever answers first wins, so any difference shows; with
 * backups only what the main server blocks and a backup doesn't.
 */
export function filterWarning(picks: readonly ServerPick[], use: BackupUse): string | undefined {
  const [main, ...rest] = picks;
  if (main === undefined || rest.length === 0) return undefined;
  const a = blocksOf(main);
  if (use === 'parallel') {
    const all = picks.map(blocksOf);
    const two = picks.length === 2;
    if (all.some((b) => b === undefined))
      return two
        ? tx('dns', 'filter.checkBoth')
        : tx('dns', 'upstreams.checkThatAllServersBlockTheSame', { length: String(picks.length) });
    if (all.every((b) => b !== undefined && a !== undefined && sameBlocks(a, b))) return undefined;
    const each = picks
      .map((p, i) => tx('dns', 'filter.entry', { server: serverLabel(p), blocks: blockList(all[i] ?? []) }))
      .join(', ');
    return tx('dns', two ? 'filter.parallelBoth' : 'filter.parallelAll', { each });
  }
  // the main server blocks nothing: no backup lets more through
  if (a?.length === 0) return undefined;
  const unknown = a === undefined ? rest : rest.filter((p) => blocksOf(p) === undefined);
  const out: string[] = [];
  if (unknown.length > 0) {
    const one = unknown.length === 1;
    out.push(
      tx('dns', one ? 'filter.checkBackup' : 'filter.checkBackups', {
        backup: joinNames(unknown.map(serverLabel)),
        main: serverLabel(main),
      }),
    );
  }
  if (a !== undefined)
    for (const p of rest) {
      const b = blocksOf(p);
      if (b === undefined) continue;
      const missing = a.filter((x) => !b.includes(x));
      if (missing.length > 0)
        out.push(
          tx('dns', 'filter.fallback', {
            main: serverLabel(main),
            missing: blockList(missing),
            backup: serverLabel(p),
            count: missing.length,
          }),
        );
    }
  return out.length === 0 ? undefined : out.join(' ');
}

/** One server, or several: all asked at once ('parallel', "Fastest"), or the rest only when the first fails ('fallback'). */
export type Pair = 'one' | BackupUse;

/**
 * Plain DNS: the addresses dnsmasq forwards to, for the servers in order.
 * One server: all its provider's addresses (or the custom list); several:
 * each's first IPv4 and IPv6 address, the main one's first (dnsmasq's
 * strictorder asks them in that order, allservers all at once).
 */
export function plainServers(picks: readonly ServerPick[]): string[] {
  const all = (p: ServerPick): string[] => {
    if (p.provider === 'custom') return splitList(p.custom);
    const s = serverOf(p);
    return [...(s?.v4 ?? []), ...(s?.v6 ?? [])];
  };
  const firsts = (p: ServerPick): string[] => {
    if (p.provider === 'custom') return splitList(p.custom);
    const s = serverOf(p);
    return [s?.v4[0], s?.v6[0]].filter((x): x is string => x !== undefined);
  };
  const [main] = picks;
  if (main === undefined) return [];
  return picks.length === 1 ? all(main) : [...new Set(picks.flatMap(firsts))];
}

/** A server's name in a sentence: its provider, with the server's name unless it's the provider's first ("Cloudflare", "Cloudflare Family"); a custom one's host. */
export function shortName(pick: ServerPick): string {
  if (pick.provider === 'custom') return customName(pick.custom) ?? tx('dns', 'server.custom.short');
  const s = serverOf(pick);
  const p = providers[pick.provider];
  return s === undefined || s.name === p.servers[0].name ? p.label : `${p.label} ${s.name}`;
}

/**
 * A good next server beside `main`: another provider's (none of `taken`) that
 * filters the same and checks DNSSEC, in the DNS page's order; else the first
 * such provider's closest server.
 */
export function suggestBackup(
  main: ServerPick,
  taken: readonly (ProviderId | 'custom')[] = [],
): { provider: ProviderId; server: string } {
  const blocks = main.provider === 'custom' ? [] : (serverOf(main)?.blocks ?? []);
  const ids = Object.keys(providers) as ProviderId[];
  const others = ids.filter((id) => id !== main.provider && !taken.includes(id));
  for (const id of others) {
    const same = providers[id].servers.find((s: DnsServer) => s.dnssec && sameBlocks(s.blocks, blocks));
    if (same !== undefined) return { provider: id, server: same.name };
  }
  const first = others[0] ?? ids.find((id) => id !== main.provider) ?? 'cloudflare';
  return { provider: first, server: matchingServer(first, blocks) };
}

/** What happens to a lookup, in a sentence: the DNS page's summary; `picks`, the servers in order; `proto`, the encryption type chosen. */
export function describe(mode: 'auto' | 'static' | 'encrypted', picks: readonly ServerPick[], pair: Pair, proto: Proto): string {
  if (mode === 'auto') return tx('dns', 'describe.auto');
  const used = pair === 'one' ? picks.slice(0, 1) : picks;
  const carrier = mode === 'encrypted' ? carrierOf(used, proto) : undefined;
  const how =
    mode === 'encrypted'
      ? carrier === undefined
        ? tx('dns', 'upstreams.encrypted')
        : tx('dns', 'upstreams.encryptedOver', { carrier })
      : tx('dns', 'upstreams.unencrypted');
  const [main, ...rest] = used;
  const a = main === undefined ? '' : shortName(main);
  if (rest.length === 0) return tx('dns', 'upstreams.lookupsGoTo', { how, a });
  const others = rest.map(shortName);
  if (pair === 'parallel') return tx('dns', 'upstreams.eachLookupGoesToAtOnceThe', { how, value: joinNames([a, ...others]) });
  if (others.length === 1)
    return tx('dns', 'upstreams.lookupsGoToAndToOnlyWhen', {
      how,
      a,
      value: others[0] ?? '',
      a2: a,
      value2: mode === 'encrypted' ? tx('dns', 'upstreams.failsOrIsSlow') : tx('dns', 'upstreams.doesntAnswer'),
    });
  // dnsproxy asks its fallbacks all at once; dnsmasq's strictorder one after another
  return mode === 'encrypted'
    ? tx('dns', 'upstreams.lookupsGoToAndToAtOnce', { how, a, value: joinNames(others), a2: a })
    : tx('dns', 'upstreams.lookupsGoToWhenItDoesntAnswer', { how, a, value: others.join(tx('dns', 'upstreams.then')) });
}

/**
 * When a server after the first can't use the chosen encryption type: which
 * ones fall back to DNS over HTTPS ("Google doesn't offer DNS over QUIC, so
 * it uses DNS over HTTPS"). Undefined when all can, or when the main one is
 * custom (a custom address says its own type, and the type is then the
 * custom main server's); custom ones say their own.
 */
export function protoNote(picks: readonly ServerPick[], proto: Proto): string | undefined {
  const [main, ...rest] = picks;
  if (main === undefined || main.provider === 'custom') return undefined;
  const lacking = rest.filter((p) => {
    if (p.provider === 'custom') return false;
    const server = serverOf(p);
    return server !== undefined && urlFor(server, proto) === undefined;
  });
  if (lacking.length === 0) return undefined;
  const name = (p: Proto): string => protoLabels[p].replace(/ \(.*\)$/, '');
  return lacking.length === 1
    ? tx('dns', 'upstreams.doesntOfferSoItUses', {
        value: shortName(lacking[0] ?? main),
        value2: name(proto),
        value3: name('doh'),
      })
    : tx('dns', 'upstreams.dontOfferSoTheyUse', {
        value: joinNames(lacking.map(shortName)),
        value2: name(proto),
        value3: name('doh'),
      });
}

/** A server's description and whether it checks DNSSEC, for its field's hint. */
export function serverHint(server: DnsServer): string {
  const description = tx('dns', server.description);
  return server.dnssec ? tx('dns', 'server.hint.dnssec', { description }) : tx('dns', 'server.hint.noDnssec', { description });
}

/** When the main server doesn't check DNSSEC (the router doesn't either): what that means. */
export function dnssecWarning(main: ServerPick): string | undefined {
  if (main.provider === 'custom' || serverOf(main)?.dnssec !== false) return undefined;
  return tx('dns', 'dnssec.main', { server: serverLabel(main) });
}

/** When a server after the first doesn't check DNSSEC: when its answers are used unchecked. */
export function backupDnssecWarning(others: readonly ServerPick[], use: BackupUse): string | undefined {
  const bad = others.filter((p) => p.provider !== 'custom' && serverOf(p)?.dnssec === false);
  if (bad.length === 0) return undefined;
  const one = bad.length === 1;
  const server = joinNames(bad.map(serverLabel));
  if (use !== 'parallel') return tx('dns', one ? 'dnssec.backupFallback' : 'dnssec.backupsFallback', { server });
  if (others.length === 1) return tx('dns', 'dnssec.backupParallel', { server });
  return tx('dns', one ? 'dnssec.oneOfMany' : 'dnssec.many', { server });
}

/** How long an answer may still be given out after it expires, in hours: the choices, and dnsproxy's default. */
export const KEEP_HOURS = ['1', '6', '12', '24', '48'] as const;
export const DEFAULT_KEEP_HOURS = '12';

/** dnsproxy's optimistic_max_age ("12h", "720m") in whole hours; its default when unset or not whole hours. */
export function keepHoursOf(duration: string | undefined): string {
  const m = /^([0-9]+)(h|m)$/.exec(duration?.trim() ?? '');
  if (m === null) return DEFAULT_KEEP_HOURS;
  const n = Number(m[1]);
  const hours = m[2] === 'h' ? n : n % 60 === 0 ? n / 60 : 0;
  return hours > 0 ? String(hours) : DEFAULT_KEEP_HOURS;
}

/** dnsmasq's use_stale_cache (seconds) in the same whole hours; the default for anything else, such as 0, which LuCI could set for "for ever". */
export function staleHoursOf(seconds: string | undefined): string {
  const hours = Number(seconds) / 3600;
  return keepHoursOf(Number.isInteger(hours) ? `${String(hours)}h` : undefined);
}
