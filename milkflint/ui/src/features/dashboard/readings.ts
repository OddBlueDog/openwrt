// What Home shows, worked out from the router's readings: one set every
// POLL_MS (two batched requests), plus the wired devices (the neighbour
// table) every NEIGHBORS_MS and the board's ports once. Rates and CPU use
// come from the difference between two readings, and the charts from a
// rolling history: nextDashboard() takes each new reading once, with what
// it carried from the last (see use-dashboard.ts).
import {
  type BuiltinPort,
  clientMac,
  getDevices,
  getHostHints,
  getInterfaces,
  getLeases,
  globalIpv6,
  inSubnet,
  isReachable,
  isPrivateMac,
  type getNeighbors,
  type NetworkInterface,
} from '@/lib/api/network';
import { getSqmStatus, getStats, queuesConfirmed, type Stats } from '@/lib/api/stats';
import { mergeSeries } from '@/lib/merge-series';
import { rate } from '@/lib/rates';
import { getBoard, getInfo, memoryInUse, type Board, type SystemInfo } from '@/lib/api/system';
import { getConfig, list, type Section } from '@/lib/api/uci';
import { internetLink, loadUplinkSources, type Mwan3HealthMap, resolveUplinks } from '@/lib/api/uplinks';
import { bandOf, describeRate, generationOf, getAccessPoints, getWirelessStatus, stationSnr } from '@/lib/api/wireless';
import { deviceName } from '../clients/model';
import { givenName, reservedIp } from '../clients/reservations';
import { wanZone } from '../multi-wan/sections';
import { type DirectionSummary, type OtherShapers, shapersOf, summarize } from '../sqm/cake';
import type { HomeHistory } from './api';
import { wiredDevices } from './model';
import { BACKUP } from '../usb-internet/backup';
import { type Port, portList, portsOf } from './ports';

export const READINGS_KEY = ['dashboard', 'readings'] as const;
export const POLL_MS = 2000;
export const HISTORY = 60; // samples: 2 minutes

/** How often Home asks for the wired devices (the neighbour table): they change slowly. */
export const NEIGHBORS_MS = 30_000;

export type Neighbors = Awaited<ReturnType<typeof getNeighbors>>;

export interface Sample {
  /** When it was taken, epoch seconds (this browser's clock). */
  t: number;
  cpu: number | undefined;
  /** Busy share by CPU number. Older routers recorded only the overall share. */
  cores?: readonly (number | null)[] | undefined;
  memory: number;
  wanDown: number | undefined;
  wanUp: number | undefined;
  wifiDown: number | undefined;
  wifiUp: number | undefined;
  /** Devices online: on Wi-Fi, and wired when that's known. */
  devices: number;
  /** Tracked connections (`nf_conntrack_count`). */
  conntrack?: number | undefined;
}

/** Converts router-recorded history into browser-clock `Sample`s (at most `HISTORY`). */
export function seedSamples(history: HomeHistory, receivedAtSec: number): Sample[] {
  const offset = receivedAtSec - history.now;
  return history.samples.slice(-HISTORY).map((s): Sample => ({
    t: s.t + offset,
    cpu: s.cpu ?? undefined,
    cores: s.cores,
    memory: s.memory ?? 0,
    wanDown: s.wan_down ?? undefined,
    wanUp: s.wan_up ?? undefined,
    wifiDown: s.wifi_down ?? undefined,
    wifiUp: s.wifi_up ?? undefined,
    devices: s.devices,
    conntrack: s.conntrack ?? undefined,
  }));
}

const MERGE_TOLERANCE_S = (POLL_MS / 1000) * 0.75;

function sampleCompleteness(s: Sample): number {
  return (
    (s.cpu !== undefined ? 1 : 0) +
    (s.cores?.some((v) => v !== null) === true ? 1 : 0) +
    (s.wanDown !== undefined ? 1 : 0) +
    (s.wifiDown !== undefined ? 1 : 0) +
    (s.conntrack !== undefined ? 1 : 0)
  );
}

/**
 * The router's history (`incoming`) merged into the samples the page has (both
 * chronological), capped at `HISTORY`: the page's samples stay, the router's fill
 * the gaps, and one near a sample with fewer figures (the first poll after a load
 * has no rates yet) gives it its figures (lib/merge-series.ts).
 */
