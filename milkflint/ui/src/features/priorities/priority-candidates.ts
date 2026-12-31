import { tx } from '@/i18n/core';
// Connection observations are ephemeral. Only the ordinary rule returned by
// ruleFromConnection or expandPreset can enter the settings form.
import type { AddressName } from '@/lib/api/names';
import { overlaps, parseNet } from '@/lib/ip-prefix';
import { isMac } from '@/lib/schemas';
import { foldDevices } from '../lan/connections';
import type { Conn, Connections } from '../lan/connections-api';
import type { ConnectionsArgs } from '../lan/queries';
import { type PriorityContext, routeSkip, sourceNetwork } from './priority-context';
import { connectionProblem, usableOwner } from './priority-eligibility';
export { connectionProblem } from './priority-eligibility';
import { anyDevice, deviceKey, type PriorityDevice } from './priority-devices';
import { shadowedRules } from './priority-match';
import { builtIns } from './preset-catalogue';
import { type AppPreset, type PriorityRule, type Service, ruleProblem, rulesProblem } from './priority-presets';

const validPort = (value: number | null): value is number =>
  value !== null && Number.isInteger(value) && value >= 1 && value <= 65535;

export function sourceLabel(source: Source): string {
  return source.label === 'Unknown device' ? tx('priorities', 'priorityCandidates.unknownDevice') : source.label;
}

export interface Source {
  key: string;
  label: string;
  ips: string[];
  n?: number;
  sent?: number;
  received?: number;
}

// Ambiguous addresses cannot establish a frame address. Leave these as IPs.
export interface DeviceIndex {
  names: Map<string, AddressName>;
  known: Map<string, Source>;
  ambiguous: Set<string>;
}
export function indexDevices(devices: PriorityDevice[], context?: PriorityContext): DeviceIndex {
  const names = new Map<string, AddressName>();
  const ambiguous = new Set<string>();
  const known = new Map<string, Source>();
  for (const d of devices) {
    if (!isMac(d.mac)) continue;
    const key = deviceKey(d.mac);
    const ips = d.ips.filter((ip) => usableOwner(ip, context)).map(deviceKey);
    for (const ip of ips) {
      if (names.has(ip) && names.get(ip)?.mac !== key) ambiguous.add(ip);
      const leasedTo = d.leasedTo?.get(ip);
      names.set(ip, {
        mac: key,
        ...(d.name === undefined ? {} : { name: d.name }),
        ...(leasedTo === undefined ? {} : { leasedTo }),
      });
    }
    known.set(key, { key, label: d.name ?? 'Unknown device', ips });
  }
  for (const ip of ambiguous) names.delete(ip);
  for (const [key, d] of known) {
    d.ips = d.ips.filter((ip) => !ambiguous.has(ip));
    if (d.ips.length === 0) known.delete(key);
  }
  return { names, known, ambiguous };
}

/**
 * One address taken for a device of its own. What's behind a Wi-Fi repeater
 * has the repeater's MAC on its frames, so only its address tells it from the
 * repeater and whatever else is behind it.
 */
export interface Apart {
  source: Source;
  /** the MACs its frames may have: with any other, somebody else has the address now */
  macs: string[];
}

export function byAddress(ip: string, name: string | undefined, macs: string[]): Apart {
  const key = deviceKey(ip);
  return { source: { key, label: name ?? 'Unknown device', ips: [key] }, macs: macs.map(deviceKey) };
}

/** Whether the address is still the device's, as far as the router sees. */
export function stillIts({ source, macs }: Apart, index: DeviceIndex): boolean {
  const mac = index.names.get(source.key)?.mac;
  return !index.ambiguous.has(source.key) && (mac === undefined || macs.includes(mac));
}

/** The index with that address as a source beside the MACs'. `names` keeps whose MAC it has, as the router's rules see that. */
export function setApart(index: DeviceIndex, apart: Apart | undefined): DeviceIndex {
  if (apart === undefined || !stillIts(apart, index)) return index;
  return { ...index, known: new Map([...index.known, [apart.source.key, apart.source]]) };
}

export function sourceOf(owner: string, index: DeviceIndex): Source {
  const ip = deviceKey(owner);
  const identity = index.names.get(ip);
  return index.known.get(ip) ?? index.known.get(identity?.mac ?? '') ?? { key: ip, label: 'Unknown device', ips: [ip] };
}

export interface Snapshot {
  args: ConnectionsArgs;
  signature: string;
  at: number;
  rows: Conn[];
  devices: Connections['devices'];
  partial: boolean;
  cut: number;
  limited: boolean;
  identities: Map<string, string>;
}

