import { dateTimeFormat, listFormat } from '@/i18n/intl';
import { tx } from '@/i18n/core';
// The firewall's configuration (fw4, /etc/config/firewall) as the Firewall
// page shows it: zones and what may go between them, port forwards, traffic
// rules and NAT, each read from its UCI section. Edits set or unset only the
// options the page shows, so anything else in a section (set in LuCI or by
// hand) stays as it was, and sections the page doesn't show (IP sets,
// includes, helpers) are never touched. fw4's own defaults are mirrored
// here: a zone's policies fall back to the global ones, which fall back to
// drop; rules and port forwards are TCP and UDP unless they say otherwise.
import { devctlPart } from '../device-control/names';
import { isIpv4, isPortOrRange } from '@/lib/schemas';
import { bool, type Change, list, type Section, str } from '@/lib/api/uci';
import { activeZone, fw4Enabled } from '@/lib/api/zones';
import { BLOCK_DOT, INTERCEPT_SECTIONS } from '../dns/intercept';
import type { FeatureId } from '../ids';
import { OVPN, SERVER, SERVER_FIREWALL } from '../remote-access/sections';
import { isTailscaleSection, TAILSCALE } from '../tailscale/sections';
import { isTunnelName, SHARED_FIREWALL, TUNNEL_META_TYPE, tunnelOfSection } from '../vpn-client/sections';
import { defaultExtraLabel, EXTRA_IDS, extraFirewallSections, extraLabels, extraPage, isExtraNetwork } from '../networks';

export type Policy = 'ACCEPT' | 'REJECT' | 'DROP';
export type Family = 'any' | 'ipv4' | 'ipv6';

export function toPolicy(value: string | undefined, fallback: Policy): Policy {
  const v = value?.toUpperCase();
  return v === 'ACCEPT' || v === 'REJECT' || v === 'DROP' ? v : fallback;
}

function toFamily(value: string | undefined): Family {
  return value === 'ipv4' || value === 'ipv6' ? value : 'any';
}

export interface Defaults {
  section: string | undefined;
  input: Policy;
  output: Policy;
  forward: Policy;
  synFlood: boolean;
  /** which option holds it: fw4 reads both, OpenWrt's own config has syn_flood */
  synFloodOption: 'syn_flood' | 'synflood_protect';
  /** synflood_rate as set ("50/second"); unset is fw4's own, SYN_RATE_FW4 */
  synRate: string | undefined;
  dropInvalid: boolean;
  offload: boolean;
  offloadHw: boolean;
}

export interface Zone {
  section: string;
  name: string;
  enabled: boolean;
  networks: string[];
  devices: string[];
  subnets: string[];
  input: Policy;
  output: Policy;
  forward: Policy;
  masq: boolean;
  masq6: boolean;
  mtuFix: boolean;
  family: Family;
}

export interface Forwarding {
  section: string;
  src: string;
  dest: string;
  enabled: boolean;
  family: Family;
}

export interface Schedule {
  start: string | undefined;
  stop: string | undefined;
  /** Mon … Sun; empty: every day */
  weekdays: string[];
}

export interface Rule {
  section: string;
  /** What fw4 calls it in the ruleset (its counters): the name, or @rule[n]. */
  label: string;
  name: string | undefined;
  enabled: boolean;
  /** ACCEPT, REJECT, DROP, or another of fw4's (NOTRACK, MARK, DSCP, HELPER) */
  target: string;
  /** undefined: the router itself (traffic it sends); '*': any zone */
  src: string | undefined;
  /** undefined: the router itself (traffic to it); '*': any zone */
  dest: string | undefined;
  srcIp: string[];
  srcMac: string[];
  /** A device exception set, or a custom match kept in extra. */
  ipset?: string | string[];
  srcPort: string[];
  destIp: string[];
  destPort: string[];
  /** lower case; ['all'] for any protocol */
  proto: string[];
  icmpTypes: string[];
  family: Family;
  /** a rate limit, e.g. 1000/sec */
  limit: string | undefined;
  schedule: Schedule | undefined;
  /** options this page doesn't edit (kept as they are) */
  extra: string[];
}

export interface Redirect {
  section: string;
  label: string;
  name: string | undefined;
  enabled: boolean;
  /** DNAT (a port forward) or SNAT */
  target: string;
  src: string | undefined;
  dest: string | undefined;
  srcIp: string[];
  srcDport: string | undefined;
  /** undefined: the router itself */
  destIp: string | undefined;
  destPort: string | undefined;
  proto: string[];
  reflection: boolean;
  /** the zones that reach it by the internet address; none: `dest` alone */
  reflectionZones: string[];
  family: Family;
  extra: string[];
}

export interface NatRule {
  section: string;
  label: string;
  name: string | undefined;
  enabled: boolean;
  /** SNAT, MASQUERADE or ACCEPT (no NAT) */
  target: string;
  /** the zone the traffic leaves through */
  src: string | undefined;
  srcIp: string[];
  destIp: string[];
  destPort: string | undefined;
  proto: string[];
  snatIp: string | undefined;
  snatPort: string | undefined;
  family: Family;
  extra: string[];
}

