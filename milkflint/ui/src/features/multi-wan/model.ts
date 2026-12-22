import { z } from 'zod';
import { type BuiltinPort, isIpv6 } from '@/lib/api/network';
import { reconcile, type Wanted } from '@/lib/api/owned';
import { bool, list, str, type Change, type Section } from '@/lib/api/uci';
import { isIpv4, isPortOrRange } from '@/lib/schemas';
import { wanName, wanTable } from './sections';
import { isNetwork, type Family } from '../static-routes/model';

export interface Config {
  network: Section[];
  firewall: Section[];
  mwan3: Section[];
  ports: BuiltinPort[];
}
const familySchema = z.enum(['ipv4', 'ipv6']);
const line = z.object({
  name: z.string(),
  family: familySchema,
  port: z.string(),
  targets: z.string(),
  reliability: z.string(),
  interval: z.string(),
  timeout: z.string(),
  down: z.string(),
  up: z.string(),
  weight: z.string(),
  tier: z.string(),
});
const rule = z.object({
  family: familySchema,
  source: z.string(),
  destination: z.string(),
  proto: z.enum(['all', 'tcp', 'udp']),
  port: z.string(),
  link: z.string(),
  sticky: z.boolean(),
  fallback: z.boolean(),
});
const fields = z.object({
  enabled: z.boolean(),
  strategy: z.enum(['backup', 'balance', 'custom']),
  links: z.array(line),
  rules: z.array(rule),
});
export type WanLine = z.infer<typeof line>;
export type WanRule = z.infer<typeof rule>;
export type Plan = z.infer<typeof fields>;
const familyOf = (s: Section): Family => (str(s, 'family') === 'ipv6' ? 'ipv6' : 'ipv4');
const globals = (c: Config) => c.mwan3.find((s) => s['.name'] === 'globals');
// Follow the same zone as the primary uplink, including a renamed WAN.
const wanZone = (c: Config) => {
  const matches = c.firewall.filter(
    (s) => s['.type'] === 'zone' && bool(s, 'enabled', true) && list(s, 'network').includes('wan'),
  );
  const zone = matches[0];
  return matches.length === 1 && !list(zone, 'network').includes('lan') ? zone : undefined;
};
const bridge = (c: Config) =>
  c.network.find(
    (s) =>
      s['.type'] === 'device' &&
      str(s, 'type') === 'bridge' &&
      str(s, 'name') ===
        str(
          c.network.find((n) => n['.name'] === 'lan'),
          'device',
        ),
  );
const managed = (s: Section) => bool(s, 'mf_managed');
export const customConfig = (c: Config): boolean =>
  globals(c)?.['.type'] !== 'globals' ||
  Number(str(globals(c), 'mmx_mask') ?? '0x3F00') !== 0x3f00 ||
  c.mwan3.some((s) => s !== globals(c) && !managed(s));
export const targets = (l: WanLine): string[] => l.targets.split(/[\s,]+/).filter(Boolean);
export function newLine(name: string, family: Family, port = ''): WanLine {
  return {
    name,
    port,
    family,
    targets: family === 'ipv6' ? '2606:4700:4700::1111 2001:4860:4860::8888' : '1.1.1.1 8.8.8.8',
    reliability: '1',
    timeout: '2',
    interval: '5',
    down: '3',
    up: '3',
    weight: '1',
    tier: '1',
  };
}
function ownedPort(s: Section): boolean {
  const dev = str(s, 'device') ?? '';
  return (
    s['.type'] === 'interface' && managed(s) && /^lan\d+$/.test(dev) && s['.name'] === wanName(dev) && str(s, 'proto') === 'dhcp'
  );
}