export function projectSnapshot(
  data: Connections,
  args: ConnectionsArgs,
  at: number,
  index: DeviceIndex,
  context?: PriorityContext,
): Snapshot {
  const rows = data.rows.slice(0, Math.min(args.rows ?? 100, 200));
  const owners = new Set([...(args.addrs ?? []), ...rows.map((c) => c.owner)].map(deviceKey));
  const chosen: Connections['devices'] = [];
  const rest: Connections['devices'] = [];
  // Preserve every displayed owner and requested address before capping
  // the much larger, unfiltered owner summary.
  let limited = false;
  for (const d of data.devices) {
    if (!usableOwner(d.addr, context)) continue;
    const addr = deviceKey(d.addr);
    if (owners.has(addr)) {
      chosen.push({ ...d, addr });
      continue;
    }
    if (rest.length >= 256) {
      limited = true;
      continue;
    }
    rest.push({ ...d, addr });
  }
  const devices = [...chosen, ...rest];
  const identities = new Map(rows.map((c) => [deviceKey(c.owner), sourceOf(c.owner, index).key]));
  return {
    args,
    signature: JSON.stringify([
      args.family,
      args.rows,
      args.addrs ? [...new Set(args.addrs.map(deviceKey))].sort() : undefined,
      args.search,
    ]),
    at,
    rows,
    devices: devices.slice(0, 256),
    identities,
    limited: limited || devices.length > 256,
    partial: data.partial,
    cut: data.cut + data.rows.length - rows.length,
  };
}

export function sourcesIn(sample: Snapshot | undefined, index: DeviceIndex): Source[] {
  const result = new Map<string, Source>();
  const owners = sample?.devices ?? [];
  const stats = new Map(owners.map((d) => [d.addr, d]));
  // an address set apart isn't folded into the MAC it has
  const names = new Map([...index.names].filter(([ip]) => !index.known.has(ip)));
  for (const sum of foldDevices(owners, names)) {
    const device = index.known.get(sum.key);
    result.set(sum.key, {
      key: sum.key,
      label: device?.label ?? 'Unknown device',
      ips: device?.ips ?? sum.addrs,
      n: sum.n,
      sent: sum.addrs.reduce((n, ip) => n + (stats.get(ip)?.out ?? 0), 0),
      received: sum.addrs.reduce((n, ip) => n + (stats.get(ip)?.in ?? 0), 0),
    });
  }
  for (const [key, d] of index.known) if (!result.has(key)) result.set(key, d);
  return [...result.values()].sort((a, b) => {
    const active = Number((b.n ?? 0) > 0) - Number((a.n ?? 0) > 0);
    const label = sourceLabel(a).localeCompare(sourceLabel(b));
    return active !== 0 ? active : label !== 0 ? label : a.key.localeCompare(b.key);
  });
}

const serviceKey = (c: Conn, device = deviceKey(c.owner)) =>
  [c.l3, device, c.l4, deviceKey(c.remote), c.rport, c.inbound].join('|');
const tuple = (c: Conn) => serviceKey(c) + '|' + String(c.lport);
function tuples(sample: Snapshot) {
  const entries = new Map<string, Conn | null>();
  for (const row of sample.rows) {
    const key = tuple(row);
    entries.set(key, entries.has(key) ? null : row);
  }
  return entries;
}
export function comparable(a: Snapshot | undefined, b: Snapshot): a is Snapshot {
  return a !== undefined && a.at < b.at && a.signature === b.signature && !a.partial && !b.partial && a.cut === 0 && b.cut === 0;
}

export type ChangeClue = 'First seen in this snapshot' | 'More data seen';
export interface ServiceGroup {
  id: string;
  rows: Conn[];
  sample: Conn;
  sent: number;
  received: number;
  change?: ChangeClue;
}