export interface FirewallConfig {
  /** every section, in file order */
  order: string[];
  defaults: Defaults;
  zones: Zone[];
  forwardings: Forwarding[];
  rules: Rule[];
  redirects: Redirect[];
  nats: NatRule[];
  /** sections this page leaves to LuCI */
  ipsets: number;
  includes: number;
  /** what MilkFlint's other pages call some zones: a guest network's label */
  labels: Partial<Record<string, string>>;
}

const RULE_OPTIONS = [
  'name',
  'enabled',
  'target',
  'src',
  'dest',
  'src_ip',
  'src_mac',
  'src_port',
  'dest_ip',
  'dest_port',
  'proto',
  'icmp_type',
  'family',
  'limit',
  'limit_burst',
  'log',
  'start_time',
  'stop_time',
  'weekdays',
];
const REDIRECT_OPTIONS = [
  'name',
  'enabled',
  'target',
  'src',
  'dest',
  'src_ip',
  'src_dport',
  'dest_ip',
  'dest_port',
  'proto',
  'reflection',
  'reflection_zone',
  'family',
];
const NAT_OPTIONS = [
  'name',
  'enabled',
  'target',
  'src',
  'src_ip',
  'dest_ip',
  'dest_port',
  'proto',
  'snat_ip',
  'snat_port',
  'family',
];

function extraOptions(s: Section, known: readonly string[]): string[] {
  return Object.keys(s).filter((k) => !k.startsWith('.') && !known.includes(k));
}

const PROTO_NAMES: ReadonlyMap<string, readonly string[]> = new Map([
  ['tcpudp', ['tcp', 'udp']],
  ['6', ['tcp']],
  ['17', ['udp']],
  ['any', ['all']],
  ['*', ['all']],
]);

/** Protocols by the names the pages use, for every way fw4 takes TCP, UDP and any protocol ("tcpudp" was fw3's). */
export function protoNames(proto: readonly string[]): string[] {
  return [...new Set(proto.map((p) => p.toLowerCase()).flatMap((p) => PROTO_NAMES.get(p) ?? [p]))];
}

function protocols(s: Section, fallback: string[]): string[] {
  const p = protoNames(list(s, 'proto'));
  if (p.length === 0) return fallback;
  return p.includes('all') ? ['all'] : p;
}

/** fw4's name for a section without one: @rule[2] for the third anonymous-or-not rule. */
function labelOf(s: Section, index: number): string {
  return str(s, 'name') ?? (s['.anonymous'] === true ? `@${s['.type']}[${String(index)}]` : s['.name']);
}

