// Smart Queue's settings as saved: sqm's queues, with what the page shows
// beside them (the firewall's offloading and wan zone, the internet
// connection's device, the network's interfaces, the router's devices,
// milkflint's CAKE options); and what sch_cake's round-trip measurement is
// doing now.
import { z } from 'zod';
import { getDevices, getInterfaces } from '@/lib/api/network';
import { bool, getConfig, str, type Section } from '@/lib/api/uci';
import { call } from '@/lib/ubus';
import { type SqmData, sqmData } from './model';
import type { RttLive } from './rtt';

export async function loadSqm(): Promise<SqmData> {
  const [sqm, firewall, interfaces, devices, milkflint, network] = await Promise.all([
    getConfig('sqm').catch(() => undefined),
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

const priorityStatus = z.object({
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

// Keep only the QoS maps in the shared query cache. A band can override
// the image default, and an installation can have several different maps.
export async function getPriorityMaps(): Promise<string[]> {
  return priorityMapsOf(await getConfig('wireless'));
}

export function priorityMapsOf(wireless: Section[]): string[] {
  const off = new Set(wireless.filter((s) => s['.type'] === 'wifi-device' && bool(s, 'disabled')).map((s) => s['.name']));
  const aps = wireless.filter(
    (s) => s['.type'] === 'wifi-iface' && str(s, 'mode') === 'ap' && !bool(s, 'disabled') && !off.has(str(s, 'device') ?? ''),
  );
  return [...new Set(aps.map((s) => str(s, 'qos_map_set') ?? ''))];
}
