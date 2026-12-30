import { tx } from '@/i18n/core';
import { z } from 'zod';
import { type BuiltinPort, isIpv6 } from '@/lib/api/network';
import { reconcile, type Wanted } from '@/lib/api/owned';
import { bool, list, str, type Change, type Section } from '@/lib/api/uci';
import { isIpv4, isPortOrRange } from '@/lib/schemas';
import { isMainLink, linkNames, modemLink } from './link-name';
import { isWanPort, wanName, wanTable, wanZone } from './sections';
import { isNetwork, type Family } from '../static-routes/model';
import { BACKUP_LINKS } from '../usb-internet/backup';

export interface Config {
  network: Section[];
  firewall: Section[];
  mwan3: Section[];
  ports: BuiltinPort[];
  ddns?: Section[] | undefined;
}
export const METERED_INTERVAL = '60';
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
  /** a connection to use as little of as can be: a mobile one */
  metered: z.boolean(),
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
    metered: false,
  };
}

// Only the pages' own modems have a modem's link (./link-name.ts), so a setup
// made before keeps its links.
const linkOf = (s: Section): string => modemLink(s)?.name ?? s['.name'];
/** The network section behind a link. */
const sectionOf = (c: Config, link: string): Section | undefined =>
  c.network.find((s) => s['.type'] === 'interface' && linkOf(s) === link);
/** A saved link's name now: another one once its connection went to or from a modem while Multi-WAN was off. */
function linkNow(c: Config, link: string): string {
  if (sectionOf(c, link) !== undefined) return link;
  const s = c.network.find((x) => x['.type'] === 'interface' && linkNames(x['.name']).includes(link));
  return s === undefined ? link : linkOf(s);
}
function ownedPort(s: Section): boolean {
  const dev = str(s, 'device') ?? '';
  return (
    s['.type'] === 'interface' &&
    managed(s) &&
    /^lan\d+$/.test(dev) &&
    s['.name'] === wanName(dev) &&
    str(s, 'proto') === 'dhcp' &&
    str(s, 'clientid') === undefined
  );
}
// A port's interface edited in LuCI (moved to a VLAN, given a PPPoE sign-in)
// is the user's own from then on: a link like any other WAN interface, never
// deleted, its port never put back in the LAN.
const editedPort = (s: Section): boolean => managed(s) && isWanPort(s['.name']) && !ownedPort(s);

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
// A static route makes the interface the user's own, just like a PPPoE edit.
const hasRoute = (c: Config, name: string): boolean =>
  c.network.some((s) => (s['.type'] === 'route' || s['.type'] === 'route6') && str(s, 'interface') === name);

