// The finder has no routing verdict. These are the exclusions and warnings
// we can establish from the page's own settings read.
import { bool, list, str } from '@/lib/api/uci';
import { activeZone, fw4Enabled } from '@/lib/api/zones';
import { type Net, overlaps, parseNet } from '@/lib/ip-prefix';
import { OVPN, SERVER } from '../remote-access/sections';
import type { NetIf, SqmSources } from '../sqm/model';
import { TAILSCALE } from '../tailscale/sections';
import type { PriorityForm } from './priorities';

/** An address range the worker takes packets from: a routed inside network with a static address. */
export interface SourceNetwork {
  prefix: string;
  network: string;
  /** on the main LAN's device, where trust, gaming presets and automatic priorities run */
  main: boolean;
}

/** Smart Queue exclusions, as the worker's priorities/lan.rs reads them. */
export type RouteSkip =
  | { exit: string }
  | {
      /** the firewall zone it takes devices from; undefined: any */
      zone: string | undefined;
      only: string[];
      except: string[];
    };

export interface EndpointContext {
  routerAddresses: string[];
  localPrefixes: string[];
  remoteAccessPrefixes: string[];
  sourceNetworks: SourceNetwork[];
}

export interface PriorityContext extends EndpointContext {
  routeSkips: RouteSkip[];
  /** All firewall zones of inside networks on the same device. */
  zones: Record<string, string[]>;
  hasDscpRules: boolean;
}

const deviceOf = (i: NetIf) => i.l3_device ?? i.device;

function addresses(i: NetIf) {
  return [...(i['ipv4-address'] ?? []), ...(i['ipv6-address'] ?? [])];
}

/** Reuse the interface dump each page already has. LAN knows MilkFlint's
 * extra networks. The SQM form also knows about custom inside zones. */
export function endpointContext(interfaces: readonly NetIf[], inside: (name: string) => boolean): EndpointContext {
  const router = new Set<string>();
  const local = new Set<string>();
  const remote = new Set<string>();
  const sources = new Map<string, SourceNetwork>();
  const home = interfaces.find((i) => i.interface === 'lan' && i.proto === 'static' && inside(i.interface));
  const homeDevice = home && deviceOf(home);
  for (const i of interfaces) {
    const tunnel = i.interface === SERVER || i.interface === OVPN;
    const own = addresses(i);
    for (const a of own) router.add(a.address);
    const internal = inside(i.interface);
    if (!internal && !tunnel && i.interface !== 'lan') continue;
    // As priorities/lan.rs: the worker hooks a static inside network's
    // device and takes sources from the prefixes on it. A tunnel placed in
    // an inside zone and a relayed IPv6 prefix are tracked as local
    // connections, and no rule ever sees their packets.
    const hooked = internal && !tunnel && i.proto === 'static';
    const main = i.interface === 'lan' || (homeDevice !== undefined && deviceOf(i) === homeDevice);
    for (const a of [...own, ...(i['ipv6-prefix-assignment'] ?? [])]) {
      const cidr = a.address + '/' + String(a.mask);
      if (a.mask <= 0 || !parseNet(cidr)) continue;
      local.add(cidr);
      if (tunnel) remote.add(cidr);
      const known = sources.get(cidr);
      if (hooked && known?.main !== true) sources.set(cidr, { prefix: cidr, network: i.interface, main });
    }
  }
  return {
    routerAddresses: [...router],
    localPrefixes: [...local],
    remoteAccessPrefixes: [...remote],
    sourceNetworks: [...sources.values()],
  };
}

// fw4's src_mac: the MACs a rule matches, and those it matches all but.
function splitMacs(macs: string[]): { only: string[]; except: string[] } {
  const entries = macs.map((m) => m.trim().toLowerCase());
  const except = entries.filter((m) => m.startsWith('!')).map((m) => m.slice(1).trim());
  const only = entries.filter((m) => m !== '' && !m.startsWith('!') && !except.includes(m));
  return { only, except: except.filter((m) => m !== '') };
}

/** `sorted`: Smart Queue sorts by mark. Only then does a policy route, which goes past its queue, leave a device out. */
export function priorityContext({ firewall, network }: SqmSources, sorted: boolean): PriorityContext {
  const rules = firewall.filter((s) => s['.type'] === 'rule' && fw4Enabled(s));
  const active = firewall.filter(activeZone);
  const inside = new Set(active.filter((z) => !bool(z, 'masq') && !bool(z, 'masq6')).flatMap((z) => list(z, 'network')));
  const interfaces = (network?.interfaces ?? []).filter((i) => i.up !== false);
  const devices = new Map(
    interfaces
      .filter((i) => inside.has(i.interface) && i.proto === 'static')
      .map((i) => [i.interface, deviceOf(i) ?? i.interface]),
  );
  // The worker installs one chain per device. Every alias contributes
  // its policy routes to that chain, even for addresses on other aliases.
  const byDevice = new Map<string, string[]>();
  for (const zone of active) {
    for (const net of list(zone, 'network')) {
      const device = devices.get(net);
      if (device === undefined) continue;
      const names = byDevice.get(device) ?? [];
      if (!names.includes(zone.name)) names.push(zone.name);
      byDevice.set(device, names);
    }
  }
  const zones = Object.fromEntries([...devices].map(([name, device]) => [name, byDevice.get(device) ?? []]));
  const routeSkips: RouteSkip[] = [];
  if (sorted) {
    for (const rule of rules) {
      // fw4 takes the first case-insensitive prefix, MARK before MASQUERADE.
      const target = str(rule, 'target')?.toUpperCase();
      if (target === undefined || target === '' || !'MARK'.startsWith(target)) continue;
      // As priorities/lan.rs: only a rule from a zone to anywhere marks a
      // packet before its route is chosen.
      const zone = str(rule, 'src');
      if (zone === undefined || zone === '*' || str(rule, 'dest') !== '*') continue;
      routeSkips.push({ zone, ...splitMacs(list(rule, 'src_mac')) });
    }
    // An exit node bypasses the queue for the entire input device, including
    // aliases sharing its bridge. Other networks in the zone are unaffected.
    const exits = new Set<string>();
    for (const rule of network?.config ?? []) {
      if (
        (rule['.type'] !== 'rule' && rule['.type'] !== 'rule6') ||
        str(rule, 'disabled') === '1' ||
        !rule['.name'].startsWith(`${TAILSCALE}_exit_`)
      )
        continue;
      const device = devices.get(str(rule, 'in') ?? '');
      if (device !== undefined) exits.add(device);
    }
    for (const [name, device] of devices) if (exits.has(device)) routeSkips.push({ exit: name });
  }
  return {
    ...endpointContext(interfaces, (name) => inside.has(name)),
    routeSkips,
    zones,
    // D alone is DROP, DS through DSCP are DSCP.
    hasDscpRules: rules.some((r) => ['DS', 'DSC', 'DSCP'].includes(str(r, 'target')?.toUpperCase() ?? '')),
  };
}

