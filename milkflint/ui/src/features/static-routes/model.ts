import { tx } from '@/i18n/core';
// Static routes: netifd's route and route6 sections in /etc/config/network,
// as LuCI's Network → Routing writes them. A route reaches a network through
// a gateway (another router at home, say), or directly on an interface. The
// network is written as LuCI writes it, with its prefix ("10.0.20.0/24"):
// a netmask its older pages kept apart is folded in when the route is saved.
// The page edits the options people set (network, gateway, interface,
// metric, routing table, on or off) and keeps the rest as LuCI set them. A
// VPN tunnel's routes into its own table are Send through a VPN's.
import { z } from 'zod';
import { ipToInt, isIpv6, prefixLength } from '@/lib/api/network';
import { sectionChanges } from '@/lib/api/owned';
import { bool, type Change, list, type Section, str } from '@/lib/api/uci';
import { isWanPort, wanTable } from '../multi-wan/sections';
import { isTunnelName, route6Section, routeSection } from '../vpn-client/sections';

export type Family = 'ipv4' | 'ipv6';

export const sectionType = (family: Family): string => (family === 'ipv6' ? 'route6' : 'route');

/** The options the page edits; the rest are shown and kept. */
const EDITED = ['interface', 'target', 'netmask', 'gateway', 'metric', 'table', 'disabled'];

export interface Route {
  section: string;
  family: Family;
  /** the network it reaches, with its prefix ("10.0.20.0/24", "fd00:20::/64") */
  target: string;
  gateway: string | undefined;
  interface: string | undefined;
  metric: string | undefined;
  table: string | undefined;
  enabled: boolean;
  /** what LuCI set that the page doesn't edit, as "type unreachable", "mtu 1400" */
  others: string[];
  /** a VPN tunnel's route, which its page makes and keeps */
  vpn: boolean;
}

/**
 * "10.0.20.0" with netmask "255.255.255.0" (or a route6's "64") as
 * "10.0.20.0/24", as LuCI shows and writes it; a bare address is a route to
 * it alone (/32, /128).
 */
function cidrOf(target: string, netmask: string | undefined, family: Family): string {
  if (target === '' || target.includes('/')) return target;
  if (netmask !== undefined && (family === 'ipv4' || /^\d+$/.test(netmask))) {
    return `${target}/${String(prefixLength(netmask))}`;
  }
  return `${target}/${family === 'ipv6' ? '128' : '32'}`;
}

function routeOf(s: Section): Route {
  const family: Family = s['.type'] === 'route6' ? 'ipv6' : 'ipv4';
  const iface = str(s, 'interface');
  const vpn = isTunnelName(iface) && iface !== undefined && [routeSection(iface), route6Section(iface)].includes(s['.name']);
  return {
    section: s['.name'],
    family,
    target: cidrOf(str(s, 'target') ?? '', str(s, 'netmask'), family),
    gateway: str(s, 'gateway'),
    interface: iface,
    metric: str(s, 'metric'),
    table: str(s, 'table'),
    enabled: !bool(s, 'disabled'),
    others: Object.keys(s)
      .filter((k) => !k.startsWith('.') && !EDITED.includes(k))
      .map((k) => `${k} ${list(s, k).join(' ')}`),
    vpn,
  };
}

/** Every route and route6 section, IPv4 first, each family in file order. */
export function routesOf(network: readonly Section[]): Route[] {
  const all = network.filter((s) => s['.type'] === 'route' || s['.type'] === 'route6').map(routeOf);
  return [...all.filter((r) => r.family === 'ipv4'), ...all.filter((r) => r.family === 'ipv6')];
}

// No leading zeros: netifd reads a prefix length the way C does (/024 is
// octal, /20), and musl's inet_pton refuses an IPv4 address with one (10.0.020.0).
const DECIMAL = /^(0|[1-9]\d{0,2})$/;

/** An address, or an address with its prefix length, of the family. */
export function isNetwork(v: string, family: Family): boolean {
  const [ip = '', prefix, extra] = v.split('/');
  if (extra !== undefined || !isAddress(ip, family)) return false;
  return prefix === undefined || (DECIMAL.test(prefix) && Number(prefix) <= (family === 'ipv6' ? 128 : 32));
}