// A VLAN or custom bridge added since activation must never receive a modem port implicitly.
export function canReturn(c: Config, port: string): boolean {
  const old = c.network.find((s) => ownedPort(s) && str(s, 'device') === port);
  const br = plainBridge(c);
  return (
    !!old && !!br && !hasRoute(c, old['.name']) && str(br, 'name') === (str(old, 'mf_bridge') ?? 'br-lan') && !inUse(c, port, br)
  );
}
export function candidates(c: Config): WanLine[] {
  const zone = wanZone(c.firewall);
  if (!zone) return [];
  const names = list(zone, 'network');
  const existing = c.network
    .filter(
      (s) =>
        s['.type'] === 'interface' &&
        names.includes(s['.name']) &&
        (!managed(s) || editedPort(s)) &&
        // mwan3 puts the name after mwan3_iface_in_ in a chain's, which iptables takes 28 letters of
        /^[a-zA-Z0-9_]{1,13}$/.test(linkOf(s)) &&
        !['lan', 'loopback', 'globals'].includes(s['.name']) &&
        !s['.name'].startsWith('mf_') &&
        !['none', 'wireguard', 'amneziawg'].includes(str(s, 'proto') ?? 'none') &&
        bool(s, 'defaultroute', true) &&
        bool(s, 'auto', true) &&
        !bool(s, 'disabled'),
    )
    .map((s) =>
      newLine(
        linkOf(s),
        modemLink(s)?.family ??
          (str(s, 'proto') === 'dhcpv6' || (str(s, 'proto') !== 'dhcp' && !isWanPort(s['.name']) && s['.name'].endsWith('6'))
            ? 'ipv6'
            : 'ipv4'),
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
    // mf_port remembers the port while Multi-WAN is off and its interface gone
    const iface = sectionOf(c, s['.name']);
    const port = iface === undefined ? str(s, 'mf_port') : ownedPort(iface) ? str(iface, 'device') : undefined;
    const base = newLine(linkNow(c, s['.name']), familyOf(s), port);
    for (const k of ['reliability', 'interval', 'timeout', 'up', 'down'] as const) base[k] = str(s, k) ?? base[k];
    return {
      ...base,
      targets: list(s, 'track_ip').join(' '),
      weight: str(s, 'mf_weight') ?? '1',
      tier: str(s, 'mf_tier') ?? '1',
      metered: bool(s, 'mf_metered'),
    };
  });
  if (links.length === 0) links.push(...candidates(c).filter((l) => isMainLink(l.name)));
  const rules = c.mwan3
    .filter((s) => s['.type'] === 'rule' && str(s, 'mf_link') !== undefined)
    .map((s): WanRule => {
      const proto = str(s, 'proto');
      return {
        family: familyOf(s),
        link: linkNow(c, str(s, 'mf_link') ?? ''),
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
    return tx('multi-wan', 'model.enterPingTargetsForThisAddressFamily');
  if (new Set(ips).size !== ips.length) return tx('multi-wan', 'model.enterEachTargetOnce');
  if (!integer(l.reliability, ips.length)) return tx('multi-wan', 'model.requiredRepliesMustBeBetween1And');
  if (!integer(l.interval, 3600) || !integer(l.timeout, 60) || Number(l.timeout) > Number(l.interval))
    return tx('multi-wan', 'model.useA13600SecondIntervalAnd');
  if (!integer(l.up, 100) || !integer(l.down, 100)) return tx('multi-wan', 'model.use1100ChecksForFailureAnd');
  if (!integer(l.weight, 1000) || !integer(l.tier, 255)) return tx('multi-wan', 'model.weightMustBe11000AndPriority');
  return undefined;
}
export function ruleError(r: WanRule, links: WanLine[]): string | undefined {
  if (!links.some((l) => l.name === r.link && l.family === r.family)) return tx('multi-wan', 'model.chooseALinkOfTheSameAddress');
  if (r.source.length === 0 && r.destination.length === 0 && r.port.length === 0 && r.proto === 'all')
    return tx('multi-wan', 'model.chooseASourceDestinationOrProtocolTo');
  if ([r.source, r.destination].some((ip) => ip !== '' && !isNetwork(ip, r.family)))
    return tx('multi-wan', 'model.enterAnAddressOrSubnetForThis');
  if (r.port.length > 0 && (r.proto === 'all' || !isPortOrRange(r.port))) return tx('multi-wan', 'model.chooseTCPOrUDPAndUseA');
  return undefined;
}
export function planError(p: Plan, c: Config): string | undefined {
  if (customConfig(c)) return tx('multi-wan', 'model.anExistingMwan3ConfigurationIsManagedOutside');
  const names = new Set(p.links.map((l) => l.name));
  if (names.size !== p.links.length) return tx('multi-wan', 'model.chooseDifferentLinks');
  if (p.enabled && !p.links.some((l) => p.links.some((o) => l.family === o.family && o.name !== l.name)))
    return tx('multi-wan', 'model.addASecondConnectionOfTheSame');
  if (p.enabled) {
    // These IDs are shared with the package's routing patch. The 6-bit
    // mask reserves marks 61–63 for blackhole, unreachable and default.
    if (p.links.length > 60) return tx('multi-wan', 'model.multiWANSupportsUpTo60Links');
    const clash = c.network.find((s) => {
      const pref = Number(str(s, 'priority'));
      return (
        ['lookup', 'table', 'ip4table', 'ip6table'].some((key) => wanTable(Number(str(s, key)), p.links.length)) ||
        (['rule', 'rule6'].includes(s['.type']) &&
          (pref === 6061 || pref === 6062 || [5000, 6000, 7000].some((base) => pref > base && pref <= base + p.links.length)))
      );
    });
    if (clash) return tx('multi-wan', 'model.conflict', { name: clash['.name'] });
  }
  const choices = candidates(c);
  const ports = p.links.filter((l) => l.port.length > 0);
  if (
    p.enabled &&
    ports.some((l) => list(plainBridge(c), 'ports').includes(l.port)) &&
    list(plainBridge(c), 'ports').every((port) => ports.some((l) => l.port === port))
  )
    return tx('multi-wan', 'model.keepAtLeastOneLANPortFor');
  for (const l of p.links) {
    const choice = choices.find((o) => o.name === l.name && o.port === l.port);
    const iface = sectionOf(c, l.name);
    if (p.enabled && !choice) return tx('multi-wan', 'model.removeOrReconnectTheMissingLink') + l.name + '.';
    if (
      p.enabled &&
      choice &&
      choice.family !== l.family &&
      (l.port !== '' ||
        (iface !== undefined && modemLink(iface) !== undefined) ||
        ['dhcp', 'dhcpv6'].includes(str(iface, 'proto') ?? ''))
    )
      return tx('multi-wan', 'model.linkFamily', { family: choice.family.toUpperCase(), name: label(l) });
    if (p.enabled && (str(iface, l.family === 'ipv4' ? 'ip4table' : 'ip6table') ?? 'main') !== 'main')
      return label(l) + tx('multi-wan', 'model.usesASeparateRoutingTableChooseA');
    if (
      p.enabled &&
      l.port !== '' &&
      (inUse(c, l.port, plainBridge(c)) ||
        c.firewall.some(
          (s) =>
            s['.type'] === 'zone' &&
            s !== wanZone(c.firewall) &&
            (list(s, 'network').includes(l.name) || list(s, 'device').includes(l.port)),
        ))
    )
      return label(l) + tx('multi-wan', 'model.isAlreadyInUseByAnotherNetwork');
    const error = lineError(l);
    if (error !== undefined) return l.name + ' · ' + error;
  }
  for (const [i, r] of p.rules.entries()) {
    const error = ruleError(r, p.links);
    if (error !== undefined) return tx('multi-wan', 'model.rule') + String(i + 1) + ' · ' + error;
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
      mf_port: !p.enabled && l.port !== '' && hasRoute(c, l.name) ? undefined : l.port,
      // checked rarely while all is well, and quickly again once a check fails
      mf_metered: l.metered ? '1' : undefined,
      failure_interval: l.metered ? '5' : undefined,
      recovery_interval: l.metered ? '5' : undefined,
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
    zone = wanZone(c.firewall);
  const deletedNames = new Set<string>();
  if (old.length > 0 || ports.length > 0) {
    const local = new Set(list(br, 'ports'));
    const wan = new Set(list(zone, 'network'));
    for (const s of old) {
      if (ports.some((l) => l.name === s['.name'])) continue;
      if (hasRoute(c, s['.name'])) {
        out.push({ op: 'unset', config: 'network', section: s['.name'], options: ['mf_managed', 'mf_bridge'] });
        continue;
      }
      out.push({ op: 'delete', config: 'network', section: s['.name'] });
      deletedNames.add(s['.name']);
      wan.delete(s['.name']);
      const port = str(s, 'device');
      if (port !== undefined && canReturn(c, port)) local.add(port);
    }
    for (const l of ports) {
      local.delete(l.port);
      wan.add(l.name);
    }
    const board = c.ports.filter((x) => x.role !== 'wan').map((x) => x.device);
    const orderedLocal = [...board.filter((x) => local.has(x)), ...[...local].filter((x) => !board.includes(x))];
    if (br && orderedLocal.join() !== list(br, 'ports').join())
      out.push({ op: 'set', config: 'network', section: br['.name'], values: { ports: orderedLocal } });
    if (zone && [...wan].join() !== list(zone, 'network').join())
      out.push({ op: 'set', config: 'firewall', section: zone['.name'], values: { network: [...wan] } });
  }
  // Any Dynamic DNS service naming a removed Multi-WAN port interface is updated:
  // entries pinned to that interface are disabled so they never publish another WAN's IP.
  if (deletedNames.size > 0 && c.ddns !== undefined) {
    for (const s of c.ddns) {
      if (s['.type'] !== 'service') continue;
      const family: Family = bool(s, 'use_ipv6') ? 'ipv6' : 'ipv4';
      const badIface = deletedNames.has(str(s, 'interface') ?? '');
      const badIpNet = deletedNames.has(str(s, 'ip_network') ?? '');
      const badBind = deletedNames.has(str(s, 'bind_network') ?? '');
      if (!badIface && !badIpNet && !badBind) continue;
      const fallback = active.find((l) => l.family === family)?.name ?? (family === 'ipv6' ? 'wan6' : 'wan');
      const isWeb = str(s, 'ip_source') === 'web';
      const pinned = (!isWeb && (badIpNet || badIface)) || badBind;
      const values: Record<string, string> = {};
      const unset: string[] = [];
      if (badIface) values['interface'] = fallback;
      if (badIpNet) {
        if (isWeb) unset.push('ip_network');
        else values['ip_network'] = fallback;
      }
      if (badBind) unset.push('bind_network');
      if (pinned && bool(s, 'enabled')) values['enabled'] = '0';
      if (Object.keys(values).length > 0) out.push({ op: 'set', config: 'ddns', section: s['.name'], values });
      if (unset.length > 0) out.push({ op: 'unset', config: 'ddns', section: s['.name'], options: unset });
    }
  }
  // Different route metrics are required even with equal policy weights.
  for (const [i, l] of active.entries()) {
    const values = { metric: String((i + 1) * 10) };
    const existing = sectionOf(c, l.name);
    if (existing && editedPort(existing))
      out.push({
        op: 'unset',
        config: 'network',
        section: existing['.name'],
        options: ['mf_managed', 'mf_bridge'].filter((o) => existing[o] !== undefined),
      });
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
        section: existing['.name'],
        values: { ...values, mf_metric: str(existing, 'metric') ?? 'unset' },
      });
    else if (str(existing, 'metric') !== values.metric)
      out.push({ op: 'set', config: 'network', section: existing['.name'], values });
  }
  for (const s of c.network) {
    const saved = str(s, 'mf_metric');
    const links = linkNames(s['.name']);
    if (
      saved === undefined ||
      !c.mwan3.some((m) => managed(m) && m['.type'] === 'interface' && links.includes(m['.name'])) ||
      active.some((l) => links.includes(l.name))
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

/** What the pages call a link: "WAN", "USB", "LAN 2" for a port's, else its interface's name. */
export function label({ name }: Pick<WanLine, 'name'>): string {
  if (isMainLink(name)) return 'WAN';
  if (BACKUP_LINKS.includes(name)) return 'USB';
  return isWanPort(name) ? 'LAN ' + name.slice(wanName('lan').length) : name;
}