function plainBridge(c: Config): Section | undefined {
  const br = bridge(c);
  return br &&
    !bool(br, 'vlan_filtering') &&
    !c.network.some((s) => s['.type'] === 'bridge-vlan' && str(s, 'device') === str(br, 'name'))
    ? br
    : undefined;
}
function inUse(c: Config, device: string, br?: Section): boolean {
  return c.network.some(
    (s) =>
      s !== br &&
      !ownedPort(s) &&
      (s['.name'] === wanName(device) ||
        ['device', 'ifname', 'ports'].some((key) => list(s, key).some((d) => d.split(/[.:]/)[0] === device))),
  );
}
// A VLAN or custom bridge added since activation must never receive a modem port implicitly.
export function canReturn(c: Config, port: string): boolean {
  const old = c.network.find((s) => ownedPort(s) && str(s, 'device') === port);
  const br = plainBridge(c);
  return !!old && !!br && str(br, 'name') === (str(old, 'mf_bridge') ?? 'br-lan') && !inUse(c, port, br);
}
export function candidates(c: Config): WanLine[] {
  const zone = wanZone(c);
  if (!zone) return [];
  const names = list(zone, 'network');
  const existing = c.network
    .filter(
      (s) =>
        s['.type'] === 'interface' &&
        names.includes(s['.name']) &&
        !managed(s) &&
        // mwan3 puts the name after mwan3_iface_in_ in a chain's, which iptables takes 28 letters of
        /^[a-zA-Z0-9_]{1,13}$/.test(s['.name']) &&
        !['lan', 'loopback', 'globals'].includes(s['.name']) &&
        !s['.name'].startsWith('mf_') &&
        !['none', 'wireguard'].includes(str(s, 'proto') ?? 'none') &&
        bool(s, 'defaultroute', true) &&
        bool(s, 'auto', true) &&
        !bool(s, 'disabled'),
    )
    .map((s) =>
      newLine(
        s['.name'],
        str(s, 'proto') === 'dhcpv6' || (str(s, 'proto') !== 'dhcp' && s['.name'].endsWith('6')) ? 'ipv6' : 'ipv4',
      ),
    );
  const br = plainBridge(c);
  const ports = new Set(c.network.filter(ownedPort).map((s) => str(s, 'device') ?? ''));
  for (const p of c.ports) {
    if (p.role === 'lan' && /^lan\d+$/.test(p.device) && list(br, 'ports').includes(p.device) && !inUse(c, p.device, br))
      ports.add(p.device);
  }
  return [...existing, ...[...ports].map((p) => newLine(wanName(p), 'ipv4', p))];
}
export function readPlan(c: Config): Plan {
  const g = globals(c);
  const stored = c.mwan3.filter((s) => s['.type'] === 'interface' && managed(s));
  const links = stored.map((s) => {
    const base = newLine(s['.name'], familyOf(s), str(s, 'mf_port') ?? '');
    for (const k of ['reliability', 'interval', 'timeout', 'up', 'down'] as const) base[k] = str(s, k) ?? base[k];
    return {
      ...base,
      targets: list(s, 'track_ip').join(' '),
      weight: str(s, 'mf_weight') ?? '1',
      tier: str(s, 'mf_tier') ?? '1',
    };
  });
  if (links.length === 0) links.push(...candidates(c).filter((l) => l.name === 'wan'));
  const rules = c.mwan3
    .filter((s) => s['.type'] === 'rule' && str(s, 'mf_link') !== undefined)
    .map((s): WanRule => {
      const proto = str(s, 'proto');
      return {
        family: familyOf(s),
        link: str(s, 'mf_link') ?? '',
        proto: proto === 'tcp' || proto === 'udp' ? proto : 'all',
        source: str(s, 'src_ip') ?? '',
        destination: str(s, 'dest_ip') ?? '',
        port: (str(s, 'dest_port') ?? '').replace(':', '-'),
        sticky: bool(s, 'sticky'),
        fallback: bool(s, 'mf_fallback'),
      };
    });
  const strategy = str(g, 'mf_strategy');
  return {
    enabled: bool(g, 'enabled'),
    strategy: strategy === 'balance' || strategy === 'custom' ? strategy : 'backup',
    links,
    rules,
  };
}
export function priority(p: Plan, l: WanLine): number {
  return p.strategy === 'backup'
    ? p.links.filter((x) => x.family === l.family).indexOf(l) + 1
    : p.strategy === 'balance'
      ? 1
      : Number(l.tier);
}
const integer = (v: string, max: number) => /^[1-9]\d*$/.test(v) && Number(v) <= max;
export function lineError(l: WanLine): string | undefined {
  const ips = targets(l);
  if (ips.length === 0 || ips.some((ip) => (l.family === 'ipv4' ? !isIpv4(ip) : !isIpv6(ip))))
    return 'Enter ping targets for this address family, separated by spaces.';
  if (new Set(ips).size !== ips.length) return 'Enter each target once.';
  if (!integer(l.reliability, ips.length)) return 'Required replies must be between 1 and the number of targets.';
  if (!integer(l.interval, 3600) || !integer(l.timeout, 60) || Number(l.timeout) > Number(l.interval))
    return 'Use a 1–3600 second interval and a timeout up to 60 seconds, no longer than the interval.';
  if (!integer(l.up, 100) || !integer(l.down, 100)) return 'Use 1–100 checks for failure and recovery.';
  if (!integer(l.weight, 1000) || !integer(l.tier, 255)) return 'Weight must be 1–1000 and priority 1–255.';
  return undefined;
}
export function ruleError(r: WanRule, links: WanLine[]): string | undefined {
  if (!links.some((l) => l.name === r.link && l.family === r.family)) return 'Choose a link of the same address family.';
  if (r.source.length === 0 && r.destination.length === 0 && r.port.length === 0 && r.proto === 'all')
    return 'Choose a source, destination or protocol to match.';
  if ([r.source, r.destination].some((ip) => ip !== '' && !isNetwork(ip, r.family)))
    return 'Enter an address or subnet for this address family.';
  if (r.port.length > 0 && (r.proto === 'all' || !isPortOrRange(r.port)))
    return 'Choose TCP or UDP and use a port or a range such as 8000–8010.';
  return undefined;
}
export function planError(p: Plan, c: Config): string | undefined {
  if (customConfig(c)) return 'An existing mwan3 configuration is managed outside MilkFlint.';
  const names = new Set(p.links.map((l) => l.name));
  if (names.size !== p.links.length) return 'Choose different links.';
  if (p.enabled && !p.links.some((l) => p.links.some((o) => l.family === o.family && o.name !== l.name)))
    return 'Add a second connection of the same address family.';
  if (p.enabled) {
    // These IDs are shared with the package's routing patch. The 6-bit
    // mask reserves marks 61–63 for blackhole, unreachable and default.
    if (p.links.length > 60) return 'Multi-WAN supports up to 60 links.';
    const clash = c.network.find((s) => {
      const pref = Number(str(s, 'priority'));
      return (
        ['lookup', 'table', 'ip4table', 'ip6table'].some((key) => wanTable(Number(str(s, key)), p.links.length)) ||
        (['rule', 'rule6'].includes(s['.type']) &&
          (pref === 6061 || pref === 6062 || [5000, 6000, 7000].some((base) => pref > base && pref <= base + p.links.length)))
      );
    });
    if (clash) return 'Routing conflict with network.' + clash['.name'] + '. Change its table or rule priority in LuCI first.';
  }
  const choices = candidates(c);
  const ports = p.links.filter((l) => l.port.length > 0);
  if (
    p.enabled &&
    ports.some((l) => list(plainBridge(c), 'ports').includes(l.port)) &&
    list(plainBridge(c), 'ports').every((port) => ports.some((l) => l.port === port))
  )
    return 'Keep at least one LAN port for local access.';
  for (const l of p.links) {
    const choice = choices.find((o) => o.name === l.name && o.port === l.port);
    const iface = c.network.find((s) => s['.name'] === l.name);
    if (p.enabled && !choice) return 'Remove or reconnect the missing link ' + l.name + '.';
    if (
      p.enabled &&
      choice &&
      choice.family !== l.family &&
      (l.port !== '' || ['dhcp', 'dhcpv6'].includes(str(iface, 'proto') ?? ''))
    )
      return 'Use ' + choice.family.toUpperCase() + ' for ' + label(l) + '.';
    if (p.enabled && (str(iface, l.family === 'ipv4' ? 'ip4table' : 'ip6table') ?? 'main') !== 'main')
      return label(l) + ' uses a separate routing table. Choose a link with a default route in the main table.';
    if (
      p.enabled &&
      l.port !== '' &&
      (inUse(c, l.port, plainBridge(c)) ||
        c.firewall.some(
          (s) =>
            s['.type'] === 'zone' &&
            s !== wanZone(c) &&
            (list(s, 'network').includes(l.name) || list(s, 'device').includes(l.port)),
        ))
    )
      return label(l) + ' is already in use by another network or firewall zone.';
    const error = lineError(l);
    if (error !== undefined) return l.name + ' · ' + error;
  }
  for (const [i, r] of p.rules.entries()) {
    const error = ruleError(r, p.links);
    if (error !== undefined) return 'Rule ' + String(i + 1) + ' · ' + error;
  }
  return undefined;
}
export function schema(c: Config): z.ZodType<Plan, Plan> {
  return fields.superRefine((p, ctx) => {
    const error = planError(p, c);
    if (error !== undefined) ctx.addIssue({ code: 'custom', message: error, path: ['links'] });
  });
}