/** `milkflint` (/etc/config/milkflint) has the guest and VLAN networks' labels, for their zones' titles. */
export function parseFirewall(sections: readonly Section[], milkflint: readonly Section[] = []): FirewallConfig {
  const d = sections.find((s) => s['.type'] === 'defaults');
  const defaults: Defaults = {
    section: d?.['.name'],
    input: toPolicy(str(d, 'input'), 'DROP'),
    output: toPolicy(str(d, 'output'), 'DROP'),
    forward: toPolicy(str(d, 'forward'), 'DROP'),
    synFlood: bool(d, 'synflood_protect', bool(d, 'syn_flood')),
    synFloodOption: str(d, 'synflood_protect') !== undefined ? 'synflood_protect' : 'syn_flood',
    synRate: str(d, 'synflood_rate'),
    dropInvalid: bool(d, 'drop_invalid'),
    offload: bool(d, 'flow_offloading'),
    offloadHw: bool(d, 'flow_offloading_hw'),
  };
  const count = new Map<string, number>();
  const next = (type: string): number => {
    const n = count.get(type) ?? 0;
    count.set(type, n + 1);
    return n;
  };
  const cfg: FirewallConfig = {
    order: sections.map((s) => s['.name']),
    defaults,
    zones: [],
    forwardings: [],
    rules: [],
    redirects: [],
    nats: [],
    ipsets: 0,
    includes: 0,
    labels: {
      ...extraLabels(milkflint),
      // the VPN tunnels' names, for their zones
      ...Object.fromEntries(
        milkflint.flatMap((s) => {
          const label = s['.type'] === TUNNEL_META_TYPE ? str(s, 'label') : undefined;
          return label === undefined ? [] : [[s['.name'], label]];
        }),
      ),
    },
  };
  for (const s of sections) {
    const index = next(s['.type']);
    const section = s['.name'];
    const enabled = fw4Enabled(s);
    const family = toFamily(str(s, 'family'));
    switch (s['.type']) {
      case 'zone': {
        const name = str(s, 'name');
        if (name === undefined) break;
        cfg.zones.push({
          section,
          name,
          enabled: activeZone(s),
          networks: list(s, 'network'),
          devices: list(s, 'device'),
          subnets: list(s, 'subnet'),
          input: toPolicy(str(s, 'input'), defaults.input),
          output: toPolicy(str(s, 'output'), defaults.output),
          forward: toPolicy(str(s, 'forward'), defaults.forward),
          masq: bool(s, 'masq'),
          masq6: bool(s, 'masq6'),
          mtuFix: bool(s, 'mtu_fix'),
          family,
        });
        break;
      }
      case 'forwarding': {
        const src = str(s, 'src');
        const dest = str(s, 'dest');
        if (src !== undefined && dest !== undefined) cfg.forwardings.push({ section, src, dest, enabled, family });
        break;
      }
      case 'rule': {
        const start = str(s, 'start_time');
        const stop = str(s, 'stop_time');
        const weekdays = list(s, 'weekdays');
        cfg.rules.push({
          section,
          label: labelOf(s, index),
          name: str(s, 'name'),
          enabled,
          target: (str(s, 'target') ?? 'DROP').toUpperCase(),
          src: str(s, 'src'),
          dest: str(s, 'dest'),
          srcIp: list(s, 'src_ip'),
          srcMac: list(s, 'src_mac').map((m) => m.toLowerCase()),
          ...(s['ipset'] === undefined ? {} : { ipset: s['ipset'] }),
          srcPort: list(s, 'src_port'),
          destIp: list(s, 'dest_ip'),
          destPort: list(s, 'dest_port'),
          proto: protocols(s, ['tcp', 'udp']),
          icmpTypes: list(s, 'icmp_type'),
          family,
          limit: str(s, 'limit'),
          schedule: start === undefined && stop === undefined && weekdays.length === 0 ? undefined : { start, stop, weekdays },
          extra: extraOptions(s, RULE_OPTIONS),
        });
        break;
      }
      case 'redirect':
        cfg.redirects.push({
          section,
          label: labelOf(s, index),
          name: str(s, 'name'),
          enabled,
          target: (str(s, 'target') ?? 'DNAT').toUpperCase(),
          src: str(s, 'src'),
          dest: str(s, 'dest'),
          srcIp: list(s, 'src_ip'),
          srcDport: str(s, 'src_dport'),
          destIp: str(s, 'dest_ip'),
          destPort: str(s, 'dest_port'),
          proto: protocols(s, ['tcp', 'udp']),
          reflection: bool(s, 'reflection', true),
          reflectionZones: list(s, 'reflection_zone'),
          family,
          extra: extraOptions(s, REDIRECT_OPTIONS),
        });
        break;
      case 'nat':
        cfg.nats.push({
          section,
          label: labelOf(s, index),
          name: str(s, 'name'),
          enabled,
          target: (str(s, 'target') ?? 'MASQUERADE').toUpperCase(),
          src: str(s, 'src'),
          srcIp: list(s, 'src_ip'),
          destIp: list(s, 'dest_ip'),
          destPort: str(s, 'dest_port'),
          proto: protocols(s, ['all']),
          snatIp: str(s, 'snat_ip'),
          snatPort: str(s, 'snat_port'),
          family,
          extra: extraOptions(s, NAT_OPTIONS),
        });
        break;
      case 'ipset':
        cfg.ipsets++;
        break;
      case 'include':
        cfg.includes++;
        break;
      default:
        break;
    }
  }
  return cfg;
}

// ---- Zones in plain words ----

/** Whether a zone is the internet side: OpenWrt's wan zone, or one covering wan/wan6. */
export function isInternetZone(z: Zone): boolean {
  return z.name === 'wan' || z.networks.includes('wan') || z.networks.includes('wan6');
}

/** The internet zone the page's simple settings work on. */
export function wanZone(cfg: FirewallConfig): Zone | undefined {
  const active = cfg.zones.filter((z) => z.enabled);
  return active.find((z) => z.name === 'wan') ?? active.find(isInternetZone);
}

export function lanZone(cfg: FirewallConfig): Zone | undefined {
  const active = cfg.zones.filter((z) => z.enabled);
  return active.find((z) => z.name === 'lan') ?? active.find((z) => z.networks.includes('lan'));
}

/** What the pages call the networks they all know by name (Interfaces & devices too). */
export const zoneTitles: Readonly<Record<string, string>> = {
  get wan(): string {
    return tx('firewall', 'zone.title.wan');
  },
  get lan(): string {
    return tx('firewall', 'zone.title.lan');
  },
  get [SERVER](): string {
    return tx('firewall', 'model.remoteAccessWireGuard');
  },
  get [OVPN](): string {
    return tx('firewall', 'model.remoteAccessOpenVPN');
  },
  [TAILSCALE]: 'Tailscale',
};

/** "Internet", "Home network", a guest or VLAN network's label ("Guests", "Cameras"), or the zone's own name. */
export function zoneTitle(name: string, cfg: FirewallConfig): string {
  if (isExtraNetwork(name)) return cfg.labels[name] ?? defaultExtraLabel(name);
  // a VPN tunnel: the name its page gave it
  if (isTunnelName(name)) return cfg.labels[name] === undefined ? 'VPN' : `VPN: ${cfg.labels[name]}`;
  return Object.hasOwn(zoneTitles, name) ? (zoneTitles[name] ?? name) : name;
}