// The worker's special destinations in priorities/nft.rs. Do not exclude
// all RFC 1918 or unique local space: a remote service may use either.
const special = [
  '0.0.0.0/8',
  '127.0.0.0/8',
  '169.254.0.0/16',
  '224.0.0.0/4',
  '255.255.255.255',
  '::',
  '::1',
  'ff00::/8',
  'fe80::/10',
].map(parseNet);

// A single reading can have hundreds of connections to check against
// these same immutable lists. Parse each prefix only once per reading.
const parsed = new WeakMap<string[], (Net | null)[]>();
function ranges(list: string[] | undefined) {
  if (list === undefined) return [];
  const previous = parsed.get(list);
  if (previous !== undefined) return previous;
  const result = list.map(parseNet);
  parsed.set(list, result);
  return result;
}

function excluded(ip: string, router: string[] | undefined, networks: string[] | undefined): boolean {
  const address: Net | null = parseNet(ip);
  return (
    address === null ||
    special.some((n) => overlaps(address, n)) ||
    ranges(router).some((a) => overlaps(address, a)) ||
    ranges(networks).some((n) => overlaps(address, n))
  );
}

/** The covered network an address is on. undefined: none of them, or the networks aren't known. */
export function sourceNetwork(ip: string, context?: EndpointContext): SourceNetwork | undefined {
  const address = parseNet(ip);
  return address === null ? undefined : context?.sourceNetworks.find((n) => overlaps(address, parseNet(n.prefix)));
}

/** An address the worker never takes packets from, though connections from it are tracked as local. */
export function outsideSources(ip: string, context?: EndpointContext): boolean {
  return context !== undefined && context.sourceNetworks.length > 0 && sourceNetwork(ip, context) === undefined;
}

export type PolicyPage = 'vpn-client' | 'tailscale';

/** Which policy leaves this source out. A missing MAC can leave that unknown. */
function policyFor(ip: string, mac: string | undefined, context?: PriorityContext): PolicyPage | 'unknown' | undefined {
  if (context === undefined || context.routeSkips.length === 0) return undefined;
  const net = sourceNetwork(ip, context);
  const zones = net && context.zones[net.network];
  const frame = mac?.toLowerCase();
  let unknown = false;
  for (const rule of context.routeSkips) {
    if ('exit' in rule) {
      if (rule.exit === net?.network) return 'tailscale';
      continue;
    }
    if (rule.zone !== undefined && zones?.includes(rule.zone) !== true) continue;
    if (frame === undefined) {
      if (rule.only.length === 0 && rule.except.length === 0) return 'vpn-client';
      unknown = true;
    } else if ((rule.only.length === 0 || rule.only.includes(frame)) && !rule.except.includes(frame)) return 'vpn-client';
  }
  return unknown ? 'unknown' : undefined;
}

export function routeSkip(ip: string, mac: string | undefined, context?: PriorityContext): 'skipped' | 'unknown' | undefined {
  const policy = policyFor(ip, mac, context);
  return policy === undefined || policy === 'unknown' ? policy : 'skipped';
}

/** The rule editor can see several addresses for the same device. */
export function devicePolicy(
  ips: readonly string[],
  mac: string | undefined,
  context?: PriorityContext,
): PolicyPage | 'unknown' | undefined {
  const found = ips.map((ip) => policyFor(ip, mac, context));
  return found.find((p) => p !== undefined && p !== 'unknown') ?? (found.includes('unknown') ? 'unknown' : undefined);
}

export function localEndpoint(ip: string, context?: EndpointContext): boolean {
  return excluded(ip, context?.routerAddresses, context?.localPrefixes);
}

export function unsupportedOwner(ip: string, context?: EndpointContext): boolean {
  return excluded(ip, context?.routerAddresses, context?.remoteAccessPrefixes);
}

/** Only the fields toChanges would leave behind.
 * Keep valid edits when turning off just Custom while Automatic stays on. */
export function omittedFields(values: PriorityForm, saved: PriorityForm): (keyof PriorityForm)[] {
  if (values.automatic) return [];
  const keys: (keyof PriorityForm)[] = ['p2p', 'downloads', 'p2pPeers', 'p2pMinMbit'];
  if (!values.custom) keys.push('lineMbit', 'rules', 'presets', 'trustDevices', 'trustExceptions', 'watchPriority');
  return keys.filter((k) => values[k] !== saved[k] && JSON.stringify(values[k]) !== JSON.stringify(saved[k]));
}
