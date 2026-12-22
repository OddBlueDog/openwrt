// A template describes services only. Applying it copies those services into
// the ordinary ordered rule list. It never shares a device or a live counter.
import { z } from 'zod';
import { isMac } from '@/lib/schemas';
import { anyDevice, deviceKey, isSourceAddress, isSubnet } from './priority-devices';

// Highest CAKE queue first, breaking ties by the default Wi-Fi queue.
export const priorities = ['voice', 'gaming', 'video', 'normal', 'background'] as const;
export const protocols = ['any', 'tcp', 'udp'] as const;
const service = z.strictObject({
  priority: z.enum(priorities),
  protocol: z.enum(protocols),
  ports: z.string(),
  sourcePorts: z.string().optional(),
  matchDscp: z.int().min(0).max(63).optional(),
  subnet: z.string(),
  preset: z.boolean().optional(),
  ports6: z.string().optional(),
});
export type Service = z.infer<typeof service>;

export function portSummary(s: Service): string {
  const source = s.sourcePorts ?? '';
  const dest = s.ports === '' ? 'any port' : s.ports;
  const family = (s.ports6 ?? '') === '' ? dest : dest + ' (IPv4) · ' + (s.ports6 ?? '') + ' (IPv6)';
  return source === '' ? family : 'from ' + source + ' to ' + family;
}

export const rule = service.extend({
  device: z.string(),
  enabled: z.boolean(),
  name: z.string().optional(),
});
export const presetSchema = z.strictObject({ name: z.string(), services: z.array(service) });
export type AppPreset = z.infer<typeof presetSchema>;
export type PriorityRule = z.infer<typeof rule>;
export function newRule(device = '', preset = false): PriorityRule {
  return {
    enabled: true,
    device,
    priority: preset ? 'gaming' : 'normal',
    protocol: preset ? 'udp' : 'any',
    subnet: '',
    ports: preset ? '19132' : '',
    preset,
    ports6: preset ? '19133' : '',
  };
}

const validPort = (s: string): boolean => {
  if (!/^\d{1,5}(-\d{1,5})?$/.test(s)) return false;
  const [lo, hi = lo] = s.split('-').map(Number);
  return lo !== undefined && hi !== undefined && lo >= 1 && lo <= hi && hi <= 65535;
};

export function ruleProblem(r: PriorityRule): string | undefined {
  if (r.name !== undefined && !validName(r.name)) return 'Use up to 64 characters for the rule name.';
  if (r.device !== anyDevice && !isSourceAddress(r.device))
    return 'Choose a device or enter an IP, MAC or subnet such as 192.168.1.0/24.';
  if (r.subnet !== '' && r.device !== anyDevice && !isMac(r.device) && r.device.includes(':') !== r.subnet.includes(':'))
    return 'Use the same IP version for the source and destination.';
  return serviceProblem(r);
}

function validName(name: string): boolean {
  return name.length <= 64 && !/[\p{Cc}\p{Cs}]/u.test(name);
}

export function serviceProblem(r: Service): string | undefined {
  if (r.subnet !== '' && !isSubnet(r.subnet)) return 'Enter a destination subnet such as 203.0.113.0/24.';
  if (r.priority === 'gaming' && r.protocol !== 'udp') return 'Gaming needs UDP and the game’s own port or range.';
  const promotion = r.priority !== 'normal' && r.priority !== 'background';
  const source = r.sourcePorts ?? '';
  if (promotion && (r.protocol === 'any' || (r.ports === '' && source === '')))
    return 'Choose a protocol and a specific source or destination port or range.';
  for (const port of [source, r.ports, r.ports6 ?? '']) {
    if (port !== '' && !validPort(port)) return 'Enter a port or range between 1 and 65535.';
    if (promotion && /^0*1-65535$/.test(port)) return 'Choose a narrower port range for this priority.';
  }
  if (r.matchDscp !== undefined && (!Number.isInteger(r.matchDscp) || r.matchDscp < 0 || r.matchDscp > 63))
    return 'Choose an existing DSCP value from 0 to 63.';
  if (r.preset === true && (r.priority !== 'gaming' || (r.matchDscp ?? 0) !== 0))
    return 'The main LAN gaming preset needs unmarked traffic.';
  return undefined;
}

const size = (value: unknown): number => new TextEncoder().encode(JSON.stringify(value)).length;
export const maxRules = 64;
export const maxRuleBytes = 16384;
export const maxImportBytes = 65536;
export const maxServices = 16;

export function rulesProblem(rules: PriorityRule[]): string | undefined {
  if (rules.length > maxRules) return 'Use up to 64 rules.';
  if (size(rules) > maxRuleBytes) return 'These rules exceed 16 KiB. Shorten names or remove some rules.';
  for (const r of rules) {
    const error = ruleProblem(r);
    if (error !== undefined) return error;
  }
  return undefined;
}

// Only copy the service. A spread of the whole rule would export device addresses.
export function fromRule(r: PriorityRule): AppPreset {
  const { priority, protocol, ports, sourcePorts, subnet, preset, ports6, matchDscp } = r;
  const s: Service = { priority, protocol, ports, subnet };
  if (preset !== undefined) s.preset = preset;
  if (ports6 !== undefined) s.ports6 = ports6;
  if (sourcePorts !== undefined) s.sourcePorts = sourcePorts;
  if (matchDscp !== undefined) s.matchDscp = matchDscp;
  return { name: r.name ?? '', services: [s] };
}