/** The zone as part of a sentence: "the internet", "your home network". */
export function zonePhrase(name: string | undefined, end: 'src' | 'dest', cfg: FirewallConfig): string {
  if (name === undefined) return tx('firewall', 'zone.phrase.router');
  if (name === '*') return end === 'src' ? tx('firewall', 'zone.phrase.anySrc') : tx('firewall', 'zone.phrase.anyDest');
  if (name === 'wan') return tx('firewall', 'zone.phrase.wan');
  if (name === 'lan') return tx('firewall', 'zone.phrase.lan');
  if (isExtraNetwork(name)) return zoneTitle(name, cfg);
  if (name === SERVER || name === OVPN) return tx('firewall', 'zone.phrase.remoteAccess');
  if (name === TAILSCALE) return tx('firewall', 'model.yourTailnet');
  if (isTunnelName(name))
    return cfg.labels[name] === undefined
      ? tx('firewall', 'zone.phrase.vpn')
      : tx('firewall', 'model.theVPN', { value: cfg.labels[name] });
  return tx('firewall', 'zone.phrase.other', { name });
}

// ---- Rules in plain words ----

// A LuCI or custom rule can have any name. Never fold an open TCP port
// under “Allow-Ping”, or call the router closed because of that name.
interface StandardRule {
  proto: string;
  family?: Family;
  dest?: string;
  port?: string;
  description: () => string;
}

const standardRules = new Map<string, StandardRule>([
  ['Allow-DHCP-Renew', { proto: 'udp', port: '68', family: 'ipv4', description: () => tx('firewall', 'builtIn.dhcpRenew') }],
  ['Allow-Ping', { proto: 'icmp', family: 'ipv4', description: () => tx('firewall', 'builtIn.ping') }],
  ['Allow-IGMP', { proto: 'igmp', family: 'ipv4', description: () => tx('firewall', 'builtIn.igmp') }],
  ['Allow-DHCPv6', { proto: 'udp', port: '546', family: 'ipv6', description: () => tx('firewall', 'builtIn.dhcpv6') }],
  ['Allow-MLD', { proto: 'icmp', family: 'ipv6', description: () => tx('firewall', 'builtIn.mld') }],
  ['Allow-ICMPv6-Input', { proto: 'icmp', family: 'ipv6', description: () => tx('firewall', 'builtIn.icmpv6Input') }],
  [
    'Allow-ICMPv6-Forward',
    { proto: 'icmp', family: 'ipv6', dest: '*', description: () => tx('firewall', 'builtIn.icmpv6Forward') },
  ],
  ['Allow-IPSec-ESP', { proto: 'esp', dest: 'lan', description: () => tx('firewall', 'builtIn.ipsecEsp') }],
  ['Allow-ISAKMP', { proto: 'udp', dest: 'lan', port: '500', description: () => tx('firewall', 'builtIn.isakmp') }],
]);

export function builtInRule(r: Rule): StandardRule | undefined {
  if (r.name === undefined || r.src !== 'wan' || r.target !== 'ACCEPT' || r.schedule !== undefined) return undefined;
  const expected = standardRules.get(r.name);
  if (
    expected === undefined ||
    r.dest !== expected.dest ||
    r.proto.length !== 1 ||
    r.proto[0] !== expected.proto ||
    r.destPort.length > 1 ||
    r.destPort[0] !== expected.port ||
    r.family !== (expected.family ?? 'any')
  )
    return undefined;
  return expected;
}

const CLIENT_PAGE = {
  page: 'vpn-client',
  get title(): string {
    return tx('firewall', 'model.sendThroughAVPN');
  },
} as const;

/** Sections another MilkFlint page made and keeps up. */
export const managedBy: Record<string, { page: FeatureId; title: string }> = {
  // every guest and VLAN network's zone, forwardings and rules
  ...Object.fromEntries(EXTRA_IDS.flatMap((id) => extraFirewallSections(id).map((section) => [section, extraPage(id)] as const))),
  // the DNS page's intercept, one per zone, and its block on devices' own DNS over TLS and QUIC
  ...Object.fromEntries([...INTERCEPT_SECTIONS, BLOCK_DOT].map((section) => [section, { page: 'dns', title: 'DNS' }])),
  // the VPN pages' zones, open port, forwardings, marks and kill switch
  ...Object.fromEntries(
    SERVER_FIREWALL.map((section) => [
      section,
      {
        page: 'remote-access',
        get title(): string {
          return tx('firewall', 'zone.title.remoteAccess');
        },
      },
    ]),
  ),
  ...Object.fromEntries(SHARED_FIREWALL.map((section) => [section, CLIENT_PAGE])),
};

