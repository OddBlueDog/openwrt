// The finder has no routing verdict. These are the exclusions and warnings
// we can establish from Smart Queue's existing settings read.
import { bool, list, type Section, str } from '@/lib/api/uci';
import { type Net, overlaps, parseNet } from '@/lib/ip-prefix';
import { OVPN, SERVER } from '../remote-access/sections';
import { isDeviceShaper } from '../speed-limit';
import { isVpnShaper } from '../vpn-client/sections';
import { isSubnetShaper } from '../wifi-guest/guest';
import type { NetIf, SqmForm, SqmSources } from './model';

/** An address range the worker takes packets from: a routed inside network with a static address. */
export interface SourceNetwork {
  prefix: string;
  network: string;
  /** on the main LAN's device, where trust, gaming presets and automatic priorities run */
  main: boolean;
}

/** A policy route's firewall rule, as the worker's priorities/lan.rs reads it: its devices skip every priority rule. */
export interface RouteSkip {
  /** the firewall zone it takes devices from; undefined: any */
  zone: string | undefined;
  only: string[];
  except: string[];
}

export interface EndpointContext {
  routerAddresses: string[];
  localPrefixes: string[];
  remoteAccessPrefixes: string[];
  sourceNetworks: SourceNetwork[];
}

export interface PriorityContext extends EndpointContext {
  routeSkips: RouteSkip[];
  /** each inside network's firewall zone */
  zones: Record<string, string>;
  hasMarkRules: boolean;
  hasDscpRules: boolean;
  /**
   * More than one queue that could be the internet's. Your line edits the
   * first, as it always has. Traffic priorities ties its settings and its
   * worker to one queue, and can't tell which.
   */
  severalQueues: boolean;
  queueIssue: string | undefined;
  loadIssue: string | undefined;
}

export function isLineQueue(s: Section): boolean {
  const dev = str(s, 'interface');
  return s['.type'] === 'queue' && !isDeviceShaper(dev) && !isSubnetShaper(dev) && !isVpnShaper(dev);
}

// Match the worker's active_rate lookup. A PPPoE move changes the device
// while keeping the queue's name. Only fall back to a device if needed.
function bindingIssue(sqm: Section[], priorities: Section | undefined): string | undefined {
  const line = sqm.find(isLineQueue);
  if (!bool(priorities, 'enabled')) return undefined;
  const name = str(priorities, 'queue');
  const dev = str(priorities, 'interface');
  if (name === undefined && dev === undefined) return undefined;
  const queues = sqm.filter((s) => s['.type'] === 'queue');
  const bound = queues.find((s) => s['.name'] === name) ?? queues.find((s) => dev !== undefined && str(s, 'interface') === dev);
  if (line === undefined || bound !== line)
    return 'Traffic priorities refer to a different or missing queue. Check milkflint.priorities and the internet queue in LuCI.';
  return undefined;
}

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
  const deviceOf = (i: NetIf) => i.l3_device ?? i.device;
  const home = interfaces.find((i) => i.interface === 'lan');
  const homeDevice = home && deviceOf(home);
  for (const i of interfaces) {
    const tunnel = i.interface === SERVER || i.interface === OVPN;
    const own = addresses(i);
    for (const a of own) router.add(a.address);
    if (!inside(i.interface) && !tunnel && i.interface !== 'lan') continue;
    // As priorities/lan.rs: the worker hooks a static inside network's
    // device and takes sources from the prefixes on it. A tunnel placed in
    // an inside zone and a relayed IPv6 prefix are tracked as local
    // connections, and no rule ever sees their packets.
    const hooked = !tunnel && i.proto === 'static';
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
  const except = macs.filter((m) => m.startsWith('!')).map((m) => m.slice(1).trim().toLowerCase());
  const only = macs
    .filter((m) => !m.startsWith('!') && m.trim() !== '')
    .map((m) => m.trim().toLowerCase())
    .filter((m) => !except.includes(m));
  return { only, except: except.filter((m) => m !== '') };
}

