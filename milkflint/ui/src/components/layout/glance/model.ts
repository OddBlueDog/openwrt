import { tx } from '@/i18n/core';
// MilkGlance shows how the router is doing, independently of which Home
// widgets the user kept. Never treat a service switched off as a failure.
import { STATE_WORD, stateOf } from '@/features/dashboard/vpn-state';
import { HOT_C } from '@/features/dashboard/model';
import type { Dashboard, Radio } from '@/features/dashboard/readings';
import type { OvpnServer, VpnTunnel } from '@/features/dashboard/reads';
import type { TailscaleStatus } from '@/features/tailscale/model';
import { OVPN, SERVER } from '@/features/remote-access/sections';
import { isTunnelName } from '@/features/vpn-client/sections';
import type { NetworkDevice, NetworkInterface } from '@/lib/api/network';
import type { OvpnStatus } from '@/lib/api/openvpn';
import type { Stats } from '@/lib/api/stats';
import { bool, type Section, str } from '@/lib/api/uci';
import { internetLink, type ResolvedUplink, type ResolvedUplinks } from '@/lib/api/uplinks';
import { isConnected, splitEndpoint, type WgStatus } from '@/lib/api/wireguard';
import type { RadioStatus } from '@/lib/api/wireless';

export type Health = 'good' | 'warning' | 'bad' | 'unknown';
export type Headline =
  'healthy' | 'offline' | 'noRouter' | 'backup' | 'link' | 'wifi' | 'vpn' | 'hot' | 'unavailable' | 'checking';

interface WifiState {
  on: number;
  down: number;
  pending: number;
}

interface InternetState {
  up: boolean | undefined;
  total: number;
  online: number;
  backup: boolean;
  unknown: boolean;
  /** Multi-WAN's, the first in line first */
  lines: Line[];
}

export type Line = Pick<ResolvedUplink, 'name' | 'usable' | 'health' | 'gateway'> & { address: string | undefined };

export interface Connections {
  ap: boolean;
  internet: InternetState;
  wifi: WifiState | undefined;
  hot: boolean | undefined;
  wgServer: 'wireguard' | 'amneziawg' | undefined;
  watchTunnels: boolean;
  watchOpenVpn: boolean;
}

/** A radar check takes a minute, or ten on the weather radar's channels. Without carrier for longer, a band is down. */
const RADAR_CHECK_MS = 12 * 60_000;

/** `quiet`: since when each radio is up without carrier, kept from one reading to the next. */
export function wifiState(
  wireless: Record<string, RadioStatus>,
  devices: Record<string, NetworkDevice>,
  quiet = new Map<string, number>(),
  now = Date.now(),
): WifiState {
  let on = 0,
    down = 0,
    pending = 0;
  for (const [name, radio] of Object.entries(wireless)) {
    const since = quiet.get(name) ?? now;
    quiet.delete(name);
    if (radio.disabled === true) continue;
    const aps = radio.interfaces?.filter((i) => i.config?.disabled !== true && (i.config?.mode ?? 'ap') === 'ap') ?? [];
    if (aps.length === 0) continue;
    on++;
    const devs = aps.flatMap((ap) => (ap.ifname === undefined ? [] : (devices[ap.ifname] ?? [])));
    if (radio.pending === true) pending++;
    else if (!radio.up || radio.retry_setup_failed === true) down++;
    else if (!devs.some((d) => d.carrier !== false)) {
      // hostapd has it up, and is choosing a channel or listening for radar
      const checking = devs.some((d) => d.up === true);
      if (checking) quiet.set(name, since);
      if (checking && now - since < RADAR_CHECK_MS) pending++;
      else down++;
    }
  }
  return { on, down, pending };
}

/** Report one family of managed links. A dual-stack line isn't two providers. */
export function internetState(uplinks: ResolvedUplinks): InternetState {
  const { ipv4, ipv6, multiWan } = uplinks;
  const managed = [ipv4, ipv6].map((links) => links.filter((l) => l.managedByMwan3));
  const group = multiWan ? (managed.find((family) => family.length >= 2) ?? []) : [];
  const online = group.filter((l) => l.usable && l.health === 'online');
  const primaryTier = Math.min(...group.map((l) => l.tier));
  const backup = online.length > 0 && online.every((l) => l.tier > primaryTier);
  const unknown = group.some((l) => l.usable && l.health === 'unknown');
  return {
    up: internetLink(uplinks)?.usable,
    total: group.length,
    online: online.length,
    backup,
    unknown,
    lines: group.map((l) => ({
      name: l.name,
      usable: l.usable,
      health: l.health,
      gateway: l.gateway,
      address: l.ipv4 ?? l.ipv6,
    })),
  };
}