/**
 * Which page made a section and keeps it up: the fixed ones above, and
 * Device control's (its people's rules and the sections they share, known
 * by their devctl_ names).
 */
export function managerOf(section: string): { page: FeatureId; title: string } | undefined {
  return (
    (Object.hasOwn(managedBy, section) ? managedBy[section] : undefined) ??
    // each VPN tunnel's zone, forwardings, marks and kill switch, known by its name
    (tunnelOfSection(section) === undefined ? undefined : CLIENT_PAGE) ??
    (isTailscaleSection(section) ? { page: 'tailscale', title: 'Tailscale' } : undefined) ??
    (devctlPart(section) === undefined ? undefined : { page: 'device-control', title: tx('firewall', 'model.deviceControl') })
  );
}

/** Names for devices: by MAC (lower case) and by IP. */
export interface Names {
  byMac: ReadonlyMap<string, string>;
  byIp: ReadonlyMap<string, string>;
}

export function verdictLabel(target: string): string {
  switch (target) {
    case 'ACCEPT':
      return tx('firewall', 'ruleSheet.accept');
    case 'REJECT':
      return tx('firewall', 'ruleSheet.reject');
    case 'DROP':
      return tx('firewall', 'ruleSheet.drop');
    default:
      return target;
  }
}

export function ruleVerb(target: string): { verb: string; tone: 'allow' | 'block' | 'other' } {
  switch (target) {
    case 'ACCEPT':
      return { verb: tx('firewall', 'verb.accept'), tone: 'allow' };
    case 'REJECT':
      return { verb: tx('firewall', 'verb.reject'), tone: 'block' };
    case 'DROP':
      return { verb: tx('firewall', 'verb.drop'), tone: 'block' };
    case 'NOTRACK':
      return { verb: tx('firewall', 'verb.notrack'), tone: 'other' };
    case 'MARK':
      return { verb: tx('firewall', 'verb.mark'), tone: 'other' };
    case 'DSCP':
      return { verb: tx('firewall', 'verb.dscp'), tone: 'other' };
    case 'HELPER':
      return { verb: tx('firewall', 'verb.helper'), tone: 'other' };
    default:
      return { verb: target, tone: 'other' };
  }
}

export function protoText(proto: readonly string[]): string {
  if (proto.includes('all')) return tx('firewall', 'proto.all');
  return listFormat().format(proto.map((p) => (p === 'icmpv6' ? 'ICMPv6' : p.toUpperCase())));
}

/** "port 80", "ports 80, 443 and 8000–8010" */
export function portsText(ports: readonly string[]): string {
  const shown = ports.map((p) => p.replace(/[-:]/, '–'));
  const plural = shown.length > 1 || shown.some((p) => p.includes('–'));
  return tx('firewall', 'ports.text', { count: plural ? 'other' : 'one', list: listFormat().format(shown) });
}

export const WEEKDAYS = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'] as const;
type Weekday = (typeof WEEKDAYS)[number];

/** fw4 takes any prefix of a day's name ("mon", "Monday"): back to Mon … Sun. */
export function normalizeDay(day: string): Weekday | undefined {
  const d = day.toLowerCase();
  return WEEKDAYS.find((w) => d.startsWith(w.toLowerCase()));
}

/** fw4 inverts the whole weekday list when it starts with "!". Device
 * control also needs to know whether a rule was inverted or malformed. */
export function parseWeekdays(values: readonly string[]): { days: Weekday[]; invert: boolean; valid: boolean } {
  const invert = values[0]?.startsWith('!') === true;
  const names = values.map((v, i) => (i === 0 && invert ? v.slice(1) : v)).filter((v) => v !== '');
  const set = new Set(names.map(normalizeDay));
  return { days: WEEKDAYS.filter((d) => set.has(d)), invert, valid: !set.has(undefined) };
}

/** Actual days checked in the editor and shown in the rule list. */
export function scheduleDays(values: readonly string[]): Weekday[] {
  const { days, invert } = parseWeekdays(values);
  if (invert) return WEEKDAYS.filter((d) => !days.includes(d));
  return days.length === 0 ? [...WEEKDAYS] : days;
}

export function shortDay(d: string): string {
  const index = WEEKDAYS.findIndex((w) => w === d);
  return index < 0 ? d : dateTimeFormat({ weekday: 'short', timeZone: 'UTC' }).format(Date.UTC(2024, 0, 1 + index));
}

/** Hours matched on each selected day, in seconds from midnight, end exclusive.
 * fw4 includes both ends of a normal range and excludes both on a wrap. */
export function ruleHours(start: number | undefined, stop: number | undefined): { from: number; to: number }[] {
  const from = start ?? 0;
  const end = stop ?? 86399;
  if (from <= end) return [{ from, to: end + 1 }];
  return [
    { from: 0, to: end },
    { from: from + 1, to: 86400 },
  ].filter((s) => s.to > s.from);
}

function timeText(t: string): string {
  return t.replace(/^(\d{1,2}:\d{2}):00$/, '$1');
}