function isAddress(v: string, family: Family): boolean {
  return family === 'ipv6' ? isIpv6(v) : ipToInt(v) !== undefined && v.split('.').every((o) => DECIMAL.test(o));
}

const routeFields = z.object({
  family: z.enum(['ipv4', 'ipv6']),
  target: z.string(),
  gateway: z.string(),
  interface: z.string(),
  metric: z.string(),
  table: z.string(),
  enabled: z.boolean(),
});
export type RouteForm = z.infer<typeof routeFields>;

/** The route's form; `interfaces`: the ones it can go out on. */
export function routeFormSchema(
  interfaces: readonly string[],
  network: readonly Section[] = [],
): z.ZodType<RouteForm, RouteForm> {
  const links = network.filter(
    (s) => s['.type'] === 'interface' && (str(s, 'mf_metric') !== undefined || (isWanPort(s['.name']) && bool(s, 'mf_managed'))),
  ).length;
  return routeFields.superRefine((f, ctx) => {
    const issue = (path: string, message: string): void => {
      ctx.addIssue({ code: 'custom', path: [path], message });
    };
    const v6 = f.family === 'ipv6';
    if (!isNetwork(f.target, f.family)) {
      issue(
        'target',
        v6
          ? tx('static-routes', 'model.anIPv6NetworkWithItsPrefixLength')
          : tx('static-routes', 'model.anIPv4NetworkWithItsPrefixLength'),
      );
    }
    if (f.gateway !== '' && !isAddress(f.gateway, f.family)) {
      issue(
        'gateway',
        v6 ? tx('static-routes', 'model.anIPv6AddressSuchAsFd002') : tx('static-routes', 'model.anIPv4AddressSuchAs192168'),
      );
    }
    if (!interfaces.includes(f.interface)) issue('interface', tx('static-routes', 'model.chooseTheInterfaceItGoesOutOn'));
    // no leading zero: uci and netifd read numbers the way C does (010 is octal)
    const number = (v: string, min: number): boolean =>
      /^(0|[1-9]\d{0,9})$/.test(v) && Number(v) >= min && Number(v) <= 4294967295;
    if (f.metric !== '' && !number(f.metric, 0)) issue('metric', tx('static-routes', 'model.aWholeNumber0OrMore'));
    if (wanTable(Number(f.table), links)) issue('table', tx('static-routes', 'model.multiWANUsesThisRoutingTableChoose'));
    if (f.table !== '' && !number(f.table, 1) && !/^[a-z][\w-]*$/i.test(f.table)) {
      issue('table', tx('static-routes', 'model.aTablesNumberOrItsNameSuch'));
    }
  });
}

/** The form as a route has it; a new route's, of the family, on `iface`. */
export function routeForm(route: Route | undefined, family: Family, iface: string): RouteForm {
  return {
    family: route?.family ?? family,
    target: route?.target ?? '',
    gateway: route?.gateway ?? '',
    interface: route?.interface ?? iface,
    metric: route?.metric ?? '',
    table: route?.table ?? '',
    enabled: route?.enabled ?? true,
  };
}

/** A new route is an unnamed section as LuCI adds them; a saved one changes only what differs. */
export function routeChanges(f: RouteForm, route: Route | undefined, network: readonly Section[]): Change[] {
  const values = {
    interface: f.interface,
    target: cidrOf(f.target, undefined, f.family),
    gateway: f.gateway,
    metric: f.metric,
    table: f.table,
    disabled: f.enabled ? undefined : '1',
  };
  if (route === undefined) {
    const set = Object.fromEntries(Object.entries(values).flatMap(([k, v]) => (v === undefined || v === '' ? [] : [[k, v]])));
    return [{ op: 'add', config: 'network', type: sectionType(f.family), values: set }];
  }
  const s = network.find((x) => x['.name'] === route.section);
  return sectionChanges(
    { config: 'network', type: sectionType(route.family), name: route.section, values: { ...values, netmask: undefined } },
    s,
  );
}

export function enabledChanges(route: Route, on: boolean, network: readonly Section[]): Change[] {
  const s = network.find((x) => x['.name'] === route.section);
  return sectionChanges(
    { config: 'network', type: sectionType(route.family), name: route.section, values: { disabled: on ? undefined : '1' } },
    s,
  );
}

export function deleteChanges(route: Route): Change[] {
  return [{ op: 'delete', config: 'network', section: route.section }];
}