export function mergeHistory(existing: readonly Sample[], incoming: readonly Sample[]): Sample[] {
  return mergeSeries(
    existing,
    incoming,
    (s) => s.t,
    MERGE_TOLERANCE_S,
    (a, b) => sampleCompleteness(a) > sampleCompleteness(b),
    (s, t) => ({ ...s, t }),
  ).slice(-HISTORY);
}

/**
 * Appends a live reading to `existing` while preserving strict chronological order
 * (even when a stalled poll's timestamp is older than a freshly merged router history).
 */
export function appendSample(existing: readonly Sample[], sample: Sample): Sample[] {
  const last = existing[existing.length - 1];
  if (last === undefined || sample.t > last.t + MERGE_TOLERANCE_S) {
    return [...existing, sample].slice(-HISTORY);
  }
  if (sample.t >= last.t - MERGE_TOLERANCE_S) {
    return [...existing.slice(0, -1), { ...sample, t: Math.max(sample.t, last.t) }].slice(-HISTORY);
  }
  // A stalled poll arrived with a timestamp behind what router history already filled:
  // merge it into its chronological position instead of appending backwards.
  return mergeHistory(existing, [sample]);
}

export interface Radio {
  name: string;
  /** phy0, …: what its temperature sensor is under */
  phy: string | undefined;
  up: boolean;
  /** No network switched on: off by choice (Networks & radios), not down. */
  off: boolean;
  /** Waiting to start, choosing a channel, or listening for radar (DFS CAC). */
  pending?: boolean | undefined;
  band: string | undefined;
  channel: number | undefined;
  htmode: string | undefined;
  txpower: number | undefined;
  noise: number | undefined;
  ssids: string[];
  clients: number;
  /** Traffic through its networks since the last sample, bit/s: to devices, and from them. */
  rateDown: number | undefined;
  rateUp: number | undefined;
}

export interface Client {
  mac: string;
  /** The name you gave it (All devices), else the one it sent, else one the router learned another way. */
  name: string | undefined;
  nameFrom: 'you' | 'device' | 'router' | undefined;
  /** It uses a private (made-up) MAC address. */
  privateMac: boolean;
  /** The newest Wi-Fi generation it's been seen using (7, 6, 5, 4; 0 for older). */
  generation: number | undefined;
  ip: string | undefined;
  /** The addresses reserved for it, one per network (it always gets the one on the network it joins): the one on its network now first. */
  reservedIps: string[];
  ipv6: string[];
  /** Radio name this station is associated on (e.g. radio0), when known. */
  radio?: string | undefined;
  band: string | undefined;
  ssid: string | undefined;
  signal: number | undefined;
  /** Signal-to-noise ratio, dB. */
  snr: number | undefined;
  /** Link rates in bit/s, as negotiated (not traffic). */
  rxRate: number | undefined;
  txRate: number | undefined;
  rxDescription: string | undefined;
  txDescription: string | undefined;
  /** Bytes since it joined: to it and from it. */
  txBytes: number | undefined;
  rxBytes: number | undefined;
  connectedSeconds: number | undefined;
  /** Its traffic since the last sample, bit/s: what it downloads (the router sends), and uploads. */
  down: number | undefined;
  up: number | undefined;
}

/** A device on a cable, as far as the router can tell: what it's called and the address it answers on. */
export interface WiredClient {
  mac: string;
  name: string | undefined;
  ip: string;
}

/** One direction of Smart Queue's shaping, with its rate since the last sample. */
export interface CakeDirection extends DirectionSummary {
  dev: string;
  download: boolean;
  /** bit/s */
  rate: number | undefined;
}

export interface Dashboard {
  board: Board;
  info: SystemInfo;
  stats: Stats;
  cpu: number | undefined;
  cores: (number | null)[];
  /** The internet connection in use: wan6 when only IPv6 works. */
  wan: NetworkInterface | undefined;
  wan6: NetworkInterface | undefined;
  /** The second connection over USB (../usb-internet), when there is one. */
  wanUsb: NetworkInterface | undefined;
  lan: NetworkInterface | undefined;
  radios: Radio[];
  clients: Client[];
  /** A missed station list makes a connection unsafe to classify as Ethernet. */
  wifiIncomplete?: boolean;
  /** Devices online on the LAN's cables (answering, and not on the Wi-Fi); undefined when the router can't say. */
  wired: number | undefined;
  /** Those devices: undefined when the router can't say. */
  wiredClients: WiredClient[] | undefined;
  /** The MACs that answer the router, on any of its networks; undefined when it can't say. */
  answering: ReadonlySet<string> | undefined;
  /** The router's Ethernet ports: the WAN port first. */
  ports: Port[];
  /** A failed or ambiguous read says nothing about whether shaping is on. */
  queuesOk: boolean;
  /** The internet line's Smart Queue, download first. */
  cake: CakeDirection[];
  /** What else CAKE shapes: devices' and networks' speed limits, VPN tunnels' queues. */
  shapers: OtherShapers;
  history: Sample[];
}