export function scheduleText(s: Schedule | undefined): string | undefined {
  if (s === undefined) return undefined;
  const days = scheduleDays(s.weekdays);
  if (days.length === 0) return tx('firewall', 'schedule.never');
  const dayText =
    days.length === 7
      ? tx('firewall', 'schedule.days.every')
      : days.join(' ') === 'Mon Tue Wed Thu Fri'
        ? tx('firewall', 'schedule.days.weekdays', { first: shortDay('Mon'), last: shortDay('Fri') })
        : days.join(' ') === 'Sat Sun'
          ? tx('firewall', 'schedule.days.weekends')
          : days.map(shortDay).join(', ');
  return tx('firewall', 'schedule.text', { time: scheduleTime(s), days: dayText });
}

export function scheduleTime(s: Schedule): string {
  return s.start !== undefined && s.stop !== undefined
    ? `${timeText(s.start)}–${timeText(s.stop)}`
    : s.start !== undefined
      ? tx('firewall', 'schedule.time.from', { start: timeText(s.start) })
      : s.stop !== undefined
        ? tx('firewall', 'schedule.time.until', { stop: timeText(s.stop) })
        : tx('firewall', 'schedule.time.allDay');
}

// ---- Rules with a meaning of their own ----

/**
 * Whether a rule's destination covers the internet: an internet zone, or any
 * zone ('*'). Only any zone covers what leaves through a VPN tunnel, whose
 * zone is its own.
 */
export function toInternet(dest: string | undefined, cfg: FirewallConfig): boolean {
  return dest === '*' || cfg.zones.some((z) => z.enabled && z.name === dest && isInternetZone(z));
}

/** A rule that keeps one device off the internet (what "Block a device" makes). */
export function isDeviceBlock(r: Rule, cfg: FirewallConfig): boolean {
  return (
    (r.target === 'REJECT' || r.target === 'DROP') &&
    r.srcMac.length === 1 &&
    r.srcIp.length === 0 &&
    r.destIp.length === 0 &&
    r.destPort.length === 0 &&
    toInternet(r.dest, cfg) &&
    r.proto.includes('all')
  );
}

/** A port forward from the internet (DNAT from an internet zone). */
export function isInternetForward(r: Redirect, cfg: FirewallConfig): boolean {
  return r.target === 'DNAT' && cfg.zones.some((z) => z.name === r.src && isInternetZone(z));
}

/** fw4 skips a whole redirect if any of its zone references is absent,
 * including a reflection zone. Keep it available to edit in the table. */
export function activeInternetForward(r: Redirect, cfg: FirewallConfig): boolean {
  if (!r.enabled || r.target !== 'DNAT') return false;
  if (!cfg.zones.some((z) => z.enabled && z.name === r.src && isInternetZone(z))) return false;
  return [r.dest, ...r.reflectionZones].every(
    (name) => name === undefined || name === '*' || cfg.zones.some((z) => z.enabled && z.name === name),
  );
}

/** Forwards every port: a DMZ host. */
export function isDmz(r: Redirect): boolean {
  return r.srcDport === undefined && r.destPort === undefined && r.proto.includes('all');
}

// ---- Writing ----

export type Values = Record<string, string | string[] | undefined>;

// One value given as a one-item list is the same (fw4 reads both); a list
// where a single value is written is not, so a list fw4 refuses is rewritten.
function same(a: string | string[] | undefined, b: string | string[]): boolean {
  if (a === undefined) return false;
  if (typeof a === 'string') return typeof b === 'string' ? a === b : b.length === 1 && b[0] === a;
  if (typeof b === 'string') return false;
  return a.length === b.length && a.every((x, i) => x === b[i]);
}

/**
 * The changes that make `section` hold `values`: options that differ are
 * set, options given as undefined (or an empty list) are unset, and every
 * other option is left alone. No section yet: one is added.
 */
export function editSection(type: string, section: Section | undefined, values: Values): Change[] {
  const set: Record<string, string | string[]> = {};
  const unset: string[] = [];
  for (const [option, value] of Object.entries(values)) {
    if (value === undefined || (Array.isArray(value) && value.length === 0)) {
      if (section?.[option] !== undefined) unset.push(option);
    } else if (!same(section?.[option], value)) {
      set[option] = value;
    }
  }
  if (section === undefined) return [{ op: 'add', config: 'firewall', type, values: set }];
  const changes: Change[] = [];
  if (Object.keys(set).length > 0) changes.push({ op: 'set', config: 'firewall', section: section['.name'], values: set });
  if (unset.length > 0) changes.push({ op: 'unset', config: 'firewall', section: section['.name'], options: unset });
  return changes;
}

/**
 * What an editor was opened on: its form then, and its section now, which is
 * undefined once it has gone. UCI names an unnamed section after its place
 * and contents, so a change to another can rename it. There's nothing to
 * save to then: adding a section instead would leave two.
 */
export interface Opened<F> {
  saved: F;
  section: Section | undefined;
}

