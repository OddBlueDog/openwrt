import { priorityLabel, queueName } from './priority-labels';
import { tx } from '@/i18n/core';
import { isMac } from '@/lib/schemas';
import { anyDevice, deviceKey, deviceFor, matchesDevice, type PriorityDevice } from './priority-devices';
import { ruleProblem, portSummary, type PriorityRule, type Service } from './priority-presets';

// The kernel's Diffserv4 table and MilkFlint's default AP QoS map.
export const priorityMap = {
  normal: { tin: 1, code: 'CS0', dscp: 0, cake: 'Best effort', up: 0 },
  background: { tin: 0, code: 'LE', dscp: 1, cake: 'Bulk', up: 1 },
  gaming: { tin: 3, code: 'CS4', dscp: 32, cake: 'Voice', up: 4 },
  video: { tin: 2, code: 'AF41', dscp: 34, cake: 'Video', up: 4 },
  voice: { tin: 3, code: 'EF', dscp: 46, cake: 'Voice', up: 6 },
} as const;

const codepoints: Record<number, string> = {
  0: 'CS0',
  1: 'LE',
  8: 'CS1',
  10: 'AF11',
  12: 'AF12',
  14: 'AF13',
  16: 'CS2',
  18: 'AF21',
  20: 'AF22',
  22: 'AF23',
  24: 'CS3',
  26: 'AF31',
  28: 'AF32',
  30: 'AF33',
  32: 'CS4',
  34: 'AF41',
  36: 'AF42',
  38: 'AF43',
  40: 'CS5',
  44: 'VA',
  45: 'NQB',
  46: 'EF',
  48: 'CS6',
  56: 'CS7',
};

export function markingLabel(mark: number): string {
  if (mark === 0) return tx('priorities', 'priorityMatch.unmarked0');
  const name = codepoints[mark];
  return name === undefined ? 'DSCP ' + String(mark) : name + ' (' + String(mark) + ')';
}

export function ruleSummary(rule: PriorityRule, devices: PriorityDevice[]): string {
  const device =
    rule.device === anyDevice
      ? tx('priorities', 'priorityMatch.anyDevice')
      : (deviceFor(devices, rule.device)?.name ?? rule.device);
  const ports = rule.ports === '' && (rule.sourcePorts ?? '') === '' && (rule.ports6 ?? '') === '' ? '' : portSummary(rule);
  const protocol = rule.protocol === 'any' ? '' : rule.protocol.toUpperCase();
  const mark =
    rule.preset === true
      ? tx('priorities', 'priorityMatch.mainLANUnmarked')
      : rule.matchDscp === undefined
        ? ''
        : markingLabel(rule.matchDscp);
  return [device, [protocol, ports].filter(Boolean).join(' '), rule.subnet, mark].filter(Boolean).join(' · ');
}

/** Each search word can match a different column. A single port can also
 * find an explicit range, without matching every unrestricted service. */
export function matchesRule(rule: PriorityRule, index: number, device: PriorityDevice | undefined, search: string): boolean {
  if (search.trim() === '') return true;
  const output = priorityMap[rule.priority];
  const incoming =
    rule.preset === true
      ? tx('priorities', 'priorityMatch.mainLANUnmarkedPreset')
      : rule.matchDscp === undefined
        ? tx('priorities', 'priorityMatch.anyMarking')
        : markingLabel(rule.matchDscp);
  const text = [
    rule.name,
    rule.device === anyDevice ? tx('priorities', 'priorityMatch.anyDevice') : rule.device,
    rule.protocol,
    portSummary(rule),
    rule.subnet,
    incoming,
    rule.preset === true ? '' : tx('priorities', 'priorityMatch.override'),
    rule.enabled ? tx('priorities', 'priorityMatch.enabled') : tx('priorities', 'priorityDiagnostics.disabled'),
    rule.priority,
    priorityLabel(rule.priority),
    output.code,
    'DSCP ' + String(output.dscp),
    output.cake,
    queueName(output.cake),
  ]
    .join(' ')
    .toLowerCase();
  return search
    .trim()
    .toLowerCase()
    .split(/\s+/)
    .every((word) => {
      if (word.startsWith('#')) return word === '#' + String(index + 1);
      if (text.includes(word) || (device !== undefined && matchesDevice(device, word))) return true;
      if (
        isMac(rule.device) &&
        /^[\da-f:-]+$/.test(word) &&
        /[\da-f]/.test(word) &&
        rule.device.toLowerCase().replace(/[:-]/g, '').includes(word.replace(/[:-]/g, ''))
      )
        return true;
      if (!/^\d{1,5}$/.test(word)) return false;
      const port = Number(word);
      return [rule.sourcePorts, rule.ports, rule.ports6].some((ports) => {
        if (ports?.includes('-') !== true) return false;
        const [start, end] = range(ports);
        return start <= port && port <= end;
      });
    });
}