export function serviceGroups(current: Snapshot, previous?: Snapshot): ServiceGroup[] {
  const compare = comparable(previous, current);
  const old = compare ? tuples(previous) : undefined;
  const now = tuples(current);
  function change(row: Conn): ChangeClue | undefined {
    if (!old || !validPort(row.lport) || !validPort(row.rport) || !now.get(tuple(row))) return;
    const before = old.get(tuple(row));
    const owner = deviceKey(row.owner);
    const known = previous?.identities.get(owner);
    if (known !== undefined && known !== current.identities.get(owner)) return;
    if (before === undefined) return 'First seen in this snapshot';
    if (before === null || before.out_bytes > row.out_bytes || before.in_bytes > row.in_bytes) return;
    if (row.out_bytes > before.out_bytes || row.in_bytes > before.in_bytes) return 'More data seen';
    return;
  }
  const grouped = new Map<string, ServiceGroup>();
  for (const row of current.rows) {
    // A confirmed device can have several current addresses of one
    // family. Compare counters by IP first, then fold the service.
    const key = serviceKey(row, current.identities.get(deviceKey(row.owner)));
    const group: ServiceGroup = grouped.get(key) ?? { id: key, sample: row, rows: [], sent: 0, received: 0 };
    group.rows.push(row);
    group.sent += row.out_bytes;
    group.received += row.in_bytes;
    const clue = change(row);
    if (clue !== undefined && (group.change === undefined || clue === 'First seen in this snapshot')) group.change = clue;
    grouped.set(key, group);
  }
  return [...grouped.values()].sort((a, b) => Number(b.change !== undefined) - Number(a.change !== undefined));
}

function contains(range: string | undefined, port: number | null): boolean {
  if ((range ?? '') === '') return true;
  if (!validPort(port)) return false;
  const [lo = 0, hi = lo] = (range ?? '').split('-').map(Number);
  return lo <= port && port <= hi;
}

export function serviceFits(s: Service, c: Conn): boolean {
  return (
    (s.protocol === 'any' || s.protocol === c.l4) &&
    contains(s.sourcePorts, c.lport) &&
    contains(c.l3 === 'ipv6' && (s.ports6 ?? '') !== '' ? s.ports6 : s.ports, c.rport) &&
    (s.subnet === '' || overlaps(parseNet(s.subnet), parseNet(c.remote)))
  );
}

// Restrict hints to the relevant protocol and port ranges. Even an exact
// endpoint is only a clue; there is no process or original DSCP in conntrack.
export function presetIndex(personal: AppPreset[]): (c: Conn) => { preset: AppPreset; reason: string }[] {
  const buckets = new Map<string, { preset: AppPreset; service: Service; lo: number; hi: number }[]>();
  for (const preset of [...builtIns, ...personal])
    for (const service of preset.services) {
      for (const family of ['ipv4', 'ipv6']) {
        const ports = family === 'ipv6' && (service.ports6 ?? '') !== '' ? (service.ports6 ?? '') : service.ports;
        if (ports === '' && (service.sourcePorts ?? '') === '' && service.subnet === '') continue;
        const [lo = 0, hi = lo] = (ports === '' ? '1-65535' : ports).split('-').map(Number);
        const key = family + service.protocol;
        const bucket = buckets.get(key) ?? [];
        bucket.push({ preset, service, lo, hi });
        buckets.set(key, bucket);
      }
    }
  return (c: Conn) => {
    const clues = new Map<AppPreset, string>();
    for (const p of [c.l4, 'any'])
      for (const { preset, service, lo, hi } of buckets.get(c.l3 + p) ?? []) {
        if (!validPort(c.rport) || c.rport < lo || c.rport > hi) continue;
        const familyPorts = c.l3 === 'ipv6' && (service.ports6 ?? '') !== '' ? (service.ports6 ?? '') : service.ports;
        if (serviceFits(service, c)) clues.set(preset, 'Matches the service fields');
        else if (familyPorts !== '' && !clues.has(preset)) clues.set(preset, 'Remote port only');
      }
    return [...clues].map(([preset, reason]) => ({ preset, reason }));
  };
}

/** What a rule matches besides its device: the fields the standard rule editor shows. */
export type Match = Pick<Service, 'protocol' | 'ports' | 'subnet' | 'sourcePorts' | 'matchDscp'>;

export interface Proposed {
  connection: Conn;
  at: number;
  source: Source;
  name: string;
  priority?: Service['priority'] | undefined;
  /** Filled in from the connection, then the reader's to change as on the rule's own row. */
  match: Match;
}

/** A connection's own match: its protocol, this server alone, its service port, any client port, unmarked packets. */
export function matchOf(c: Conn): Match {
  return {
    protocol: c.l4 === 'udp' ? 'udp' : 'tcp',
    ports: validPort(c.rport) ? String(c.rport) : '',
    subnet: deviceKey(c.remote) + (c.l3 === 'ipv6' ? '/128' : '/32'),
    matchDscp: 0,
  };
}

export function proposal(c: Conn, at: number, source: Source): Proposed {
  const label = source.label === 'Unknown device' ? c.l4.toUpperCase() + ' ' + String(c.rport) : source.label;
  return { connection: c, at, source, name: label.slice(0, 64), match: matchOf(c) };
}

