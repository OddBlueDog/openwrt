import { isMac } from '@/lib/schemas';
import { anyDevice, deviceKey, deviceFor, matchesDevice, type PriorityDevice } from './priority-devices';
import { ruleProblem, portSummary, type PriorityRule, type Service } from './priority-presets';

// The kernel's Diffserv4 table and MilkFlint's default AP QoS map.
export const priorityMap = {
  normal: { code: 'CS0', dscp: 0, cake: 'Best effort', up: 0 },
  background: { code: 'LE', dscp: 1, cake: 'Bulk', up: 1 },
  gaming: { code: 'CS4', dscp: 32, cake: 'Voice', up: 4 },
  video: { code: 'AF41', dscp: 34, cake: 'Video', up: 4 },
  voice: { code: 'EF', dscp: 46, cake: 'Voice', up: 6 },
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
  if (mark === 0) return 'Unmarked (0)';
  const name = codepoints[mark];
  return name === undefined ? 'DSCP ' + String(mark) : name + ' (' + String(mark) + ')';
}

export function ruleSummary(rule: PriorityRule, devices: PriorityDevice[]): string {
  const device = rule.device === anyDevice ? 'Any device' : (deviceFor(devices, rule.device)?.name ?? rule.device);
  const ports = rule.ports === '' && (rule.sourcePorts ?? '') === '' && (rule.ports6 ?? '') === '' ? '' : portSummary(rule);
  const protocol = rule.protocol === 'any' ? '' : rule.protocol.toUpperCase();
  const mark = rule.preset === true ? 'Main LAN unmarked' : rule.matchDscp === undefined ? '' : markingLabel(rule.matchDscp);
  return [device, [protocol, ports].filter(Boolean).join(' '), rule.subnet, mark].filter(Boolean).join(' · ');
}

/** Each search word can match a different column. A single port can also
 * find an explicit range, without matching every unrestricted service. */
export function matchesRule(rule: PriorityRule, index: number, device: PriorityDevice | undefined, search: string): boolean {
  if (search.trim() === '') return true;
  const output = priorityMap[rule.priority];
  const incoming =
    rule.preset === true
      ? 'Main LAN unmarked preset'
      : rule.matchDscp === undefined
        ? 'Any marking'
        : markingLabel(rule.matchDscp);
  const text = [
    rule.name,
    rule.device === anyDevice ? 'Any device' : rule.device,
    rule.protocol,
    portSummary(rule),
    rule.subnet,
    incoming,
    rule.preset === true ? '' : 'Override',
    rule.enabled ? 'Enabled' : 'Disabled',
    rule.priority,
    output.code,
    'DSCP ' + String(output.dscp),
    output.cake,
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

// hostapd lists DSCP exceptions first, followed by eight inclusive ranges.
// A custom map can also leave a codepoint unspecified.
function userPriority(priority: Service['priority'], map: string): number | undefined {
  const { dscp, up } = priorityMap[priority];
  if (map === '') return up;
  const parts = map.split(',');
  const ranges = parts.length - 16;
  if (ranges < 0 || ranges > 42 || ranges % 2 !== 0 || parts.some((s) => !/^\d{1,3}$/.test(s))) return undefined;
  const numbers = parts.map(Number);
  for (let i = 0; i < ranges; i += 2) {
    if (numbers[i] === dscp) return numbers[i + 1];
  }
  for (let i = 0; i < 8; i++) {
    const j = ranges + i * 2;
    if ((numbers[j] ?? 255) <= dscp && (numbers[j + 1] ?? -1) >= dscp) return i;
  }
  return undefined;
}

export function wifiPriority(priority: Service['priority'], maps: string[] | undefined): string {
  const categories = ['Best effort', 'Background', 'Background', 'Best effort', 'Video', 'Video', 'Voice', 'Voice'];
  const queue = (s: string): string => categories[userPriority(priority, s) ?? -1] ?? 'Custom map';
  const results = new Set((maps === undefined || maps.length === 0 ? [''] : maps).map(queue));
  return [...results].join(' / ');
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
export function shadowedRules(rules: PriorityRule[], ignoresMarks = false): Map<number, number[]> {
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
            includes(p.src, r.src) &&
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