export const isCpu = (t: Stats['temperatures'][number]): boolean =>
  /cpu|soc/i.test(t.name) && typeof t.wiphy !== 'string' && typeof t.port !== 'string';
export const cpuTemperature = (temperatures: Stats['temperatures']): number | undefined => temperatures.find(isCpu)?.celsius;

export function connections(
  interfaces: NetworkInterface[],
  uplinks: ResolvedUplinks | undefined,
  wifi: WifiState | undefined,
  temperatures: Stats['temperatures'] | undefined,
  network: readonly Section[] = [],
): Connections {
  const enabled = (id: string): Section | undefined =>
    network.find((s) => s['.type'] === 'interface' && s['.name'] === id && !bool(s, 'disabled'));
  const protocol = str(enabled(SERVER), 'proto');
  const wgServer = protocol === 'wireguard' || protocol === 'amneziawg' ? protocol : undefined;
  const lan = interfaces.find((i) => i.interface === 'lan');
  const gateway = lan?.route?.some((r) => r.mask === 0 && (r.target === '0.0.0.0' || r.target === '::') && r.nexthop !== '');
  return {
    internet: uplinks
      ? internetState(uplinks)
      : {
          up: lan === undefined ? undefined : lan.up && gateway === true,
          total: 0,
          online: 0,
          backup: false,
          unknown: false,
          lines: [],
        },
    ap: uplinks === undefined,
    wifi,
    hot: temperatures?.some((t) => t.celsius >= HOT_C),
    wgServer,
    watchTunnels:
      wgServer !== undefined ||
      interfaces.some((i) => i.interface === SERVER || isTunnelName(i.interface)) ||
      network.some((s) => s['.type'] === 'interface' && isTunnelName(s['.name']) && !bool(s, 'disabled')),
    watchOpenVpn: enabled(OVPN) !== undefined || interfaces.some((i) => i.interface === OVPN && i.up),
  };
}

type VpnState = 'connected' | 'ready' | 'idle' | 'connecting' | 'down' | 'dns' | 'login' | 'approval' | 'exitDown';
export interface VpnRow {
  id: string;
  kind: 'wireguard' | 'openvpn' | 'tailscale' | 'amneziawg';
  page: 'vpn-client' | 'remote-access' | 'tailscale';
  state: VpnState;
  clients?: number;
  killSwitch?: boolean;
}
export const vpnFault = (row: VpnRow): boolean =>
  row.state === 'down' || row.state === 'dns' || row.state === 'login' || row.state === 'approval' || row.state === 'exitDown';

/** Watchers describe outbound traffic. A listening server needs no active peers.
 * Tailscale is one service, regardless of the size of its tailnet. */
export function vpnRows(
  wg?: WgStatus,
  ovpn?: OvpnStatus,
  ts?: Pick<TailscaleStatus, 'state' | 'me' | 'exit_node'>,
  links?: Connections,
): VpnRow[] {
  const rows: VpnRow[] = [];
  for (const [id, t] of Object.entries(wg?.tunnels ?? {})) {
    const verdict = stateOf(wg, { name: id });
    if (verdict === 'off') continue;
    const state = verdict === 'up' ? (t.state?.dns_ok === false ? 'dns' : 'connected') : verdict;
    rows.push({ id, kind: t.amneziawg === true ? 'amneziawg' : t.kind, page: 'vpn-client', state, killSwitch: t.killswitch });
  }
  if (ts !== undefined && ts.state !== 'off') {
    const state =
      ts.state === 'needs_login' || ts.me?.expired === true
        ? 'login'
        : ts.state === 'needs_approval'
          ? 'approval'
          : ts.state === 'starting'
            ? 'connecting'
            : ts.state !== 'running'
              ? 'down'
              : ts.exit_node !== null && (ts.exit_node.gone || !ts.exit_node.online)
                ? 'exitDown'
                : 'connected';
    rows.push({ id: 'tailscale', kind: 'tailscale', page: 'tailscale', state });
  }
  const host = wg?.interfaces.find((i) => i.name === SERVER);
  if (host && wg)
    rows.push({
      id: SERVER,
      kind: host.amneziawg === true ? 'amneziawg' : 'wireguard',
      page: 'remote-access',
      state: 'ready',
      clients: host.peers.filter((p) => isConnected(p, wg.now)).length,
    });
  else if (wg?.installed === true && links?.wgServer !== undefined)
    rows.push({ id: SERVER, kind: links.wgServer, page: 'remote-access', state: 'down' });
  const server = ovpn?.instances[OVPN];
  if (server?.running === true)
    rows.push({
      id: OVPN,
      kind: 'openvpn',
      page: 'remote-access',
      state: server.device_up ? 'ready' : 'connecting',
      clients: server.server?.clients.length ?? 0,
    });
  else if (ovpn?.installed === true && links?.watchOpenVpn === true)
    rows.push({ id: OVPN, kind: 'openvpn', page: 'remote-access', state: 'down' });
  return rows;
}

