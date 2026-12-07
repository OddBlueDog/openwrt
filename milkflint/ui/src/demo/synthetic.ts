// Answers the demo makes up rather than replays. The VM's pings go out
// through the Mac it runs on, over QEMU's user network, which loses some and
// says more about that Mac's line than about a router: Network Quality's
// history is drawn here instead, as a steady line with the odd blip, and
// grows as the demo stays open.

/** A number in [0, 1) that is always the same for `n`: the same moment draws the same way on every call. */
function noise(n: number): number {
  let x = Math.imul(n ^ 0x9e3779b9, 0x85ebca6b);
  x = Math.imul(x ^ (x >>> 13), 0xc2b2ae35);
  x ^= x >>> 16;
  return (x >>> 0) / 4294967296;
}

const round = (v: number, places: number): number => Math.round(v * 10 ** places) / 10 ** places;

/** One probe round at `t` (epoch s): gateway, internet, DNS and the three distant routes, in ms. */
function probe(t: number, dnsServers: readonly string[], routes: readonly string[]): Record<string, unknown> {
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

/**
 * milkflint.netquality.status as a router that has probed every `interval`
 * seconds for the last hour: `template` is a recorded reply (its targets and
 * settings are kept), `since` the last sample the page already has.
 */
export function netqualityStatus(template: Record<string, unknown>, since: number, now: number): Record<string, unknown> {
  const interval = typeof template['interval'] === 'number' && template['interval'] > 0 ? template['interval'] : 5;
  const targets = (template['targets'] ?? {}) as { dns_servers?: { key: string }[]; routes?: { key: string }[] };
  const dnsServers = (targets.dns_servers ?? []).map((s) => s.key);
  const routes = (targets.routes ?? []).map((r) => r.key);
  const end = Math.floor(now / interval) * interval;
  const start = Math.max(end - 3600, Math.floor(since / interval) * interval + interval);
  const samples = [];
  for (let t = start; t <= end; t += interval) samples.push(probe(t, dnsServers, routes));
  return { ...template, now: Math.round(now), samples };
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
    ssid: 'Hartley Home',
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
  { ssid: 'Flat 3B', bssid: 'a2:7c:19:4e:02:20', channel: 6, width: 20, signal: -71, standard: 'n', akm: ['psk'], mfp: null },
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
    ssid: 'Hartley Home',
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
    ssid: 'Flat 3B 5G',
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
