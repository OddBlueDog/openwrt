// Answers the demo makes up rather than replays. The VM's pings go out
// through the Mac it runs on, over QEMU's user network, which loses some and
// says more about that Mac's line than about a router: Network Quality's
// history is drawn here instead, as a steady line with the odd blip, and
// grows as the demo stays open.
import type { History as TrafficHistory } from '@/features/data-statistics/history';
import type { History as QualityHistory, Stat } from '@/features/network-quality/api';
import { connSearchText } from '@/features/lan/connections';
import type { Conn, Connections } from '@/features/lan/connections-api';
import type { MilkflintReply } from '@/lib/ubus-schema.generated';

/** The old demo recording has only the average. Vary the four cores in
 * balanced pairs so their mean stays exactly the recorded value. */
export function demoCores(cpu: number, t: number): number[] {
  const range = Math.min(cpu, 1 - cpu);
  const a = range * (0.6 + 0.3 * Math.sin(t / 6));
  const b = range * 0.65 * Math.cos(t / 4);
  return [cpu + a, cpu + b, cpu - a, cpu - b];
}

/** A VM's ports have no speed: the desktop is on a fast port of its own, the others share one through an access point. */
export function demoLinks(macs: readonly string[]): MilkflintReply<'milkflint.devices', 'links'> {
  const link = (mac: string) =>
    mac.startsWith('52:55:') ? { port: 'lan1', speed: 2500, shared: false } : { port: 'lan3', speed: 1000, shared: true };
  return { devices: Object.fromEntries(macs.map((m) => m.toLowerCase()).map((mac) => [mac, link(mac)])) };
}

/** Queues set to a varying speed, as the router reports them: a little under the typical speed, up and down over a minute. */
export function demoVaryingLines(
  queues: readonly Record<string, unknown>[],
  now: number,
): MilkflintReply<'milkflint.autorate', 'status'> {
  const wave = Math.sin((now / 60) * 2 * Math.PI);
  const lines = queues
    .filter((q) => q['enabled'] === '1' && q['autorate'] === '1')
    .map((q) => {
      const direction = (way: 'download' | 'upload') => {
        const typical = Number(q[way]);
        const min = Number(q[`autorate_${way}_min`] ?? typical);
        const max = Number(q[`autorate_${way}_max`] ?? typical);
        const shaped = Math.round(Math.min(max, Math.max(min, typical * (0.94 + 0.05 * wave))));
        return typical > 0 ? { shaped, min, typical, max } : null;
      };
      return {
        device: typeof q['interface'] === 'string' ? q['interface'] : '',
        state: 'measuring' as const,
        delay_ms: Math.round(4 - 3 * wave),
        download: direction('download'),
        upload: direction('upload'),
      };
    });
  return { lines };
}

/** Filter the demo VM's detailed sample as the Connections reader does.
 * Give the demo ThinkPad a small game stream so a port hint and a second
 * snapshot can be tried without sending any traffic. */
export function demoConnections(table: Connections, args: Record<string, unknown>, elapsed: number): Connections {
  const owner = '192.168.1.159';
  const laptop = table.devices.find((d) => d.addr === owner);
  const rows = [...table.rows];
  if (laptop) {
    const seconds = Math.floor(elapsed / 1000);
    const game: Conn = {
      owner,
      l3: 'ipv4',
      l4: 'udp',
      inbound: false,
      state: null,
      offloaded: false,
      remote: '198.51.100.8',
      rport: 19132,
      lport: 53012,
      out_bytes: 32000 + 2000 * seconds,
      in_bytes: 96200 + 5700 * seconds,
    };
    rows.push(game);
    rows.sort((a, b) => b.in_bytes + b.out_bytes - a.in_bytes - a.out_bytes);
    const devices = table.devices
      .map((d) =>
        d !== laptop
          ? d
          : {
              ...d,
              n: d.n + 1,
              out: d.out + game.out_bytes,
              in: d.in + game.in_bytes,
              bytes: d.bytes + game.in_bytes + game.out_bytes,
            },
      )
      .sort((a, b) => b.bytes - a.bytes);
    table = {
      ...table,
      devices,
      total: table.total + 1,
      count: table.count + 1,
      family: { ...table.family, ipv4: table.family.ipv4 + 1 },
      proto: { ...table.proto, udp: table.proto.udp + 1 },
    };
  }
  const family = args['family'];
  const owners = Array.isArray(args['addrs']) ? new Set<unknown>(args['addrs']) : undefined;
  const terms: unknown[] = Array.isArray(args['search']) ? args['search'] : [];
  const filtered = rows.filter((c) => {
    if ((family === 'ipv4' || family === 'ipv6') && c.l3 !== family) return false;
    if (owners && !owners.has(c.owner)) return false;
    if (terms.length === 0) return true;
    const text = connSearchText(c, undefined);
    return terms.every(
      (term) =>
        typeof term === 'object' &&
        term !== null &&
        'text' in term &&
        typeof term.text === 'string' &&
        (text.includes(term.text) || ('owners' in term && Array.isArray(term.owners) && term.owners.includes(c.owner))),
    );
  });
  const limit = typeof args['rows'] === 'number' ? Math.max(0, Math.min(500, args['rows'])) : 200;
  return {
    ...table,
    rows: filtered.slice(0, limit),
    cut: Math.max(0, filtered.length - limit),
    partial: table.partial || table.cut > 0,
  };
}