/** A device as the panes list it: what it's called, and the addresses to copy. */
export interface PaneDevice {
  id: string;
  name: string | undefined;
  ip: string | undefined;
  mac?: string;
  /** dBm, on the Wi-Fi */
  signal?: number | undefined;
}

export interface DeviceGroup {
  /** '5 GHz', '2.4 GHz' …, or 'wired' */
  id: string;
  /** none when the router can't say who's on a cable */
  devices: PaneDevice[] | undefined;
}

/** By name, the unnamed after them by address. */
const byName = (a: PaneDevice, b: PaneDevice): number => {
  const unnamed = Number(a.name === undefined) - Number(b.name === undefined);
  if (unnamed !== 0) return unnamed;
  const names = (a.name ?? '').localeCompare(b.name ?? '', undefined, { numeric: true, sensitivity: 'base' });
  return names === 0 ? a.id.localeCompare(b.id) : names;
};
/** '5 GHz' is 5; a name without a number comes last. */
const gigahertz = (band: string): number => {
  const n = Number.parseFloat(band);
  return Number.isNaN(n) ? 0 : n;
};

/**
 * Who's online, by how they're connected: the fastest band first, then the
 * cables. Always by name, so nothing moves under the pointer as signals
 * change. A band nobody is on isn't listed.
 */
export function deviceGroups({ clients, wiredClients }: Pick<Dashboard, 'clients' | 'wiredClients'>): DeviceGroup[] {
  const bands = new Map<string, Map<string, PaneDevice>>();
  for (const c of clients) {
    const band = c.band ?? 'Wi-Fi';
    const devices = bands.get(band) ?? new Map<string, PaneDevice>();
    bands.set(band, devices);
    // changing networks, it can be on both for a moment: the stronger one comes first
    if (!devices.has(c.mac)) devices.set(c.mac, { id: c.mac, name: c.name, ip: c.ip ?? c.ipv6[0], mac: c.mac, signal: c.signal });
  }
  const groups: DeviceGroup[] = [...bands]
    .sort(([a], [b]) => gigahertz(b) - gigahertz(a))
    .map(([id, devices]) => ({ id, devices: [...devices.values()].sort(byName) }));
  if (wiredClients === undefined) groups.push({ id: 'wired', devices: undefined });
  else if (wiredClients.length > 0)
    groups.push({
      id: 'wired',
      devices: wiredClients.map((c) => ({ id: c.mac, name: c.name, ip: c.ip, mac: c.mac })).sort(byName),
    });
  return groups;
}

/** A band and who's on it. */
export interface Band {
  id: string;
  radio: Radio;
  devices: PaneDevice[];
}

/** The bands as the router has them, the fastest first, each with its devices. */
export function bands({ radios, ...d }: Pick<Dashboard, 'radios' | 'clients'>): Band[] {
  return radios
    .map((radio) => {
      const id = radio.band ?? radio.name;
      const clients = d.clients.filter((c) => (c.radio === undefined ? c.band === id : c.radio === radio.name));
      return { id, radio, devices: deviceGroups({ clients, wiredClients: [] }).flatMap((g) => g.devices ?? []) };
    })
    .sort((a, b) => gigahertz(b.id) - gigahertz(a.id));
}

export interface VpnDetails {
  /** what the router is called on it */
  name?: string | undefined;
  /** where a tunnel of the router's connects */
  server?: string | undefined;
  /** the router's own address on it */
  address?: string | undefined;
  exitNode?: string | undefined;
  /** who's connected to it now */
  devices: PaneDevice[];
}