/** The options an edit changed. A form can't hold every value as it's stored, so the rest aren't written. */
export function changedValues(values: Values, before: Values): Values {
  return Object.fromEntries(Object.entries(values).filter(([k, v]) => JSON.stringify(v) !== JSON.stringify(before[k])));
}

/** The whole config's order with `section` moved to where `target` is (after it when moving down). */
export function moveTo(current: readonly string[], section: string, target: string): Change {
  const order = current.filter((s) => s !== section);
  const down = current.indexOf(section) < current.indexOf(target);
  order.splice(order.indexOf(target) + (down ? 1 : 0), 0, section);
  return { op: 'order', config: 'firewall', sections: order };
}

// SYN flood protection's rate: new TCP connections each address may open to
// the router itself a second (our fw4 counts every source address on its
// own), with twice that at once, fw4's own ratio.
// Connections through the router aren't counted.
/** fw4's rate when synflood_rate is unset (25/second, 50 at once). */
export const SYN_RATE_FW4 = 25;
/** what MilkFlint sets (its uci-defaults): 200/second, 400 at once */
export const SYN_RATE_MILKFLINT = 200;
export const SYN_RATE_MAX = 10_000;
const SYN_UNITS = [
  ['second', 1],
  ['minute', 60],
  ['hour', 3600],
  ['day', 86_400],
] as const;

/** synflood_rate as fw4 reads it ("50/second", "50/s", "3000/minute", "50") in connections a second; undefined if fw4 wouldn't take it. */
export function synRatePerSecond(value: string | undefined): number | undefined {
  const m = /^(\d+)(?:\/([a-z]+))?$/i.exec(value ?? '');
  if (m === null) return undefined;
  const unit = (m[2] ?? 'second').toLowerCase();
  const u = SYN_UNITS.find(([name]) => name.startsWith(unit));
  return u === undefined ? undefined : Number(m[1]) / u[1];
}

/** The rate field as the page shows it: a whole number a second, or what's set if it's in other units. */
export function synRateText(value: string | undefined): string {
  const n = synRatePerSecond(value);
  return value === undefined ? '' : n !== undefined && Number.isInteger(n) ? String(n) : value;
}

/** The rule in a few words for the zones table: "200/s per address", or what's set if it's in other units. */
export function synRateLabel(value: string | undefined): string {
  const n = synRatePerSecond(value ?? String(SYN_RATE_FW4));
  return n !== undefined && Number.isInteger(n)
    ? tx('firewall', 'synRate.label.perSecond', { n: String(n) })
    : tx('firewall', 'synRate.label.other', { value: value ?? '' });
}

/** Why the field's text isn't a rate the page can set; '' (fw4's own) is one. */
export function synRateError(text: string): string | undefined {
  if (text === '') return undefined;
  if (!/^\d+$/.test(text)) return tx('firewall', 'synRate.error.number');
  const n = Number(text);
  return n < 1 || n > SYN_RATE_MAX ? tx('firewall', 'model.from1ToASecond', { SYN_RATE_MAX: String(SYN_RATE_MAX) }) : undefined;
}

/** The options for the field's text: N a second and 2N at once, or both unset (fw4's own). */
export function synRateValues(text: string): Values {
  if (text === '') return { synflood_rate: undefined, synflood_burst: undefined };
  const n = Number(text);
  return { synflood_rate: `${String(n)}/second`, synflood_burst: String(2 * n) };
}

/** Enabled is fw4's default: unset rather than "1", as LuCI does. */
export function enabledChange(section: string, on: boolean): Change {
  return on
    ? { op: 'unset', config: 'firewall', section, options: ['enabled'] }
    : { op: 'set', config: 'firewall', section, values: { enabled: '0' } };
}

/** fw4's parse_bool: these are false, the rest of what it takes true; unset is on. */
export function fw4Off(s: Section): boolean {
  return ['0', 'off', 'false', 'no'].includes(str(s, 'enabled') ?? '');
}

/**
 * Each section's name in fw4's warnings, in the order given (file order), as
 * fw4's `section_id` makes it: its name, or @type[n] for an anonymous one, n
 * counting that type's sections before it.
 */
export function fw4Ids(sections: readonly Section[]): string[] {
  const seen = new Map<string, number>();
  return sections.map((s) => {
    const n = seen.get(s['.type']) ?? 0;
    seen.set(s['.type'], n + 1);
    return s['.anonymous'] === true ? `@${s['.type']}[${String(n)}]` : s['.name'];
  });
}

/**
 * fw4's check's warnings less those about sections that are turned off:
 * fw4 reads a section's options before it looks at `enabled`, so a
 * forwarding or rule into a zone that is itself off ("Section wg_out_lan
 * option 'dest' specifies invalid value 'wg_out'", from a VPN tunnel that's
 * off) is "skipped due to invalid options" though it would be skipped
 * anyway.
 */