/** A number in [0, 1) that is always the same for `n`: the same moment draws the same way on every call. */
function noise(n: number): number {
  let x = Math.imul(n ^ 0x9e3779b9, 0x85ebca6b);
  x = Math.imul(x ^ (x >>> 13), 0xc2b2ae35);
  x ^= x >>> 16;
  return (x >>> 0) / 4294967296;
}

const round = (v: number, places: number): number => Math.round(v * 10 ** places) / 10 ** places;

/** One probe round at `t` (epoch s): gateway, internet, DNS and the three distant routes, in ms. */
function probe(t: number, dnsServers: readonly string[], routes: readonly string[]) {
  const n = (k: number): number => noise(t * 16 + k);
  // now and then a busier moment: a few ms more on the internet side
  const blip = n(0) < 0.04 ? 2 + n(1) * 6 : 0;
  const internet = round(8.6 + n(2) * 1.6 + blip, 3);
  const dns = round(internet + 1.2 + n(3) * 2.5 + (n(4) < 0.03 ? 18 : 0), 3);
  const routeBase: Record<string, number> = { uk: 9.5, eu: 17.5, us: 76 };
  return {
    t,
    gateway: round(0.18 + n(5) * 0.12, 3),
    internet,
    dns_servers: Object.fromEntries(dnsServers.map((s, i) => [s, round(dns + (i === 0 ? 0 : n(6 + i) * 3), 3)])),
    dns,
    routes: Object.fromEntries(routes.map((r, i) => [r, round((routeBase[r] ?? 40) + n(10 + i) * 1.8 + blip, 3)])),
  };
}

function probeTargets(template: Record<string, unknown>) {
  const targets = (template['targets'] ?? {}) as { dns_servers?: { key: string }[]; routes?: { key: string }[] };
  const dnsServers = (targets.dns_servers ?? []).map((s) => s.key);
  const routes = (targets.routes ?? []).map((r) => r.key);
  return { dnsServers, routes };
}

/**
 * milkflint.netquality.status as a router that has probed every `interval`
 * seconds for the last hour: `template` is a recorded reply (its targets and
 * settings are kept), `since` the last sample the page already has.
 */
export function netqualityStatus(template: Record<string, unknown>, since: number, now: number): Record<string, unknown> {
  const interval = typeof template['interval'] === 'number' && template['interval'] > 0 ? template['interval'] : 5;
  const { dnsServers, routes } = probeTargets(template);
  const end = Math.floor(now / interval) * interval;
  const start = Math.max(end - 3600, Math.floor(since / interval) * interval + interval);
  const samples = [];
  for (let t = start; t <= end; t += interval) samples.push(probe(t, dnsServers, routes));
  return { ...template, now: Math.round(now), samples };
}

// Longer ranges and the CSV use buckets instead of individual readings.
// Reuse the live targets, and cap the number of points to the largest export.
export function netqualityHistory(template: Record<string, unknown>, span: number, step: number, now: number): QualityHistory {
  const { dnsServers, routes } = probeTargets(template);
  const length = Math.min(1440, Math.ceil(span / step));
  const start = Math.floor(now / step) * step - (length - 1) * step;
  const buckets = Array.from({ length }, (_, i) => {
    const t = start + i * step;
    const p = probe(t, dnsServers, routes);
    const stat = (value: number, interval = 5): Stat => [value, round(value * (1.1 + noise(t) * 0.5), 3), 0, step / interval];
    return {
      i,
      gateway: stat(p.gateway),
      internet: stat(p.internet),
      dns: stat(p.dns),
      dns_servers: Object.fromEntries(Object.entries(p.dns_servers).map(([key, value]) => [key, stat(value)])),
      routes: Object.fromEntries(Object.entries(p.routes).map(([key, value]) => [key, stat(value, 30)])),
    };
  });
  return { now: Math.floor(now), start, step, days: 7, buckets };
}