/** What there is to say of a VPN beyond its state. Each reading is there once it has been read. */
export function vpnDetails(
  row: VpnRow,
  read: {
    wg?: WgStatus | undefined;
    tunnels?: readonly VpnTunnel[] | undefined;
    peerNames?: ReadonlyMap<string, string> | undefined;
    ovpn?: OvpnStatus | undefined;
    ovpnServer?: OvpnServer | undefined;
    ts?: Pick<TailscaleStatus, 'me' | 'peers' | 'exit_node'> | undefined;
  },
): VpnDetails {
  const { wg, tunnels, peerNames, ovpn, ovpnServer, ts } = read;
  if (row.page === 'vpn-client') {
    const endpoint = wg?.interfaces.find((i) => i.name === row.id)?.peers[0]?.endpoint;
    const server = typeof endpoint === 'string' ? splitEndpoint(endpoint).host : tunnels?.find((t) => t.name === row.id)?.server;
    return { server, devices: [] };
  }
  if (row.kind === 'tailscale') {
    const exit = ts?.exit_node;
    return {
      name: ts?.me?.name,
      address: ts?.me?.addresses[0],
      exitNode: exit ? (exit.name ?? exit.address ?? undefined) : undefined,
      devices: (ts?.peers ?? [])
        .filter((p) => p.online)
        .map((p) => ({ id: p.id, name: p.name, ip: p.addresses[0] }))
        .sort(byName),
    };
  }
  if (row.kind === 'openvpn')
    return {
      devices: (ovpn?.instances[OVPN]?.server?.clients ?? [])
        .map((c) => ({
          id: c.name,
          name: ovpnServer?.devices.find((d) => d.section === c.name)?.name,
          ip: c.virtual4 ?? c.virtual6 ?? undefined,
        }))
        .sort(byName),
    };
  return {
    devices: (wg?.interfaces.find((i) => i.name === SERVER)?.peers ?? [])
      .filter((p) => isConnected(p, wg?.now ?? 0))
      .map((p) => ({ id: p.public_key, name: peerNames?.get(p.public_key), ip: p.allowed_ips[0]?.split('/')[0] }))
      .sort(byName),
  };
}

export interface Overview {
  health: Health;
  headline: Headline;
  links: Connections | undefined;
  vpns: VpnRow[];
  vpnUnknown: boolean;
}

/** Errors outrank warnings. A missed read can never keep an old green dot. */
export function overview(links: Connections | undefined, vpns: VpnRow[], vpnUnknown: boolean, loading: boolean): Overview {
  const result = (health: Health, headline: Headline): Overview => ({ health, headline, links, vpns, vpnUnknown });
  if (!links) return result('unknown', loading ? 'checking' : 'unavailable');
  const { internet, wifi, ap } = links;
  if (internet.up === false) return result('bad', ap ? 'noRouter' : 'offline');
  if (links.hot === true) return result('warning', 'hot');
  if (internet.backup) return result('warning', 'backup');
  if (internet.total > internet.online && !internet.unknown) return result('warning', 'link');
  if (wifi && wifi.down > 0) return result('warning', 'wifi');
  if (!ap && vpns.some(vpnFault)) return result('warning', 'vpn');
  if (loading || (wifi && wifi.pending > 0) || vpns.some((v) => v.state === 'connecting')) return result('unknown', 'checking');
  if (internet.up === undefined || internet.unknown || !wifi || links.hot === undefined || vpnUnknown)
    return result('unknown', 'unavailable');
  return result('good', 'healthy');
}
export function vpnWord(row: VpnRow): string {
  switch (row.state) {
    case 'connected':
      return STATE_WORD.up;
    case 'connecting':
      return STATE_WORD.connecting;
    case 'ready':
      return row.clients !== undefined && row.clients > 0
        ? tx('dashboard', 'guest.devices', { count: row.clients })
        : tx('shell', 'glance.ready');
    case 'down':
      return STATE_WORD.down;
    case 'idle':
      return STATE_WORD.idle;
    case 'dns':
      return tx('shell', 'glance.dns');
    case 'login':
      return tx('tailscale', 'view.notSignedIn');
    case 'approval':
      return tx('tailscale', 'view.waitingForApproval');
    case 'exitDown':
      return tx('shell', 'glance.exitDown');
  }
}

export function vpnSummary({ vpns, vpnUnknown }: Overview): string {
  if (vpnUnknown) return tx('dashboard', 'state.unknown');
  if (vpns.length === 0) return tx('dashboard', 'state.off');
  const only = vpns[0];
  if (only && vpns.length === 1) return vpnWord(only);
  const issues = vpns.filter(vpnFault).length;
  if (issues > 0) return tx('shell', 'glance.issues', { count: issues });
  return tx('shell', 'glance.active', { count: vpns.filter((r) => r.state === 'connected' || r.state === 'ready').length });
}
