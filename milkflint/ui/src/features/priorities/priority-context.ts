// The finder has no routing verdict. These are the exclusions and warnings
// we can establish from the page's own settings read.
import { list, str } from '@/lib/api/uci';
import { type Net, overlaps, parseNet } from '@/lib/ip-prefix';
import { OVPN, SERVER } from '../remote-access/sections';
import type { NetIf, SqmSources } from '../sqm/model';
import type { PriorityForm } from './priorities';

/** An address range the worker takes packets from: a routed inside network with a static address. */
export interface SourceNetwork {
  prefix: string;
  network: string;
  /** on the main LAN's device, where trust, gaming presets and automatic priorities run */
  main: boolean;
}

/** A policy route's firewall rule, as the worker's priorities/lan.rs reads it: its devices skip every priority rule while Smart Queue sorts. */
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

/** `sorted`: Smart Queue sorts by mark. Only then does a policy route, which goes past its queue, leave a device out. */
export function priorityContext({ firewall, network }: SqmSources, sorted: boolean): PriorityContext {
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
      .filter((s) => sorted && str(s, 'target') === 'MARK')
      .map((s) => {
        const src = str(s, 'src');
        return { zone: src === undefined || src === '*' ? undefined : src, ...splitMacs(list(s, 'src_mac')) };
      }),
    zones,
    hasMarkRules: sorted && targets.includes('MARK'),
    hasDscpRules: targets.includes('DSCP'),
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

/** Only the fields toChanges would leave behind.
 * Keep valid edits when turning off just Custom while Automatic stays on. */
export function omittedFields(values: PriorityForm, saved: PriorityForm): (keyof PriorityForm)[] {
  if (values.automatic) return [];
  const keys: (keyof PriorityForm)[] = ['p2p', 'downloads', 'p2pPeers', 'p2pMinMbit'];
  if (!values.custom) keys.push('lineMbit', 'rules', 'presets', 'trustDevices', 'trustExceptions', 'watchPriority');
  return keys.filter((k) => values[k] !== saved[k] && JSON.stringify(values[k]) !== JSON.stringify(saved[k]));
}