// CAKE's diffserv4 table after the kernel's bulk_order export permutation.
export function diffserv4(dscp: number): 0 | 1 | 2 | 3 {
  if (dscp === 1 || dscp === 8) return 0;
  if ([32, 40, 44, 46, 48, 56].includes(dscp)) return 3;
  return dscp === 4 || (dscp >= 16 && dscp <= 38 && dscp % 2 === 0) ? 2 : 1;
}

export function parseMark(text: string): number | undefined {
  const mark = text.trim().toUpperCase();
  if (/^\d{1,2}$/.test(mark) && Number(mark) <= 63) return Number(mark);
  const match = Object.entries(codepoints).find(([, name]) => name === mark);
  return match ? Number(match[0]) : undefined;
}

// MilkFlint image default in wifi-scripts, including NQB at user priority 3.
const edge: Record<number, number> = {
  1: 1,
  8: 1,
  18: 3,
  20: 3,
  22: 3,
  24: 4,
  26: 4,
  28: 4,
  30: 4,
  32: 4,
  34: 4,
  36: 4,
  38: 4,
  40: 5,
  44: 6,
  45: 3,
  46: 6,
};

// hostapd lists DSCP exceptions first, followed by eight inclusive ranges.
// Reject malformed exceptions, overlapping ranges and unspecified marks.
export function userPriority(dscp: number, map: string): number | undefined {
  if (!Number.isInteger(dscp) || dscp < 0 || dscp > 63) return undefined;
  if (map === '') return edge[dscp] ?? 0;
  const parts = map.split(',');
  const ranges = parts.length - 16;
  if (ranges < 0 || ranges > 42 || ranges % 2 !== 0 || parts.some((s) => !/^\d{1,3}$/.test(s))) return undefined;
  const numbers = parts.map(Number);
  const exceptions = new Map<number, number>();
  for (let i = 0; i < ranges; i += 2) {
    const code = numbers[i] ?? 255,
      up = numbers[i + 1] ?? 255;
    if (code > 63 || up > 7 || exceptions.has(code)) return undefined;
    exceptions.set(code, up);
  }
  const bands: [number, number][] = [];
  let result: number | undefined;
  for (let i = 0; i < 8; i++) {
    const j = ranges + i * 2;
    const lo = numbers[j] ?? -1,
      hi = numbers[j + 1] ?? -1;
    if (lo === 255 && hi === 255) continue;
    if (lo > hi || hi > 63 || bands.some(([a, b]) => a <= hi && b >= lo)) return undefined;
    bands.push([lo, hi]);
    if (lo <= dscp && dscp <= hi) result = i;
  }
  return exceptions.get(dscp) ?? result;
}

export const categories = ['Best effort', 'Background', 'Background', 'Best effort', 'Video', 'Video', 'Voice', 'Voice'] as const;
export type WifiQueue = (typeof categories)[number] | 'Custom map';

export function wifiQueues(priority: Service['priority'], maps: string[] | undefined): WifiQueue[] {
  const queue = (s: string): WifiQueue => categories[userPriority(priorityMap[priority].dscp, s) ?? -1] ?? 'Custom map';
  return [...new Set((maps === undefined || maps.length === 0 ? [''] : maps).map(queue))];
}

export function wifiPriority(priority: Service['priority'], maps: string[] | undefined): string {
  return wifiQueues(priority, maps).map(queueName).join(' / ');
}

interface Address {
  value: string;
  family?: 4 | 6;
  bits: number;
}

