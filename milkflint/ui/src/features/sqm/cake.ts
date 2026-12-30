import { tx } from '@/i18n/core';
// CAKE's statistics (milkflint.sqm_status) grouped by shaping direction,
// for Home's Smart Queue widget and the Smart Queue page's live view: the
// internet line's two directions, and what else the router shapes with
// CAKE, counted (a device's speed limit, a network's, a VPN tunnel's own).
import type { CakeQdisc, CakeTin } from '@/lib/api/stats';
import { isDeviceShaper } from '../speed-limit';
import { isVpnShaper } from '../vpn-client/sections';
import { isSubnetShaper } from '../wifi-guest/guest';

// One direction of shaping: a plain cake, or a cake_mq root with its
// per-transmit-queue cakes.
export interface Direction {
  dev: string;
  download: boolean;
  root: CakeQdisc;
  queues: CakeQdisc[];
}

/** Each CAKE at the root of a device: a plain cake, or a cake_mq root with its sub-queues. A download is on an ifb. */
function rootsOf(qdiscs: readonly CakeQdisc[]): Direction[] {
  const out: Direction[] = [];
  for (const root of qdiscs) {
    if (root.kind === 'cake_mq') {
      const major = root.handle;
      const queues = qdiscs.filter(
        (q) => q.kind === 'cake' && q.dev === root.dev && major !== undefined && q.parent?.startsWith(major) === true,
      );
      out.push({ dev: root.dev, download: root.dev.startsWith('ifb'), root, queues });
    } else if (root.parent === undefined) {
      out.push({ dev: root.dev, download: root.dev.startsWith('ifb'), root, queues: [root] });
    }
  }
  return out;
}

/** sqm's ifb for a device's download: ifb4 and the device's name, cut to the 15 characters a name may have. */
export const ifbOf = (dev: string): string => `ifb4${dev}`.slice(0, 15);

/** What else the router shapes with CAKE, each counted once for both its directions. */
export interface OtherShapers {
  /** devices' speed limits (All devices) */
  devices: number;
  /** networks' speed limits (Subnets & VLANs, Guest Wi-Fi) */
  networks: number;
  /** VPN tunnels' own Smart Queue */
  tunnels: number;
  /** anything else: another queue sqm runs, or one set up by hand */
  other: number;
}

export const NO_OTHER_SHAPERS: OtherShapers = { devices: 0, networks: 0, tunnels: 0, other: 0 };

/**
 * The internet line's directions, download first, at most one each way;
 * and how many other things CAKE shapes. A device's, a network's and a
 * tunnel's queues are told by their devices' names; of the rest, the line is
 * the queue on the WAN's device (`wan`: the interface's device and its
 * layer-3 one, a PPPoE session's) and its ifb, or else the first upload and
 * its ifb (or the first download, with no upload shaped). A device's
 * speed limit is on an ifb whose name doesn't start with "ifb": counted as a
 * direction, it would be one more "Upload".
 */
export function shapersOf(
  qdiscs: readonly CakeQdisc[],
  wan: readonly string[] = [],
): { line: Direction[]; others: OtherShapers } {
  const devices = new Set<string>();
  const networks = new Set<string>();
  const tunnels = new Set<string>();
  const rest: Direction[] = [];
  // a download's ifb4<device> is the same network's or tunnel's as the device
  const base = (dev: string): string => (dev.startsWith('ifb4') ? dev.slice(4) : dev);
  for (const d of rootsOf(qdiscs)) {
    if (isDeviceShaper(d.dev)) devices.add(d.dev.slice(3));
    else if (isSubnetShaper(d.dev)) networks.add(base(d.dev));
    else if (isVpnShaper(d.dev)) tunnels.add(base(d.dev));
    else rest.push(d);
  }
  const onWan = rest.filter((d) => wan.some((w) => d.dev === w || d.dev === ifbOf(w)));
  const from = onWan.length > 0 ? onWan : rest;
  const ups = from.filter((d) => !d.download);
  const up = ups[0];
  // its own ifb; with one upload (or none) the only download there is, whatever its ifb is called
  const down =
    from.find((d) => d.download && up !== undefined && d.dev === ifbOf(up.dev)) ??
    (ups.length <= 1 ? from.find((d) => d.download) : undefined);
  const line = [down, up].filter((d): d is Direction => d !== undefined);
  // the rest, a queue and its ifb as one
  const upOf = new Map(rest.filter((d) => !d.download).map((d) => [ifbOf(d.dev), d.dev]));
  const other = new Set(
    rest.filter((d) => !line.includes(d)).map((d) => (d.download ? (upOf.get(d.dev) ?? base(d.dev)) : d.dev)),
  );
  return {
    line,
    others: { devices: devices.size, networks: networks.size, tunnels: tunnels.size, other: other.size },
  };
}