type Candidate = { value: PriorityRule; error?: never } | { error: string; value?: never };
export function ruleFromConnection(draft: Proposed, index: DeviceIndex, context?: PriorityContext): Candidate {
  const { connection: c, priority, name, source, match } = draft;
  const problem = connectionProblem(c, context);
  if (problem !== undefined || (c.l4 !== 'udp' && c.l4 !== 'tcp'))
    return { error: problem ?? tx('priorities', 'priorityCandidates.useTCPOrUDP') };
  if (sourceOf(c.owner, index).key !== source.key || !source.ips.includes(deviceKey(c.owner)))
    return { error: tx('priorities', 'priorityCandidates.theDeviceLinkedToThisAddressChanged') };
  if (priority === undefined) return { error: tx('priorities', 'priorityCandidates.chooseAPriority') };
  const rule: PriorityRule = {
    enabled: true,
    device: source.key,
    name: name.trim(),
    protocol: match.protocol,
    ports: match.ports,
    subnet: match.subnet,
    priority,
  };
  if ((match.sourcePorts ?? '') !== '') rule.sourcePorts = match.sourcePorts;
  if (match.matchDscp !== undefined) rule.matchDscp = match.matchDscp;
  // the same checks as a rule edited on its own row
  const error = ruleProblem(rule);
  return error !== undefined ? { error } : { value: rule };
}

/** Whether a rule's device (`frame`: the MAC its packets have, if known), protocol, ports and server take a connection's outgoing packets; `main`: the device is on the main network, where gaming presets run. */
export function ruleTakes(r: PriorityRule, c: Conn, owner: string, frame: string | undefined, main: boolean): boolean {
  if (!serviceFits(r, c) || (r.preset === true && !main)) return false;
  if (r.device === anyDevice) return true;
  const target = deviceKey(r.device);
  if (target === owner || target === frame) return true;
  return r.device.includes('/') && overlaps(parseNet(r.device), parseNet(c.owner));
}

export function possibleMatches(rows: Conn[], rules: PriorityRule[], index: DeviceIndex, context?: PriorityContext): number {
  const active = rules.filter((r) => r.enabled);
  if (active.length === 0) return 0;
  return rows.filter((c) => {
    if (connectionProblem(c, context) !== undefined) return false;
    const owner = deviceKey(c.owner);
    const frame = index.names.get(owner)?.mac;
    // As the worker's chains: a policy-routed device meets no rule, and a
    // gaming preset runs on the main LAN only.
    if (routeSkip(c.owner, frame, context) === 'skipped') return false;
    const main = sourceNetwork(c.owner, context)?.main !== false;
    return active.some((r) => ruleTakes(r, c, owner, frame, main));
  }).length;
}

// Compare matching fields independently of editable names, active state and
// output priority. The preset phase has a different meaning for DSCP 0.
function signature(rule: PriorityRule) {
  return JSON.stringify([
    deviceKey(rule.device),
    rule.protocol,
    rule.sourcePorts ?? '',
    rule.ports,
    (rule.ports6 ?? '') === '' ? rule.ports : rule.ports6,
    deviceKey(rule.subnet),
    rule.preset === true,
    rule.preset === true ? 0 : rule.matchDscp,
  ]);
}

export function reviewRules(
  existing: PriorityRule[],
  additions: PriorityRule[],
  ignoresMarks: boolean,
  index?: DeviceIndex,
): { problem: string | undefined; duplicate: number; same: number; earlier: number | undefined; before: boolean } {
  const owners = index && ((mac: string) => index.known.get(mac)?.ips ?? []);
  const keys = existing.map(signature);
  const duplicate = existing.findIndex((r, i) => additions.some((s) => s.priority === r.priority && signature(s) === keys[i]));
  const same = existing.findIndex((_, i) => additions.some((s) => signature(s) === keys[i]));
  const next = [...existing, ...additions];
  const blocked = shadowedRules(next, ignoresMarks, owners);
  const blockers = additions.flatMap((_, i) => blocked.get(existing.length + i) ?? []);
  const earlier = blockers.length > 0 ? Math.min(...blockers) : undefined;
  const problem =
    duplicate >= 0 ? tx('priorities', 'priorityCandidates.thisRuleAlreadyExistsCheckDisabledRules') : rulesProblem(next);
  const moved =
    earlier !== undefined
      ? shadowedRules([...existing.slice(0, earlier), ...additions, ...existing.slice(earlier)], ignoresMarks, owners)
      : undefined;
  const before =
    earlier !== undefined &&
    earlier < existing.length &&
    additions.every((r) => r.preset !== true) &&
    additions.every((_, i) => moved?.has(earlier + i) === false);
  return { problem, duplicate, same, earlier, before };
}