// Each member belongs to a priority tier. Equal priorities split new flows.
// The rule sections stay in file order, with the family defaults always last.
export function changes(p: Plan, c: Config): Change[] {
  const error = planError(p, c);
  if (error !== undefined) throw new Error(error);
  const wanted: Wanted[] = [];
  const config = 'mwan3';
  const add = (type: string, name: string, values: Wanted['values']) =>
    wanted.push({ config, type, name, values: { mf_managed: '1', ...values } });
  wanted.push({ config, type: 'globals', name: 'globals', values: { enabled: p.enabled ? '1' : '0', mf_strategy: p.strategy } });
  const owned = c.mwan3.filter(managed).map((s) => ({ config, name: s['.name'] }));
  const byFamily = new Map<Family, string[]>();
  for (const [i, l] of p.links.entries()) {
    add('interface', l.name, {
      enabled: '1',
      family: l.family,
      track_method: 'ping',
      track_ip: targets(l),
      reliability: l.reliability,
      timeout: l.timeout,
      interval: l.interval,
      up: l.up,
      down: l.down,
      mf_weight: l.weight,
      mf_tier: l.tier,
      mf_port: l.port,
    });
    const member = 'mf_m' + String(i);
    add('member', member, { interface: l.name, metric: String(priority(p, l)), weight: l.weight });
    const group = byFamily.get(l.family) ?? [];
    group.push(member);
    byFamily.set(l.family, group);
  }
  // With no link healthy the usual route is still tried: a provider that
  // answers no pings would otherwise leave a working line unused.
  for (const [family, members] of byFamily) add('policy', 'mf_' + family, { use_member: members, last_resort: 'default' });
  for (const [i, r] of p.rules.entries()) {
    const n = String(i);
    const members: string[] = [];
    for (const [j, l] of p.links.entries()) {
      if (l.family !== r.family || (!r.fallback && l.name !== r.link)) continue;
      const id = 'mf_r' + n + 'm' + String(j);
      members.push(id);
      add('member', id, { interface: l.name, metric: l.name === r.link ? '1' : '2', weight: l.weight });
    }
    // "only this link" means it, up or down
    add('policy', 'mf_p' + n, { use_member: members, last_resort: r.fallback ? 'default' : 'unreachable' });
    add('rule', 'mf_rule' + n, {
      family: r.family,
      proto: r.proto,
      src_ip: r.source,
      dest_ip: r.destination,
      dest_port: r.port.replace('-', ':'),
      sticky: r.sticky ? '1' : '0',
      mf_link: r.link,
      mf_fallback: r.fallback ? '1' : '0',
      use_policy: 'mf_p' + n,
    });
  }
  for (const family of byFamily.keys())
    add('rule', 'mf_default_' + family, {
      family,
      dest_ip: family === 'ipv4' ? '0.0.0.0/0' : '::/0',
      use_policy: 'mf_' + family,
    });
  const result = reconcile(wanted, owned, { mwan3: c.mwan3 });
  const order = wanted.map((w) => w.name);
  if (order.join() !== c.mwan3.map((s) => s['.name']).join()) result.push({ op: 'order', config, sections: order });
  return [...uplinkChanges(p, c), ...result];
}