/** Diagnostics must never fall back to a different WAN or a tunnel. */
export function savedDirections(qdiscs: readonly CakeQdisc[], device: string): Direction[] {
  if (device === '' || isDeviceShaper(device) || isVpnShaper(device) || isSubnetShaper(device)) return [];
  const roots = rootsOf(qdiscs.filter((q) => q.dev === device || q.dev === ifbOf(device)));
  return [ifbOf(device), device].flatMap((dev) => {
    const matches = roots.filter((d) => d.dev === dev);
    return matches.length === 1 ? matches : [];
  });
}

/** The internet line's directions, download first (shapersOf). */
export function directionsOf(qdiscs: readonly CakeQdisc[], wan: readonly string[] = []): Direction[] {
  return shapersOf(qdiscs, wan).line;
}

/** The others in a few words ("Also: 3 device speed limits · 1 network speed limit"); undefined when there are none. */
export function othersText(o: OtherShapers): string | undefined {
  const count = (n: number, one: string, many: string): string[] => (n === 0 ? [] : [`${String(n)} ${n === 1 ? one : many}`]);
  const parts = [
    ...count(o.devices, tx('sqm', 'cake.deviceSpeedLimit'), tx('sqm', 'cake.deviceSpeedLimits')),
    ...count(o.networks, tx('sqm', 'cake.networkSpeedLimit'), tx('sqm', 'cake.networkSpeedLimits')),
    ...count(o.tunnels, tx('sqm', 'cake.vPNTunnelQueue'), tx('sqm', 'cake.vPNTunnelQueues')),
    ...count(o.other, tx('sqm', 'cake.otherCAKEQueue'), tx('sqm', 'cake.otherCAKEQueues')),
  ];
  return parts.length === 0 ? undefined : tx('sqm', 'cake.also', { value: parts.join(' · ') });
}

export function delayMs(us: number | undefined): string {
  return us === undefined ? '—' : `${(us / 1000).toFixed(1)} ms`;
}

export interface DirectionSummary {
  /** The shaped speed, bit/s; undefined when unlimited. */
  bandwidth: number | undefined;
  /** Bytes through all its queues, for the rate between two polls. */
  bytes: number;
  /** The busiest tin's delays, in the worst queue. */
  avgDelayUs: number | undefined;
  peakDelayUs: number | undefined;
  drops: number;
  ecnMarks: number;
  flows: number;
}

export function summarize(d: Direction): DirectionSummary {
  const tins = d.queues.flatMap((q) => q.tins ?? []);
  const sum = (key: 'drops' | 'ecn_mark' | 'sparse_flows' | 'bulk_flows'): number => tins.reduce((n, t) => n + (t[key] ?? 0), 0);
  const busiest = d.queues.map((q) =>
    (q.tins ?? []).reduce<CakeTin | undefined>(
      (best, t) => ((t.sent_bytes ?? 0) > (best?.sent_bytes ?? -1) ? t : best),
      undefined,
    ),
  );
  const worst = (key: 'avg_delay_us' | 'peak_delay_us'): number | undefined =>
    busiest.reduce<number | undefined>((m, t) => (t?.[key] === undefined ? m : Math.max(m ?? 0, t[key])), undefined);
  return {
    bandwidth: typeof d.root.options?.bandwidth === 'number' ? d.root.options.bandwidth * 8 : undefined,
    bytes: d.queues.reduce((n, q) => n + (q.bytes ?? 0), 0),
    avgDelayUs: worst('avg_delay_us'),
    peakDelayUs: worst('peak_delay_us'),
    drops: sum('drops'),
    ecnMarks: sum('ecn_mark'),
    flows: sum('sparse_flows') + sum('bulk_flows'),
  };
}