interface Counters {
  at: number;
  cpu: Stats['cpu'];
  bytes: Map<string, { rx: number; tx: number }>;
  /** bytes through each CAKE direction, by device */
  cake: Map<string, number>;
  /** bytes each Wi-Fi device has sent and received, by MAC */
  stations: Map<string, { tx: number | undefined; rx: number | undefined }>;
}

function cpuUse(prev: Stats['cpu'][number] | undefined, cur: Stats['cpu'][number]): number | undefined {
  if (prev === undefined) return undefined;
  const total = cur.total - prev.total;
  const idle = cur.idle - prev.idle;
  return total > 0 ? Math.max(0, Math.min(1, 1 - idle / total)) : undefined;
}

function sum(values: readonly (number | undefined)[]): number | undefined {
  let total = 0;
  for (const v of values) {
    if (v === undefined) return undefined;
    total += v;
  }
  return total;
}

/** One reading of the router, as asked every POLL_MS. */
export interface Readings {
  board: Board;
  info: SystemInfo;
  stats: Stats;
  devices: Awaited<ReturnType<typeof getDevices>>;
  interfaces: NetworkInterface[];
  wireless: Awaited<ReturnType<typeof getWirelessStatus>>;
  leases: Awaited<ReturnType<typeof getLeases>>;
  hints: Awaited<ReturnType<typeof getHostHints>>;
  dhcp: Awaited<ReturnType<typeof getConfig>>;
  sqm: Awaited<ReturnType<typeof getSqmStatus>> | undefined;
  /** Optional Multi-WAN / uplink config and health (omitted in minimal test fixtures). */
  mwan3?: Section[] | undefined;
  network?: Section[] | undefined;
  firewall?: Section[] | undefined;
  mwan3Health?: Mwan3HealthMap | null | undefined;
  /** the access points with their live details (a second batched request) */
  live: Awaited<ReturnType<typeof getAccessPoints>>;
  /** when it was read: performance.now() (for rates), and epoch seconds (this browser's clock, for the charts) */
  at: number;
  t: number;
}

/**
 * A device's fixed addresses (one per network, a host section each), the
 * one on the network of `ip` (the address it has now) first, by the
 * router's own subnets.
 */
export function reservedFirstHere(
  hosts: readonly Section[],
  ip: string | undefined,
  subnets: readonly { ip: string; prefix: number }[],
): string[] {
  const here = (r: string): boolean =>
    ip !== undefined && subnets.some((n) => inSubnet(r, n.ip, n.prefix) && inSubnet(ip, n.ip, n.prefix));
  const all = hosts.flatMap((h) => {
    const r = reservedIp(h);
    return r === undefined ? [] : [r];
  });
  return [...all.filter(here), ...all.filter((r) => !here(r))];
}

export async function getReadings(): Promise<Readings> {
  const [board, info, stats, devices, interfaces, wireless, leases, hints, dhcp, sqm, uplinks] = await Promise.all([
    getBoard(),
    getInfo(),
    getStats(),
    getDevices(),
    getInterfaces(),
    getWirelessStatus(),
    getLeases().catch(() => []),
    getHostHints().catch(() => ({})),
    getConfig('dhcp').catch(() => []),
    getSqmStatus().catch(() => undefined),
    loadUplinkSources().catch(() => ({ mwan3: [], network: [], firewall: [], health: null })),
  ]);
  const at = performance.now();
  const t = Date.now() / 1000;
  const live = await getAccessPoints(wireless);
  const resolved = resolveUplinks(interfaces, uplinks, uplinks.health);
  // `pnpm dev` on the VM, which has no sensors: sample ones, so the Temperatures card shows (never in the built UI)
  if (import.meta.env.DEV && stats.temperatures.length === 0) {
    const { sampleTemperatures } = await import('@/dev/sample-sensors');
    const phys = Object.values(wireless).flatMap((r) =>
      r.disabled !== true && r.iwinfo?.phy !== undefined ? [r.iwinfo.phy] : [],
    );
    stats.temperatures = sampleTemperatures(phys, resolved.primaryV4?.device);
  }
  return {
    board,
    info,
    stats,
    devices,
    interfaces,
    wireless,
    leases,
    hints,
    dhcp,
    sqm,
    mwan3: uplinks.mwan3,
    network: uplinks.network,
    firewall: uplinks.firewall,
    mwan3Health: uplinks.health,
    live,
    at,
    t,
  };
}