// Spread part of each device's period totals across the last day. Derive
// every window and both the individual and household charts from those bins.
export function trafficHistory(
  devices: readonly { mac: string; down: number; up: number }[],
  mac: string,
  now: number,
): TrafficHistory {
  const step = 300;
  const since = Math.floor(now / step) * step - 86400;
  const series: TrafficHistory['series'] = Array.from({ length: 288 }, (_, i) => [since + i * step, 0, 0]);
  const windows: TrafficHistory['windows'] = {};
  devices.forEach((device, index) => {
    if (mac !== '' && device.mac !== mac.toLowerCase()) return;
    const bins = series.map((row, i) => {
      const share = noise(index * 288 + i) ** 3 / 120;
      const down = Math.floor(device.down * share);
      const up = Math.floor(device.up * share);
      row[1] += down;
      row[2] += up;
      return [down, up] as const;
    });
    const total = (hours: number): [number, number] =>
      bins.slice(-hours * 12).reduce<[number, number]>(([d, u], [down, up]) => [d + down, u + up], [0, 0]);
    windows[device.mac] = { h1: total(1), h4: total(4), h8: total(8), h24: total(24) };
  });
  return { on: true, since, series, windows };
}

// --- Nearby networks: the VM never scanned (and its pretend radios hear only
// each other), so scans are made up: one already done when the page opens,
// and any scan asked for runs a few seconds and finds the same neighbourhood,
// each signal moving a little from scan to scan.

interface Neighbour {
  ssid: string | null;
  bssid: string;
  channel: number;
  width: number;
  /** dBm, before the scan's own wobble */
  signal: number;
  standard: string;
  akm: string[];
  mfp: string | null;
  stations?: number;
  utilization?: number;
}

/** A household's worth of neighbours, on the channels such networks pick. */
const NEIGHBOURS: readonly Neighbour[] = [
  {
    ssid: 'Maple Wi-Fi',
    bssid: 'a2:7c:19:4e:01:10',
    channel: 1,
    width: 20,
    signal: -58,
    standard: 'ax',
    akm: ['psk', 'sae'],
    mfp: 'capable',
    stations: 6,
    utilization: 92,
  },
  {
    ssid: 'Studio Wi-Fi',
    bssid: 'a2:7c:19:4e:02:20',
    channel: 6,
    width: 20,
    signal: -71,
    standard: 'n',
    akm: ['psk'],
    mfp: null,
  },
  {
    ssid: 'Garden Office',
    bssid: 'a2:7c:19:4e:03:30',
    channel: 11,
    width: 20,
    signal: -76,
    standard: 'ac',
    akm: ['psk'],
    mfp: null,
  },
  {
    ssid: 'Hub-7XKQ2C',
    bssid: 'a2:7c:19:4e:04:40',
    channel: 11,
    width: 20,
    signal: -66,
    standard: 'ax',
    akm: ['psk', 'sae'],
    mfp: 'capable',
    stations: 4,
    utilization: 61,
  },
  {
    ssid: 'DIRECT-4F-Printer',
    bssid: 'a2:7c:19:4e:05:50',
    channel: 6,
    width: 20,
    signal: -80,
    standard: 'n',
    akm: ['psk'],
    mfp: null,
  },
  { ssid: null, bssid: 'a2:7c:19:4e:06:60', channel: 1, width: 20, signal: -83, standard: 'n', akm: ['psk'], mfp: null },
  {
    ssid: 'Guest-4417',
    bssid: 'a2:7c:19:4e:07:70',
    channel: 6,
    width: 20,
    signal: -74,
    standard: 'ax',
    akm: ['sae'],
    mfp: 'required',
  },
  {
    ssid: 'Maple Wi-Fi',
    bssid: 'a2:7c:19:4e:01:11',
    channel: 44,
    width: 80,
    signal: -67,
    standard: 'ax',
    akm: ['psk', 'sae'],
    mfp: 'capable',
    stations: 9,
    utilization: 38,
  },
  {
    ssid: 'Hub-7XKQ2C',
    bssid: 'a2:7c:19:4e:04:41',
    channel: 52,
    width: 80,
    signal: -72,
    standard: 'ax',
    akm: ['psk', 'sae'],
    mfp: 'capable',
    stations: 2,
    utilization: 24,
  },
  {
    ssid: 'Studio Wi-Fi 5G',
    bssid: 'a2:7c:19:4e:02:21',
    channel: 100,
    width: 80,
    signal: -79,
    standard: 'ac',
    akm: ['psk'],
    mfp: null,
  },
  {
    ssid: 'Mesh-Upstairs',
    bssid: 'a2:7c:19:4e:08:80',
    channel: 149,
    width: 80,
    signal: -69,
    standard: 'ax',
    akm: ['sae'],
    mfp: 'required',
    stations: 3,
    utilization: 17,
  },
  { ssid: 'TV-Stick-Setup', bssid: 'a2:7c:19:4e:09:90', channel: 36, width: 20, signal: -84, standard: 'ac', akm: [], mfp: null },
  {
    ssid: 'Garden Office',
    bssid: 'a2:7c:19:4e:03:31',
    channel: 112,
    width: 40,
    signal: -86,
    standard: 'ac',
    akm: ['psk'],
    mfp: null,
  },
  {
    ssid: 'Cafe Free WiFi',
    bssid: 'a2:7c:19:4e:0a:a0',
    channel: 157,
    width: 40,
    signal: -88,
    standard: 'n',
    akm: ['owe'],
    mfp: 'required',
  },
];