export function priorityContext({ sqm, milkflint, firewall, network }: SqmSources): PriorityContext {
  const rules = firewall.filter((s) => s['.type'] === 'rule' && str(s, 'enabled') !== '0');
  const targets = rules.map((s) => str(s, 'target'));
  const zones: Record<string, string> = {};
  const inside = new Set<string>();
  for (const zone of firewall) {
    if (zone['.type'] !== 'zone') continue;
    const name = str(zone, 'name');
    for (const net of list(zone, 'network')) {
      if (name !== undefined) zones[net] ??= name;
      if (str(zone, 'enabled') !== '0' && str(zone, 'masq') !== '1') inside.add(net);
    }
  }
  return {
    ...endpointContext(network?.interfaces ?? [], (name) => inside.has(name)),
    routeSkips: rules
      .filter((s) => str(s, 'target') === 'MARK')
      .map((s) => {
        const src = str(s, 'src');
        return { zone: src === undefined || src === '*' ? undefined : src, ...splitMacs(list(s, 'src_mac')) };
      }),
    zones,
    hasMarkRules: targets.includes('MARK'),
    hasDscpRules: targets.includes('DSCP'),
    severalQueues: (sqm?.filter(isLineQueue).length ?? 0) > 1,
    queueIssue:
      sqm === undefined
        ? undefined
        : bindingIssue(
            sqm,
            milkflint?.find((s) => s['.name'] === 'priorities'),
          ),
    loadIssue: milkflint === undefined ? 'Couldn’t read the saved MilkFlint settings. Reload before making changes.' : undefined,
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

/**
 * Whether a policy route (Send through a VPN, or a MARK rule made elsewhere)
 * takes this device out of every priority rule, as the worker reads the
 * firewall: 'skipped' for sure, 'unknown' when it turns on a MAC we don't have.
 */
export function routeSkip(ip: string, mac: string | undefined, context?: PriorityContext): 'skipped' | 'unknown' | undefined {
  if (context === undefined || context.routeSkips.length === 0) return undefined;
  const net = sourceNetwork(ip, context);
  const zone = net && context.zones[net.network];
  const frame = mac?.toLowerCase();
  let unknown = false;
  for (const rule of context.routeSkips) {
    if (rule.zone !== undefined && rule.zone !== zone) continue;
    if (frame === undefined) {
      if (rule.only.length === 0 && rule.except.length === 0) return 'skipped';
      unknown = true;
    } else if ((rule.only.length === 0 || rule.only.includes(frame)) && !rule.except.includes(frame)) return 'skipped';
  }
  return unknown ? 'unknown' : undefined;
}

export function localEndpoint(ip: string, context?: EndpointContext): boolean {
  return excluded(ip, context?.routerAddresses, context?.localPrefixes);
}

export function unsupportedOwner(ip: string, context?: EndpointContext): boolean {
  return excluded(ip, context?.routerAddresses, context?.remoteAccessPrefixes);
}

/** Why a draft with a priority switch on can't be saved while several queues could be the internet's. */
export function severalIssue(context: PriorityContext, draft: Pick<SqmForm, 'automatic' | 'custom'>): string | undefined {
  return context.severalQueues && (draft.automatic || draft.custom)
    ? 'Several internet queues are configured, and traffic priorities work with one. Turn both priority switches off, or check the queues’ interfaces in LuCI.'
    : undefined;
}

/** Only the fields the current priorityChanges branch would leave behind.
 * Keep valid edits when turning off just Custom while Automatic stays on. */
export function omittedFields(values: SqmForm, saved: SqmForm): (keyof SqmForm)[] {
  if (values.automatic) return [];
  const keys: (keyof SqmForm)[] = ['p2p', 'downloads', 'p2pPeers', 'p2pMinMbit'];
  if (!values.custom) keys.push('rules', 'presets', 'trustDevices', 'trustExceptions', 'watchPriority');
  return keys.filter((k) => values[k] !== saved[k] && JSON.stringify(values[k]) !== JSON.stringify(saved[k]));
}