/** What one reading hands the next: the counters rates start from, the history, each client's newest Wi-Fi generation. */
export interface Carry {
  counters: Counters | undefined;
  history: Sample[];
  generations: Map<string, number>;
}

export const startCarry = (): Carry => ({ counters: undefined, history: [], generations: new Map() });

/** Home's figures from a new reading, the wired devices and the board's ports, and what to carry to the next. */
export function nextDashboard(
  r: Readings,
  neighbors: Neighbors | undefined,
  builtin: BuiltinPort[] | undefined,
  carry: Carry,
): { dashboard: Dashboard; carry: Carry } {
  const { board, info, stats, devices, interfaces, wireless, leases, hints, dhcp, sqm, live } = r;
  const now = r.at;

  // Rates since the previous sample.
  const prev = carry.counters;
  const seconds = prev === undefined ? 0 : (now - prev.at) / 1000;
  const bytes = new Map(
    Object.entries(devices).flatMap(([dev, d]) =>
      d.statistics === undefined ? [] : [[dev, { rx: d.statistics.rx_bytes, tx: d.statistics.tx_bytes }] as const],
    ),
  );
  const rateOf = (dev: string | undefined, dir: 'rx' | 'tx'): number | undefined =>
    dev === undefined ? undefined : rate(prev?.bytes.get(dev)?.[dir], bytes.get(dev)?.[dir], seconds);

  const bandName = (band: string | undefined): string | undefined =>
    band === '2g' ? '2.4 GHz' : band === '5g' ? '5 GHz' : band === '6g' ? '6 GHz' : band === '60g' ? '60 GHz' : band;
  const radios: Radio[] = Object.entries(wireless)
    .filter(([, r]) => r.disabled !== true)
    .map(([name, r]) => {
      const mine = live.filter((l) => l.radio === name);
      const iw = mine[0]?.info;
      const aps = (r.interfaces ?? []).filter((i) => i.config?.disabled !== true && (i.config?.mode ?? 'ap') === 'ap');
      const carrier = mine.some((l) => devices[l.ifname]?.carrier === true);
      const devUp = mine.some((l) => devices[l.ifname]?.up === true);
      const pending = aps.length > 0 && (r.pending === true || (r.up && devUp && !carrier));
      return {
        name,
        phy: r.iwinfo?.phy,
        // on when a network broadcasts: a radio with none on (a fresh install) is up all the same,
        // and a network hostapd couldn't start has no link
        up: r.up && carrier,
        off: aps.length === 0,
        ...(pending ? { pending: true } : {}),
        band: bandOf(iw?.frequency) ?? bandName(r.config?.band),
        channel: iw?.channel,
        htmode: iw?.htmode ?? r.config?.htmode,
        txpower: iw?.txpower,
        noise: iw?.noise,
        ssids: mine.flatMap((l) => (l.ssid !== undefined ? [l.ssid] : [])),
        clients: mine.reduce((n, l) => n + l.stations.length, 0),
        // an access point's tx is what its devices download
        rateDown: mine.length === 0 ? undefined : sum(mine.flatMap((l) => l.netdevs).map((d) => rateOf(d, 'tx'))),
        rateUp: mine.length === 0 ? undefined : sum(mine.flatMap((l) => l.netdevs).map((d) => rateOf(d, 'rx'))),
      };
    });

  // Names as All devices finds them. A device that moved network holds two leases a while: the newest is the one it uses.
  const left = (e: number | false | undefined): number => (e === false ? Infinity : (e ?? 0));
  const leaseByMac = new Map([...leases].sort((a, b) => left(a.expires) - left(b.expires)).map((l) => [clientMac(l.macaddr), l]));
  const hintByMac = new Map(Object.entries(hints).map(([mac, h]) => [clientMac(mac), h]));
  // a device has a host section on each network it has a fixed address on
  const hostsByMac = new Map<string, Section[]>();
  for (const h of dhcp) {
    if (h['.type'] !== 'host') continue;
    for (const mac of list(h, 'mac').map(clientMac)) hostsByMac.set(mac, [...(hostsByMac.get(mac) ?? []), h]);
  }
  const subnets = interfaces.flatMap((i) => (i['ipv4-address'] ?? []).map((a) => ({ ip: a.address, prefix: a.mask })));
  const seen = new Map<string, number>();
  const clients: Client[] = live.flatMap((l) =>
    l.stations.map((s): Client => {
      const mac = clientMac(s.mac);
      const lease = leaseByMac.get(mac);
      const hint = hintByMac.get(mac);
      const hosts = hostsByMac.get(mac) ?? [];
      const given = givenName(hosts);
      const name = deviceName(given, lease?.hostname, hint?.name);
      const ip = lease?.ipaddr ?? hint?.ipaddrs?.[0];
      const reservedIps = reservedFirstHere(hosts, ip, subnets);
      const generation = [generationOf(s.rx), generationOf(s.tx), carry.generations.get(mac)].reduce<number | undefined>(
        (a, b) => (b === undefined ? a : Math.max(a ?? 0, b)),
        undefined,
      );
      if (generation !== undefined) seen.set(mac, generation);
      return {
        mac,
        name,
        nameFrom:
          name === undefined ? undefined : given !== undefined ? 'you' : lease?.hostname !== undefined ? 'device' : 'router',
        privateMac: isPrivateMac(mac),
        generation,
        ip: ip ?? reservedIps[0],
        reservedIps,
        ipv6: globalIpv6(hint?.ip6addrs),
        radio: l.radio,
        band: bandOf(l.info?.frequency) ?? bandName(wireless[l.radio]?.config?.band),
        ssid: l.ssid,
        signal: s.signal_avg ?? s.signal,
        snr: stationSnr(s, l.info?.noise),
        rxRate: s.rx?.rate === undefined ? undefined : s.rx.rate * 1000,
        txRate: s.tx?.rate === undefined ? undefined : s.tx.rate * 1000,
        rxDescription: describeRate(s.rx),
        txDescription: describeRate(s.tx),
        txBytes: s.tx?.bytes,
        rxBytes: s.rx?.bytes,
        connectedSeconds: s.connected_time,
        down: rate(prev?.stations.get(mac)?.tx, s.tx?.bytes, seconds),
        up: rate(prev?.stations.get(mac)?.rx, s.rx?.bytes, seconds),
      };
    }),
  );
  clients.sort((a, b) => (b.signal ?? -200) - (a.signal ?? -200));

  const uplinks = resolveUplinks(
    interfaces,
    { mwan3: r.mwan3 ?? [], network: r.network ?? [], firewall: r.firewall ?? [] },
    r.mwan3Health,
  );
  const line = internetLink(uplinks);
  const wan = line?.iface;
  const wan6 = uplinks.primaryV6?.iface;
  const lan = interfaces.find((i) => i.interface === 'lan');
  // in access point mode the main router answers on the LAN too: it isn't one of the devices
  const gateway = lan?.route?.find((r) => r.target === '0.0.0.0' && r.mask === 0)?.nexthop;
  const wifiIncomplete = live.some((ap) => ap.incomplete === true);
  const wired = wiredDevices(
    wifiIncomplete ? undefined : neighbors,
    lan?.['ipv4-address']?.[0],
    new Set(clients.map((c) => c.mac)),
    new Set(gateway === undefined ? [] : [gateway]),
  );
  const wiredClients =
    wired &&
    [...wired].map(([mac, ip]): WiredClient => ({
      mac,
      name: deviceName(givenName(hostsByMac.get(mac) ?? []), leaseByMac.get(mac)?.hostname, hintByMac.get(mac)?.name),
      ip,
    }));

  // an empty table is a router without the reader: nothing is known
  const answering =
    neighbors === undefined || neighbors.length === 0
      ? undefined
      : new Set(neighbors.filter(isReachable).map((n) => clientMac(n.mac)));

  const wanZoneNames = [
    ...new Set([
      ...list(wanZone(r.firewall ?? []), 'network'),
      ...uplinks.ipv4.map((u) => u.name),
      ...uplinks.ipv6.map((u) => u.name),
    ]),
  ];
  const ports = portsOf(portList(builtin, devices, wan), devices, interfaces, rateOf, wanZoneNames);

  // the internet line's: the queue on the WAN's device, a PPPoE session's or its port
  const queuesOk = queuesConfirmed(sqm);
  const shaping = shapersOf(
    queuesOk ? (sqm?.qdiscs ?? []) : [],
    [wan?.l3_device, wan?.device].filter((dev): dev is string => dev !== undefined),
  );
  const cake = shaping.line.map((d): CakeDirection => {
    const summary = summarize(d);
    return { ...summary, dev: d.dev, download: d.download, rate: rate(prev?.cake.get(d.dev), summary.bytes, seconds) };
  });
  const counters: Counters = {
    at: now,
    cpu: stats.cpu,
    bytes,
    cake: new Map(cake.map((c) => [c.dev, c.bytes])),
    stations: new Map(clients.map((c) => [c.mac, { tx: c.txBytes, rx: c.rxBytes }])),
  };

  const wanDev = wan?.l3_device ?? wan?.device;
  const memory = memoryInUse(info.memory) / info.memory.total;
  // On the first live poll after seeding from the router's RAM history, carry
  // forward the fresh seeded rates/CPU so frame 1 doesn't flash `—` or insert
  // a null notch at "Now" before poll 2 computes live browser deltas.
  const seededTail = prev === undefined && carry.history.length > 0 ? carry.history[carry.history.length - 1] : undefined;
  const freshSeed = seededTail !== undefined && r.t - seededTail.t <= (POLL_MS / 1000) * 3 ? seededTail : undefined;
  const cpuPrev = new Map(prev?.cpu.map((c) => [c.name, c]));
  const overall = stats.cpu.find((c) => c.name === 'cpu');
  const cpu = (overall === undefined ? undefined : cpuUse(cpuPrev.get('cpu'), overall)) ?? freshSeed?.cpu;
  // Match the recorder's cpuN slots even if a core is missing. An unavailable
  // delta leaves a gap, whereas a measured 0% is a real point.
  const cores: (number | null)[] = [];
  for (const c of stats.cpu) {
    const id = /^cpu(\d{1,3})$/.exec(c.name)?.[1];
    if (id === undefined) continue;
    const i = Number(id);
    while (cores.length <= i) cores.push(null);
    cores[i] = cpuUse(cpuPrev.get(c.name), c) ?? freshSeed?.cores?.[i] ?? null;
  }
  const sample: Sample = {
    t: r.t,
    cpu,
    cores,
    memory,
    // The router's WAN rx is the household's download.
    wanDown: rateOf(wanDev, 'rx') ?? freshSeed?.wanDown,
    wanUp: rateOf(wanDev, 'tx') ?? freshSeed?.wanUp,
    // An access point's tx is what clients download.
    wifiDown: sum(live.flatMap((ap) => ap.netdevs).map((d) => rateOf(d, 'tx'))) ?? freshSeed?.wifiDown,
    wifiUp: sum(live.flatMap((ap) => ap.netdevs).map((d) => rateOf(d, 'rx'))) ?? freshSeed?.wifiUp,
    devices: clients.length + (wired?.size ?? 0),
    conntrack: stats.conntrack.count ?? undefined,
  };
  const history = appendSample(carry.history, sample);

  return {
    dashboard: {
      board,
      info,
      stats,
      cpu,
      cores,
      // With no healthy alternative, the preferred lease can still be
      // present. Home's connectivity badges must follow the failed probe.
      wan: wan !== undefined && line !== undefined && wan.up !== line.usable ? { ...wan, up: line.usable } : wan,
      wan6,
      wanUsb: interfaces.find((i) => i.interface === BACKUP),
      lan,
      radios,
      clients,
      wifiIncomplete,
      wired: wired?.size,
      wiredClients,
      answering,
      ports,
      cake,
      queuesOk,
      shapers: shaping.others,
      history,
    },
    carry: { counters, history, generations: seen },
  };
}