/** The centre of a `width` MHz channel holding 5 GHz channel `ch`. */
function centre5g(ch: number, width: number): number {
  if (width <= 20) return 5000 + ch * 5;
  const span = width / 5; // in channel numbers
  const base = ch >= 149 ? 149 : 36;
  const first = base + Math.floor((ch - base) / span) * span;
  return 5000 + (first + (span - 4) / 2) * 5;
}

function network(n: Neighbour, scan: number): Record<string, unknown> {
  const twoG = n.channel <= 14;
  const mhz = twoG ? 2407 + n.channel * 5 : 5000 + n.channel * 5;
  const wobble = Math.round((noise(scan * 97 + Number.parseInt(n.bssid.slice(-2), 16)) - 0.5) * 6);
  return {
    bssid: n.bssid,
    ssid: n.ssid,
    mhz,
    band: twoG ? '2g' : '5g',
    channel: n.channel,
    width: n.width,
    center: twoG ? mhz : centre5g(n.channel, n.width),
    signal: n.signal + wobble,
    seen_ms: Math.round(noise(scan * 31 + n.channel) * 900),
    standard: n.standard,
    security: {
      privacy: n.akm.length > 0,
      wpa: null,
      rsn: n.akm.length === 0 ? null : { ciphers: ['ccmp'], akm: n.akm, mfp: n.mfp },
    },
    stations: n.stations ?? null,
    utilization: n.utilization ?? null,
    country: 'GB',
    wps: null,
    radio: twoG ? 'phy0' : 'phy1',
  };
}

/** This router's radios, as it scanned with them. */
const SCAN_RADIOS = [
  { phy: 'phy0', ifname: 'phy0-ap0', band: '2g', mhz: 2437, width: 20, center: 2437, error: null, duration_ms: 1900 },
  { phy: 'phy1', ifname: 'phy1-ap0', band: '5g', mhz: 5180, width: 80, center: 5210, error: null, duration_ms: 3400 },
];
const SCAN_SECONDS = 4;

/** Scans asked for and their results, as milkflint.wifiscan keeps them. */
export class WifiScans {
  private started: number;
  private phys: string[] = ['phy0', 'phy1'];
  private count = 1;

  constructor(now: number) {
    // one done before the visitor came
    this.started = now - 600;
  }

  start(phys: unknown, now: number): Record<string, unknown> {
    if (now - this.started < SCAN_SECONDS) return { error: 'busy' };
    const asked = Array.isArray(phys) ? phys.filter((p): p is string => typeof p === 'string') : [];
    this.phys = asked.length > 0 ? asked : ['phy0', 'phy1'];
    this.started = now;
    this.count += 1;
    return { started: true };
  }

  results(now: number): Record<string, unknown> {
    const t = Math.round(now);
    const started = Math.round(this.started);
    const radios = SCAN_RADIOS.filter((r) => this.phys.includes(r.phy));
    if (now - this.started < SCAN_SECONDS) return { state: 'running', started, now: t, phys: this.phys, radios };
    return {
      state: 'done',
      started,
      finished: started + SCAN_SECONDS,
      now: t,
      phys: this.phys,
      radios,
      networks: NEIGHBOURS.filter((n) => this.phys.includes(n.channel <= 14 ? 'phy0' : 'phy1')).map((n) =>
        network(n, this.count),
      ),
    };
  }
}