function uplinkChanges(p: Plan, c: Config): Change[] {
  const out: Change[] = [];
  const old = c.network.filter(ownedPort);
  const active = p.enabled ? p.links : [];
  const ports = active.filter((l) => l.port.length > 0);
  const br = plainBridge(c),
    zone = wanZone(c);
  if (old.length > 0 || ports.length > 0) {
    const local = new Set(list(br, 'ports'));
    const wan = new Set(list(zone, 'network'));
    for (const s of old) {
      if (ports.some((l) => l.name === s['.name'])) continue;
      out.push({ op: 'delete', config: 'network', section: s['.name'] });
      wan.delete(s['.name']);
      const port = str(s, 'device');
      if (port !== undefined && canReturn(c, port)) local.add(port);
    }
    for (const l of ports) {
      local.delete(l.port);
      wan.add(l.name);
    }
    if (br && [...local].join() !== list(br, 'ports').join())
      out.push({ op: 'set', config: 'network', section: br['.name'], values: { ports: [...local] } });
    if (zone && [...wan].join() !== list(zone, 'network').join())
      out.push({ op: 'set', config: 'firewall', section: zone['.name'], values: { network: [...wan] } });
  }
  // Different route metrics are required even with equal policy weights.
  for (const [i, l] of active.entries()) {
    const values = { metric: String((i + 1) * 10) };
    const existing = c.network.find((s) => s['.name'] === l.name);
    if (!existing)
      out.push({
        op: 'add',
        config: 'network',
        type: 'interface',
        name: l.name,
        values: { ...values, device: l.port, proto: 'dhcp', mf_managed: '1', mf_bridge: str(br, 'name') ?? 'br-lan' },
      });
    else if (l.port.length === 0 && str(existing, 'mf_metric') === undefined)
      out.push({
        op: 'set',
        config: 'network',
        section: l.name,
        values: { ...values, mf_metric: str(existing, 'metric') ?? 'unset' },
      });
    else if (str(existing, 'metric') !== values.metric) out.push({ op: 'set', config: 'network', section: l.name, values });
  }
  for (const s of c.network) {
    const saved = str(s, 'mf_metric');
    if (
      saved === undefined ||
      !c.mwan3.some((m) => managed(m) && m['.type'] === 'interface' && m['.name'] === s['.name']) ||
      active.some((l) => l.name === s['.name'])
    )
      continue;
    out.push({
      op: 'unset',
      config: 'network',
      section: s['.name'],
      options: saved === 'unset' ? ['mf_metric', 'metric'] : ['mf_metric'],
    });
    if (saved !== 'unset') out.push({ op: 'set', config: 'network', section: s['.name'], values: { metric: saved } });
  }
  return out;
}

export const label = (l: WanLine): string => (l.port.length > 0 ? 'LAN ' + l.port.slice(3) : l.name === 'wan' ? 'WAN' : l.name);