export function liveWarnings(warnings: readonly string[], sections: readonly Section[]): string[] {
  const ids = fw4Ids(sections);
  const off = new Set(sections.flatMap((s, i) => (fw4Off(s) ? [ids[i] ?? ''] : [])));
  return warnings.filter((w) => {
    const id = /^Section (\S+)/.exec(w)?.[1];
    return id === undefined || !off.has(id);
  });
}

/**
 * What the Firewall page shows of `fw4 check`'s output (`sections`: the
 * firewall config it checked): its warnings, less its note on includes, the
 * sections that are just turned off and what it says of their options; and
 * nft's error when the ruleset fails its check (`code` not 0).
 */
export function fw4Warnings(output: string, code: number, sections: readonly Section[]): string[] {
  const lines = output.split('\n').map((l) => l.trim());
  const warnings = liveWarnings(
    lines
      .filter(
        (l) => l.startsWith('[!]') && !l.includes('Automatically including') && !l.endsWith('is disabled, ignoring section'),
      )
      .map((l) => l.replace(/^\[!\]\s*/, '')),
    sections,
  );
  if (code !== 0)
    warnings.push(
      tx('firewall', 'model.theRulesetFailsNftablesCheck', {
        value: lines.filter((l) => l !== '').at(-1) ?? tx('firewall', 'warnings.noDetails'),
      }),
    );
  return warnings;
}

/** What still names a zone, which fw4 skips once the zone is gone (the user is told before deleting). */
export function zoneUsers(cfg: FirewallConfig, name: string): string[] {
  return [
    ...cfg.rules.filter((r) => r.src === name || r.dest === name).map((r) => r.label),
    ...cfg.redirects.filter((r) => [r.src, r.dest, ...r.reflectionZones].includes(name)).map((r) => r.label),
    ...cfg.nats.filter((r) => r.src === name).map((r) => r.label),
  ];
}

// ---- Checking what's typed ----

/** An IPv4 or IPv6 address, optionally with /prefix (what fw4 takes for src_ip and dest_ip). */
export function isAddress(v: string): boolean {
  const [ip = '', prefix, more] = v.split('/');
  if (more !== undefined) return false;
  const v4 = isIpv4(ip);
  const v6 = !v4 && /^[0-9a-f:.]+$/i.test(ip) && ip.includes(':') && ip.split('::').length <= 2;
  if (!v4 && !v6) return false;
  if (prefix === undefined) return true;
  return /^\d{1,3}$/.test(prefix) && Number(prefix) <= (v4 ? 32 : 128);
}

export { isIpv4, isMac } from '@/lib/schemas';

/** A port or range (8000-8010, as fw4 also takes 8000:8010); undefined when fine. */
export function portError(value: string): string | undefined {
  return isPortOrRange(value) ? undefined : tx('firewall', 'port.error');
}

/** Two port ranges ("25565", "8000-8010") overlap. */
export function portsOverlap(a: string, b: string): boolean {
  const range = (p: string): [number, number] => {
    const [x = '0', y] = p.split(/[-:]/);
    return [Number(x), Number(y ?? x)];
  };
  const [a1, a2] = range(a);
  const [b1, b2] = range(b);
  return a1 <= b2 && b1 <= a2;
}

export function protosOverlap(a: readonly string[], b: readonly string[]): boolean {
  return a.includes('all') || b.includes('all') || a.some((p) => b.includes(p));
}

// ---- What nftables can load ----
// fw4 renders the config and nft loads it in one go: one value nft refuses
// and none of it loads.

const bytes = (s: string): number => new TextEncoder().encode(s).length;

/**
 * A name fw4 can write into its nft comment, "!fw4: <name>": nftables takes
 * up to 128 bytes there (accents and symbols take two or more), and no
 * control characters.
 */
export function isShortName(name: string): boolean {
  const n = name.trim();
  return n !== '' && n.length <= 50 && !/\p{Cc}/u.test(n) && bytes(`!fw4: ${n}`) <= 128;
}

/** A name dnsmasq can give a device, as the Clients page allows. */
export function isLocalName(name: string): boolean {
  return /^[A-Za-z0-9-]{1,63}$/.test(name);
}

/**
 * What's wrong with a rule's log option as fw4 writes it out: "1" (on, true,
 * yes) logs with the rule's name as the prefix, "0" (off, false, no) doesn't
 * log, anything else is the prefix itself. nftables takes up to 127 bytes
 * and no "$", which it reads as a variable.
 */
export function logPrefixError(log: string, name: string): string | undefined {
  const v = log.trim();
  const prefix = ['1', 'on', 'true', 'yes'].includes(v)
    ? `${name.trim()}: `
    : ['', '0', 'off', 'false', 'no'].includes(v)
      ? ''
      : v;
  if (prefix.includes('$')) return prefix === v ? tx('firewall', 'log.error.dollar') : tx('firewall', 'log.error.nameDollar');
  if (/\p{Cc}/u.test(prefix) || bytes(prefix) > 127) return tx('firewall', 'log.error.long');
  return undefined;
}
