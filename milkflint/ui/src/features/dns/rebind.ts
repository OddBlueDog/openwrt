// The exceptions to rebinding protection: domains whose names may point at
// addresses inside the network (dnsmasq's rebind_domain, "/plex.direct/").
// Each covers every name under it. Entries the field can't hold are kept as
// they are, and shown beside it.
import { LIST_GAP, parseSites, validHost } from '@/lib/hostnames';

/** What dnsmasq holds now. */
export interface RebindData {
  /** rebind_domain's entries, as written. */
  entries: string[];
  /** dnsmasq's servers: Tailscale's forward for its own names is among them. */
  servers: string[];
}

/**
 * An entry's parts, as dnsmasq splits it: "/a.example/b.example/" is two,
 * with or without the slashes at its ends. An empty part stands for every
 * name without a dot: "/" is one, "//a.example/" has one beside its domain.
 */
const partsOf = (entry: string): string[] =>
  entry
    .trim()
    .replace(/^\//, '')
    .replace(/\/$/, '')
    .split('/')
    .map((p) => p.trim().toLowerCase());

/** An entry's domains, if the field can hold them all; none for one it can't ("/home/", "/", "//a.example/"). */
const domainsOf = (entry: string): string[] => {
  const parts = partsOf(entry);
  return parts.every(validHost) ? parts : [];
};

/** Tailscale's own domain, which it adds here itself beside its forward ("/tail1234.ts.net/100.100.100.100"). */
const tailnet = (servers: readonly string[]): string[] =>
  servers.flatMap((s) => {
    const m = /^\/([^/]+)\/100\.100\.100\.100$/.exec(s);
    return m?.[1] === undefined ? [] : [m[1].toLowerCase()];
  });

/**
 * The hosts of one entry as typed, undefined for each that isn't a domain. A
 * whole address gives its host, and an entry as dnsmasq has it each of its
 * domains. In "a.example/b.example" what follows the slash could be a path
 * or a second domain, so it's neither: the field asks rather than guess.
 */
function hostsIn(typed: string): (string | undefined)[] {
  if (typed.startsWith('/')) return partsOf(typed).map((p) => parseSites(p, 1).sites[0]);
  const url = /^[a-z][a-z0-9+.-]*:\/\//i.test(typed);
  return [!url && /\/./.test(typed) ? undefined : parseSites(typed, 1).sites[0]];
}

/** The domains typed into the field, each once, and what isn't one, as typed. */
export function parseExceptions(text: string): { sites: string[]; bad: string[] } {
  const sites = new Set<string>();
  const bad: string[] = [];
  for (const typed of text.split(LIST_GAP)) {
    if (typed === '') continue;
    const hosts = hostsIn(typed);
    if (hosts.includes(undefined)) bad.push(typed);
    else for (const h of hosts) if (h !== undefined) sites.add(h);
  }
  return { sites: [...sites], bad };
}

/** The entries in force that the field can't hold, as written. */
export const otherExceptions = (entries: readonly string[]): string[] => entries.filter((e) => domainsOf(e).length === 0);

/** Whether an entry lets through every name without a dot, too. */
export const coversDotless = (entry: string): boolean => partsOf(entry).includes('');

/** The field's text for what's saved: Tailscale's own is left out. */
export function exceptionsText({ entries, servers }: RebindData): string {
  const own = tailnet(servers);
  return [...new Set(entries.flatMap(domainsOf))].filter((d) => !own.includes(d)).join(', ');
}

/**
 * The entries for the domains in the field, a new domain in one of its own.
 * An entry with a domain taken out is split up, and Tailscale's own domain
 * stays if it was there, as the field doesn't show it. Nothing changes while
 * the field has anything wrong in it.
 */
export function exceptionEntries({ entries, servers }: RebindData, text: string): string[] {
  const { sites, bad } = parseExceptions(text);
  if (bad.length > 0) return entries;
  const saved = entries.flatMap(domainsOf);
  const stay = new Set([...tailnet(servers).filter((d) => saved.includes(d)), ...sites]);
  const kept = entries.filter((e) => domainsOf(e).every((d) => stay.has(d)));
  const there = new Set(kept.flatMap(domainsOf));
  return [...kept, ...[...stay].filter((d) => !there.has(d)).map((d) => `/${d}/`)];
}
