// Smart Queue's settings as saved: sqm's queues, with what the page shows
// beside them (the firewall's offloading and wan zone, the internet
// connection's device, the network's interfaces, the router's devices,
// milkflint's CAKE options); and what sch_cake's round-trip measurement is
// doing now.
import { z } from 'zod';
import { getDevices, getInterfaces } from '@/lib/api/network';
import { bool, getConfig, list, str, type Section } from '@/lib/api/uci';
import { call, UbusError, UbusStatus } from '@/lib/ubus';
import { isExtraIface } from '../networks';
import { type SqmData, sqmData } from './model';
import type { RttLive } from './rtt';

export async function loadSqm(): Promise<SqmData> {
  const [sqm, firewall, interfaces, devices, milkflint, network] = await Promise.all([
    getConfig('sqm').catch((error: unknown) => {
      if (error instanceof UbusError && error.code === UbusStatus.notFound) return undefined;
      throw error;
    }),
    getConfig('firewall'),
    getInterfaces(),
    getDevices(),
    getConfig('milkflint').catch(() => undefined),
    getConfig('network'),
  ]);
  const wan = interfaces.find((i) => i.interface === 'wan');
  return sqmData({
    sqm,
    firewall,
    milkflint,
    wanDevice: wan?.l3_device ?? wan?.device,
    wanProto: wan?.proto,
    devices: Object.keys(devices),
    network: { config: network, interfaces },
  });
}

const cakeRttSchema = z.object({
  /** sch_cake's rtt_track; null without it (or with sch_cake not loaded) */
  track: z.boolean().nullable(),
  /** the devices it measures at (rtt_wan) */
  wan: z.array(z.string()).nullable(),
  /** rwnd_clamp, ms; 0 off */
  rwnd_clamp: z.number().nullable(),
  /** connections measured now (rtt_stats' conns), read only while rtt_track is on */
  conns: z.number().nullable(),
  /** downloads held in the last second (rwnd_stats' conns), read only while rwnd_clamp is on */
  held: z.number().nullable(),
});

/** What sch_cake's round-trip measurement and the settings that use it are doing now (milkflint.cake_rtt). */
export async function getCakeRtt(): Promise<RttLive> {
  const r = await call('milkflint', 'cake_rtt', {}, cakeRttSchema);
  return {
    track: r.track,
    wan: r.wan,
    rwndClamp: r.rwnd_clamp,
    conns: r.conns,
    held: r.held,
  };
}

export const priorityStatus = z.object({
  counters_ok: z.boolean().optional(),
  generation: z.string().nullish(),
  classifier_state: z.enum(['active', 'off', 'uncertain']).optional(),
  detector_state: z.enum(['active', 'off', 'unavailable', 'waiting']).optional(),
  dscp_learn: z.boolean().nullish(),
  dscp_restore: z.boolean().nullish(),
  message: z.string().nullish(),
  warning: z.string().nullish(),
  total: z.number().default(0),
  more: z.number().default(0),
  hits: z.record(z.string(), z.number()),
  bytes: z.record(z.string(), z.number()).optional(),
  watch: z
    .object({
      unavailable: z.boolean(),
      full: z.boolean(),
      alerts: z.array(
        z.object({ device: z.string(), priority: z.enum(['voice', 'gaming']), bps: z.number(), seconds: z.number() }),
      ),
    })
    .nullish(),
  devices: z
    .array(
      z.object({
        device: z.string(),
        count: z.number(),
        p2p: z.number(),
        downloads: z.number(),
        background: z.number(),
        bytes: z.number(),
      }),
    )
    .default([]),
});
export type PriorityStatus = z.output<typeof priorityStatus>;
export function getPriorities(): Promise<PriorityStatus> {
  return call('milkflint', 'priorities', {}, priorityStatus);
}

// Return a projection only. The wireless sections also contain credentials.
export interface PriorityAp {
  iface: string;
  radio: string;
  band: string;
  networks: string[];
  ssid: string;
  map: string;
  editable: boolean;
}

export async function getPriorityMaps(): Promise<PriorityAp[]> {
  return priorityMapsOf(await getConfig('wireless'));
}

export function priorityMapsOf(wireless: Section[]): PriorityAp[] {
  const radios = new Map(wireless.filter((s) => s['.type'] === 'wifi-device').map((s) => [s['.name'], s]));
  const primary = new Set<string>();
  return wireless.flatMap((ap) => {
    if (ap['.type'] !== 'wifi-iface' || (str(ap, 'mode') ?? 'ap') !== 'ap') return [];
    const radio = str(ap, 'device') ?? '';
    const parent = radios.get(radio);
    // Wi-Fi driver edits the first main AP, even if it is disabled.
    const editable = !!parent && !primary.has(radio) && !isExtraIface(ap);
    if (editable) primary.add(radio);
    if (bool(ap, 'disabled') || bool(parent, 'disabled')) return [];
    return [
      {
        iface: ap['.name'],
        radio,
        editable,
        band: str(parent, 'band') ?? '',
        ssid: str(ap, 'ssid') ?? '',
        networks: list(ap, 'network'),
        // Missing radio means we can't establish which map would apply.
        map: parent ? (str(ap, 'qos_map_set') ?? '') : 'unknown',
      },
    ];
  });
}