// Riot's game client ranges are disjoint (its connectivity guide lists
// them). Keep launcher, voice and patch traffic out of the template.
export const league: AppPreset = {
  name: 'League of Legends',
  services: ['5000-5500', '7000-8000'].map((ports) => ({ priority: 'gaming', protocol: 'udp', ports, subnet: '', preset: true })),
};
export const bedrock: AppPreset = { ...fromRule(newRule('', true)), name: 'Minecraft Bedrock' };
// These two names were reserved in the original transfer format. New
// catalogue entries must never invalidate existing personal libraries.
const reserved = [league, bedrock];
const key = (name: string): string => name.normalize('NFC').trim().toLowerCase();
function serviceKey(s: Service): string {
  return JSON.stringify([
    s.priority,
    s.protocol,
    s.sourcePorts ?? '',
    s.ports,
    s.ports6 ?? '',
    s.subnet,
    s.preset ?? false,
    s.preset === true ? 0 : s.matchDscp,
  ]);
}

export function libraryProblem(items: AppPreset[]): string | undefined {
  if (items.length > 64) return 'Keep up to 64 personal presets.';
  if (size(items) > 16384) return 'The preset library exceeds 16 KiB. Remove some services or presets.';
  const names = new Set(reserved.map((b) => key(b.name)));
  for (const item of items) {
    if (!validName(item.name) || item.name.trim() === '') return 'Give the preset a name of up to 64 characters.';
    if (names.has(key(item.name))) return 'That preset name is already in use.';
    names.add(key(item.name));
    if (item.services.length === 0 || item.services.length > maxServices) return 'Include 1 to 16 services per preset.';
    const seen = new Set<string>();
    for (const s of item.services) {
      const error = serviceProblem(s);
      if (error !== undefined) return error;
      const id = serviceKey(s);
      if (seen.has(id)) return 'Remove duplicate services from the preset.';
      seen.add(id);
    }
  }
  return undefined;
}

type Result<T> = { value: T; error?: never } | { error: string; value?: never };

// Return only the additions for a preview. Apply all or none. A disabled
// rule stays disabled and counts as an existing copy.
export function expandPreset(preset: AppPreset, devices: string[], existing: PriorityRule[]): Result<PriorityRule[]> {
  if (devices.length > 1 && devices.includes(anyDevice)) return { error: 'Choose either Any device or specific sources.' };
  const additions: PriorityRule[] = [];
  const ruleKey = (r: PriorityRule): string => deviceKey(r.device) + '|' + serviceKey(r);
  const seen = new Set(existing.map(ruleKey));
  for (const device of devices) {
    for (const service of preset.services) {
      const r = { ...service, enabled: true, name: preset.name, device: device.trim() };
      const error = ruleProblem(r);
      if (error !== undefined) return { error };
      const id = ruleKey(r);
      if (seen.has(id)) continue;
      seen.add(id);
      additions.push(r);
      if (existing.length + additions.length > maxRules)
        return { error: 'Too many rules. Select fewer devices or free some of the 64 rule slots.' };
    }
  }
  if (additions.length === 0)
    return { error: devices.length === 0 ? 'Choose a source.' : 'These rules already exist. Check disabled rules too.' };
  const error = rulesProblem([...existing, ...additions]);
  return error === undefined ? { value: additions } : { error };
}

const transfer = z.strictObject({
  format: z.literal('milkflint-priorities'),
  version: z.literal(1),
  presets: z.array(presetSchema).min(1).max(64),
});
export function exportPresets(presets: AppPreset[]): string {
  return JSON.stringify(transfer.parse({ format: 'milkflint-priorities', version: 1, presets }), null, 2);
}

export function importPresets(source: string, existing: AppPreset[]): Result<AppPreset[]> {
  if (new TextEncoder().encode(source).length > maxImportBytes) return { error: 'Choose a preset file up to 64 KiB.' };
  let json: unknown;
  try {
    json = JSON.parse(source);
  } catch {
    return { error: 'The file is not valid JSON.' };
  }
  const parsed = transfer.safeParse(json);
  if (!parsed.success) return { error: 'Choose a MilkFlint application preset file (version 1).' };
  const incoming = parsed.data.presets;
  const error = libraryProblem(incoming);
  if (error !== undefined) return { error };
  const additions: AppPreset[] = [];
  const names = new Set(existing.map((p) => key(p.name)));
  for (const item of incoming) {
    const same = existing.find((p) => key(p.name) === key(item.name));
    if (same?.services.map(serviceKey).join('|') === item.services.map(serviceKey).join('|')) continue;
    let name = item.name.trim();
    for (let i = 2; names.has(key(name)); i++) {
      const suffix = ' (' + String(i) + ')';
      name =
        item.name
          .trim()
          .slice(0, 64 - suffix.length)
          .replace(/[\p{Cs}]$/u, '')
          .trimEnd() + suffix;
    }
    names.add(key(name));
    additions.push({ ...item, name });
  }
  if (additions.length === 0) return { error: 'All these presets are already in your library.' };
  const problem = libraryProblem([...existing, ...additions]);
  return problem === undefined ? { value: additions } : { error: problem };
}