function address(s: string): Address {
  if (s === anyDevice || s === '') return { value: '', bits: 0 };
  if (isMac(s)) return { value: s.toLowerCase(), bits: 48 };
  const value = deviceKey(s);
  const family = value.includes(':') ? 6 : 4;
  return { value, family, bits: Number(value.split('/')[1] ?? (family === 6 ? 128 : 32)) };
}

function includes(outer: Address, inner: Address): boolean {
  if (outer.bits === 0 || outer.value === inner.value) return true;
  if (outer.family === undefined || outer.family !== inner.family || outer.bits >= inner.bits) return false;
  return deviceKey((inner.value.split('/')[0] ?? '') + '/' + String(outer.bits)) === outer.value;
}

/** The addresses a device is known by now, by its MAC (as deviceKey gives both). */
export type Owners = (mac: string) => readonly string[];
const isFrame = (a: Address) => a.family === undefined && a.bits === 48;

// A source by MAC and a source by address can be the same device. With the
// device's current addresses known, an earlier rule on its address (or on a
// subnet holding every address it has in this family) covers a later rule
// on its MAC, and an earlier rule on its MAC covers a later one on its address.
function covered(outer: Address, inner: Address, family: number, owners: Owners | undefined): boolean {
  if (includes(outer, inner)) return true;
  if (owners === undefined) return false;
  if (isFrame(inner) && outer.family === family) {
    const held = owners(inner.value)
      .map(address)
      .filter((a) => a.family === family);
    return held.length > 0 && held.every((a) => includes(outer, a));
  }
  if (isFrame(outer) && inner.family === family && inner.bits === (family === 6 ? 128 : 32))
    return owners(outer.value).some((ip) => deviceKey(ip) === inner.value);
  return false;
}

function range(text: string): [number, number] {
  if (text === '') return [0, 65535];
  const [a = 0, b = a] = text.split('-').map(Number);
  return [a, b];
}

function shape(r: PriorityRule, index: number) {
  const src = address(r.device);
  const dst = address(r.subnet);
  const ports6 = (r.ports6 ?? '') === '' ? r.ports : (r.ports6 ?? '');
  return {
    index,
    src,
    dst,
    family: src.family ?? dst.family,
    preset: r.preset === true,
    mark: r.preset === true ? 0 : r.matchDscp,
    protocol: r.protocol,
    sport: range(r.sourcePorts ?? ''),
    v4: range(r.ports),
    v6: range(ports6),
  };
}

type Shape = ReturnType<typeof shape>;
function covers(outer: [number, number], inner: [number, number]): boolean {
  return outer[0] <= inner[0] && outer[1] >= inner[1];
}

// Only report a shadow when all applicable address families are covered.
// Explicit overrides always run before the unmarked main LAN presets.
export function shadowedRules(rules: PriorityRule[], ignoresMarks = false, owners?: Owners): Map<number, number[]> {
  const result = new Map<number, number[]>();
  const enabled = rules.flatMap((r, i) => (r.enabled && ruleProblem(r) === undefined ? [shape(r, i)] : []));
  const prior: Shape[] = [];
  for (const r of [...enabled.filter((x) => !x.preset), ...enabled.filter((x) => x.preset)]) {
    const families = r.family === undefined ? [4, 6] : [r.family];
    const blockers = new Set<number>();
    const blocked = families.every((family) => {
      const key = family === 4 ? 'v4' : 'v6';
      const protocols = r.protocol === 'any' && (r.sport[0] > 0 || r[key][0] > 0) ? ['tcp', 'udp'] : [r.protocol];
      return protocols.every((protocol) => {
        const match = prior.find(
          (p) =>
            (p.family === undefined || p.family === family) &&
            (p.protocol === 'any' || p.protocol === protocol) &&
            (p.mark === undefined || (p.mark === r.mark && !(ignoresMarks && r.preset && !p.preset))) &&
            covers(p.sport, r.sport) &&
            covers(p[key], r[key]) &&
            covered(p.src, r.src, family, owners) &&
            includes(p.dst, r.dst),
        );
        if (match === undefined) return false;
        blockers.add(match.index);
        return true;
      });
    });
    if (blocked) result.set(r.index, [...blockers]);
    prior.push(r);
  }
  return result;
}
