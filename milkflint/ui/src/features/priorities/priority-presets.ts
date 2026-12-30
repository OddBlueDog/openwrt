import { tx } from '@/i18n/core';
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
  const dest = s.ports === '' ? tx('priorities', 'priorityPresets.anyPort') : s.ports;
  const family =
    (s.ports6 ?? '') === '' ? dest : tx('priorities', 'priorityPresets.family', { ipv4: dest, ipv6: s.ports6 ?? '' });
  return source === '' ? family : tx('priorities', 'priorityPresets.portRange', { source, destination: family });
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

interface RuleIssue {
  field: 'name' | 'device' | 'subnet' | 'ports' | 'source-ports' | 'ports6';
  message: string;
}

export function ruleProblem(r: PriorityRule): string | undefined {
  return ruleIssue(r)?.message;
}

export function ruleIssue(r: PriorityRule): RuleIssue | undefined {
  if (r.name !== undefined && !validName(r.name))
    return { field: 'name', message: tx('priorities', 'priorityPresets.useUpTo64CharactersForThe') };
  if (r.device !== anyDevice && !isSourceAddress(r.device))
    return { field: 'device', message: tx('priorities', 'priorityPresets.chooseADeviceOrEnterAnIP') };
  if (r.subnet !== '' && r.device !== anyDevice && !isMac(r.device) && r.device.includes(':') !== r.subnet.includes(':'))
    return { field: 'subnet', message: tx('priorities', 'priorityPresets.useTheSameIPVersionForThe') };
  return serviceIssue(r);
}

function validName(name: string): boolean {
  return name.length <= 64 && !/[\p{Cc}\p{Cs}]/u.test(name);
}

export function serviceProblem(r: Service): string | undefined {
  return serviceIssue(r)?.message;
}

function serviceIssue(r: Service): RuleIssue | undefined {
  if (r.subnet !== '' && !isSubnet(r.subnet))
    return { field: 'subnet', message: tx('priorities', 'priorityPresets.enterADestinationSubnetSuchAs203') };
  if (r.priority === 'gaming' && r.protocol !== 'udp')
    return { field: 'ports', message: tx('priorities', 'priorityPresets.gamingNeedsUDPAndTheGamesOwn') };
  const promotion = r.priority !== 'normal' && r.priority !== 'background';
  const source = r.sourcePorts ?? '';
  if (promotion && (r.protocol === 'any' || (r.ports === '' && source === '')))
    return { field: 'ports', message: tx('priorities', 'priorityPresets.chooseAProtocolAndASpecificSource') };
  for (const [field, port] of [
    ['source-ports', source],
    ['ports', r.ports],
    ['ports6', r.ports6 ?? ''],
  ] as const) {
    if (port !== '' && !validPort(port)) return { field, message: tx('priorities', 'priorityPresets.enterAPortOrRangeBetween1') };
    if (promotion && /^0*1-65535$/.test(port))
      return { field, message: tx('priorities', 'priorityPresets.chooseANarrowerPortRangeForThis') };
  }
  if (r.matchDscp !== undefined && (!Number.isInteger(r.matchDscp) || r.matchDscp < 0 || r.matchDscp > 63))
    return { field: 'name', message: tx('priorities', 'priorityPresets.chooseAnExistingDSCPValueFrom0') };
  if (r.preset === true && (r.priority !== 'gaming' || (r.matchDscp ?? 0) !== 0))
    return { field: 'name', message: tx('priorities', 'priorityPresets.theMainLANGamingPresetNeedsUnmarked') };
  return undefined;
}

const size = (value: unknown): number => new TextEncoder().encode(JSON.stringify(value)).length;
export const maxRules = 64;
export const maxRuleBytes = 16384;
export const maxImportBytes = 65536;
export const maxServices = 16;

export function rulesProblem(rules: PriorityRule[]): string | undefined {
  if (rules.length > maxRules) return tx('priorities', 'priorityPresets.useUpTo64Rules');
  if (size(rules) > maxRuleBytes) return tx('priorities', 'priorityPresets.theseRulesExceed16KiBShortenNames');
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
  if (items.length > 64) return tx('priorities', 'priorityPresets.keepUpTo64PersonalPresets');
  if (size(items) > 16384) return tx('priorities', 'priorityPresets.thePresetLibraryExceeds16KiBRemove');
  const names = new Set(reserved.map((b) => key(b.name)));
  for (const item of items) {
    if (!validName(item.name) || item.name.trim() === '') return tx('priorities', 'priorityPresets.giveThePresetANameOfUp');
    if (names.has(key(item.name))) return tx('priorities', 'priorityPresets.thatPresetNameIsAlreadyInUse');
    names.add(key(item.name));
    if (item.services.length === 0 || item.services.length > maxServices)
      return tx('priorities', 'priorityPresets.include1To16ServicesPerPreset');
    const seen = new Set<string>();
    for (const s of item.services) {
      const error = serviceProblem(s);
      if (error !== undefined) return error;
      const id = serviceKey(s);
      if (seen.has(id)) return tx('priorities', 'priorityPresets.removeDuplicateServicesFromThePreset');
      seen.add(id);
    }
  }
  return undefined;
}

type Result<T> = { value: T; error?: never } | { error: string; value?: never };

// Return only the additions for a preview. Apply all or none. A disabled
// rule stays disabled and counts as an existing copy.
export function expandPreset(preset: AppPreset, devices: string[], existing: PriorityRule[]): Result<PriorityRule[]> {
  if (devices.length > 1 && devices.includes(anyDevice))
    return { error: tx('priorities', 'priorityPresets.chooseEitherAnyDeviceOrSpecificSources') };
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
        return { error: tx('priorities', 'priorityPresets.tooManyRulesSelectFewerDevicesOr') };
    }
  }
  if (additions.length === 0)
    return {
      error:
        devices.length === 0
          ? tx('priorities', 'priorityPresets.chooseASource')
          : tx('priorities', 'priorityPresets.theseRulesAlreadyExistCheckDisabledRules'),
    };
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
  if (new TextEncoder().encode(source).length > maxImportBytes)
    return { error: tx('priorities', 'presetDialog.chooseAPresetFileUpTo64') };
  let json: unknown;
  try {
    json = JSON.parse(source);
  } catch {
    return { error: tx('priorities', 'priorityPresets.theFileIsNotValidJSON') };
  }
  const parsed = transfer.safeParse(json);
  if (!parsed.success) return { error: tx('priorities', 'priorityPresets.chooseAMilkFlintApplicationPresetFileVersion') };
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
  if (additions.length === 0) return { error: tx('priorities', 'priorityPresets.allThesePresetsAreAlreadyInYour') };
  const problem = libraryProblem([...existing, ...additions]);
  return problem === undefined ? { value: additions } : { error: problem };
}
