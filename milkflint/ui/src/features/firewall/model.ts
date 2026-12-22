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

function protocols(s: Section, fallback: string[]): string[] {
  const p = list(s, 'proto').map((x) => x.toLowerCase());
  if (p.length === 0) return fallback;
  return p.some((x) => x === 'all' || x === 'any' || x === '*') ? ['all'] : p;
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
    const enabled = bool(s, 'enabled', true);
    const family = toFamily(str(s, 'family'));
    switch (s['.type']) {
      case 'zone': {
        const name = str(s, 'name');
        if (name === undefined) break;
        cfg.zones.push({
          section,
          name,
          enabled,
          networks: list(s, 'network'),
          devices: list(s, 'device'),
          subnets: list(s, 'subnet'),
          input: toPolicy(str(s, 'input'), defaults.input),
          output: toPolicy(str(s, 'output'), defaults.output),
          forward: toPolicy(str(s, 'forward'), defaults.forward),
          masq: bool(s, 'masq'),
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
  return cfg.zones.find((z) => z.name === 'wan') ?? cfg.zones.find(isInternetZone);
}

export function lanZone(cfg: FirewallConfig): Zone | undefined {
  return cfg.zones.find((z) => z.name === 'lan') ?? cfg.zones.find((z) => z.networks.includes('lan'));
}

/** What the pages call the networks they all know by name (Interfaces & devices too). */
export const zoneTitles: Readonly<Record<string, string>> = {
  wan: 'Internet',
  lan: 'Home network',
  [SERVER]: 'Remote access (WireGuard)',
  [OVPN]: 'Remote access (OpenVPN)',
  [TAILSCALE]: 'Tailscale',
};

/** "Internet", "Home network", a guest or VLAN network's label ("Guests", "Cameras"), or the zone's own name. */
export function zoneTitle(name: string, cfg: FirewallConfig): string {
  if (isExtraNetwork(name)) return cfg.labels[name] ?? defaultExtraLabel(name);
  // a VPN tunnel: the name its page gave it
  if (isTunnelName(name)) return cfg.labels[name] === undefined ? 'VPN' : `VPN: ${cfg.labels[name]}`;
  return zoneTitles[name] ?? name;
}

/** The zone as part of a sentence: "the internet", "your home network". */
export function zonePhrase(name: string | undefined, end: 'src' | 'dest', cfg: FirewallConfig): string {
  if (name === undefined) return 'the router';
  if (name === '*') return end === 'src' ? 'anywhere' : 'any network';
  if (name === 'wan') return 'the internet';
  if (name === 'lan') return 'your home network';
  if (isExtraNetwork(name)) return zoneTitle(name, cfg);
  if (name === SERVER || name === OVPN) return 'devices on remote access';
  if (name === TAILSCALE) return 'your tailnet';
  if (isTunnelName(name)) return cfg.labels[name] === undefined ? 'the VPN' : `the VPN “${cfg.labels[name]}”`;
  return `zone “${name}”`;
}

// ---- Rules in plain words ----

/** OpenWrt's own rules, what each is for. */
export const builtInRules: Record<string, string> = {
  'Allow-DHCP-Renew': 'Lets your internet provider give the router its IPv4 address (DHCP).',
  'Allow-Ping': 'Answers pings from the internet (IPv4). MilkFlint turns it off, so the router stays quiet.',
  'Allow-IGMP': 'Lets the router join multicast streams on the internet side, which some providers use for TV.',
  'Allow-DHCPv6': 'Lets your provider give the router its IPv6 address and your network’s IPv6 prefix (DHCPv6).',
  'Allow-MLD': 'IPv6 multicast listening on the internet side (MLD), from the provider’s link only.',
  'Allow-ICMPv6-Input':
    'The control messages IPv6 needs to work (neighbour discovery, “packet too big”, errors), rate-limited. Pings only with echo-request listed: MilkFlint takes it out.',
  'Allow-ICMPv6-Forward':
    'The same IPv6 control messages on to your devices, rate-limited. Pings only with echo-request listed: MilkFlint takes it out.',
  'Allow-IPSec-ESP': 'Lets IPsec VPN traffic from the internet reach a VPN server on your home network.',
  'Allow-ISAKMP': 'Lets IPsec VPNs from the internet set up their connection to your home network (UDP 500).',
};

export function isBuiltIn(r: Rule): boolean {
  return r.name !== undefined && r.name in builtInRules;
}

const CLIENT_PAGE = { page: 'vpn-client', title: 'Send through a VPN' } as const;

/** Sections another MilkFlint page made and keeps up. */
export const managedBy: Record<string, { page: FeatureId; title: string }> = {
  // every guest and VLAN network's zone, forwardings and rules
  ...Object.fromEntries(EXTRA_IDS.flatMap((id) => extraFirewallSections(id).map((section) => [section, extraPage(id)] as const))),
  // the DNS page's intercept, one per zone, and its block on devices' own DNS over TLS and QUIC
  ...Object.fromEntries([...INTERCEPT_SECTIONS, BLOCK_DOT].map((section) => [section, { page: 'dns', title: 'DNS' }])),
  // the VPN pages' zones, open port, forwardings, marks and kill switch
  ...Object.fromEntries(SERVER_FIREWALL.map((section) => [section, { page: 'remote-access', title: 'Remote access' }])),
  ...Object.fromEntries(SHARED_FIREWALL.map((section) => [section, CLIENT_PAGE])),
};

/**
 * Which page made a section and keeps it up: the fixed ones above, and
 * Device control's (its people's rules and the sections they share, known
 * by their devctl_ names).
 */
export function managerOf(section: string): { page: FeatureId; title: string } | undefined {
  return (
    managedBy[section] ??
    // each VPN tunnel's zone, forwardings, marks and kill switch, known by its name
    (tunnelOfSection(section) === undefined ? undefined : CLIENT_PAGE) ??
    (isTailscaleSection(section) ? { page: 'tailscale', title: 'Tailscale' } : undefined) ??
    (devctlPart(section) === undefined ? undefined : { page: 'device-control', title: 'Device control' })
  );
}

/** Names for devices: by MAC (lower case) and by IP. */
export interface Names {
  byMac: ReadonlyMap<string, string>;
  byIp: ReadonlyMap<string, string>;
}

export function ruleVerb(target: string): { verb: string; tone: 'allow' | 'block' | 'other' } {
  switch (target) {
    case 'ACCEPT':
      return { verb: 'Allow', tone: 'allow' };
    case 'REJECT':
      return { verb: 'Block', tone: 'block' };
    case 'DROP':
      return { verb: 'Silently block', tone: 'block' };
    case 'NOTRACK':
      return { verb: 'Don’t track', tone: 'other' };
    case 'MARK':
      return { verb: 'Mark', tone: 'other' };
    case 'DSCP':
      return { verb: 'Set DSCP on', tone: 'other' };
    case 'HELPER':
      return { verb: 'Use a helper on', tone: 'other' };
    default:
      return { verb: target, tone: 'other' };
  }
}

const protoNames: Record<string, string> = {
  tcp: 'TCP',
  udp: 'UDP',
  icmp: 'ICMP',
  icmpv6: 'ICMPv6',
  esp: 'ESP',
  ah: 'AH',
  gre: 'GRE',
  igmp: 'IGMP',
};

export function protoText(proto: readonly string[]): string {
  if (proto.includes('all')) return 'all traffic';
  return proto.map((p) => protoNames[p] ?? p.toUpperCase()).join(' and ');
}

/** "port 80", "ports 80, 443 and 8000–8010" */
export function portsText(ports: readonly string[]): string {
  const shown = ports.map((p) => p.replace(/[-:]/, '–'));
  const plural = shown.length > 1 || shown.some((p) => p.includes('–'));
  const joined = shown.length > 1 ? `${shown.slice(0, -1).join(', ')} and ${shown.at(-1) ?? ''}` : (shown[0] ?? '');
  return `${plural ? 'ports' : 'port'} ${joined}`;
}

export const WEEKDAYS = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'] as const;

/** fw4 takes any prefix of a day's name ("mon", "Monday"): back to Mon … Sun. */
export function normalizeDay(day: string): string | undefined {
  const d = day.toLowerCase();
  return WEEKDAYS.find((w) => d.startsWith(w.toLowerCase()));
}

function hhmm(t: string): string {
  return t.split(':').slice(0, 2).join(':');
}

export function scheduleText(s: Schedule | undefined): string | undefined {
  if (s === undefined) return undefined;
  const days = s.weekdays.map((d) => (d.startsWith('!') ? undefined : normalizeDay(d))).filter((d) => d !== undefined);
  const dayText =
    days.length === 0 || days.length === 7
      ? 'every day'
      : days.join(' ') === 'Mon Tue Wed Thu Fri'
        ? 'Mon–Fri'
        : days.join(' ') === 'Sat Sun'
          ? 'weekends'
          : days.join(', ');
  const time =
    s.start !== undefined && s.stop !== undefined
      ? `${hhmm(s.start)}–${hhmm(s.stop)}`
      : s.start !== undefined
        ? `from ${hhmm(s.start)}`
        : s.stop !== undefined
          ? `until ${hhmm(s.stop)}`
          : 'all day';
  return `${time}, ${dayText}`;
}

// ---- Rules with a meaning of their own ----

/**
 * Whether a rule's destination covers the internet: an internet zone, or any
 * zone ('*'). Only any zone covers what leaves through a VPN tunnel, whose
 * zone is its own.
 */
export function toInternet(dest: string | undefined, cfg: FirewallConfig): boolean {
  return dest === '*' || cfg.zones.some((z) => z.name === dest && isInternetZone(z));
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
  const wan = cfg.zones.filter(isInternetZone).map((z) => z.name);
  return r.target === 'DNAT' && r.src !== undefined && wan.includes(r.src);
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
  return n !== undefined && Number.isInteger(n) ? `${String(n)}/s per address` : `${value ?? ''} per address`;
}

/** Why the field's text isn't a rate the page can set; '' (fw4's own) is one. */
export function synRateError(text: string): string | undefined {
  if (text === '') return undefined;
  if (!/^\d+$/.test(text)) return 'A whole number of new connections a second.';
  const n = Number(text);
  return n < 1 || n > SYN_RATE_MAX ? `From 1 to ${String(SYN_RATE_MAX)} a second.` : undefined;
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
  if (code !== 0) warnings.push(`The ruleset fails nftables’ check: ${lines.filter((l) => l !== '').at(-1) ?? 'no details'}`);
  return warnings;
}

/** What still names a zone, which fw4 skips once the zone is gone (the user is told before deleting). */
export function zoneUsers(cfg: FirewallConfig, name: string): string[] {
  return [
    ...cfg.rules.filter((r) => r.src === name || r.dest === name).map((r) => r.label),
    ...cfg.redirects.filter((r) => r.src === name || r.dest === name).map((r) => r.label),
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
  return isPortOrRange(value) ? undefined : 'A port (1–65535) or a range like 8000-8010.';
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
  if (prefix.includes('$'))
    return prefix === v
      ? 'No “$”: nftables can’t log with one.'
      : 'The name has a “$”, which nftables can’t log with: type a prefix instead.';
  if (/\p{Cc}/u.test(prefix) || bytes(prefix) > 127) return 'Up to 127 characters (accents and symbols count as two or more).';
  return undefined;
}
