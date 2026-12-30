// Smart Queue's settings as saved: sqm's queues, with what the page shows
// beside them (the firewall's offloading and wan zone, the internet
// connection's device, the network's interfaces, the router's devices,
// milkflint's CAKE options); and what sch_cake's round-trip measurement is
// doing now.
import { z } from 'zod';
import { getDevices, getInterfaces } from '@/lib/api/network';
import { getConfig, missingConfig, emptyIfMissing } from '@/lib/api/uci';
import { internetLink, resolveUplinks } from '@/lib/api/uplinks';
import { call, UbusError, UbusStatus } from '@/lib/ubus';
import { type SqmData, sqmData, type SqmSources } from './model';
import type { RttLive } from './rtt';

/** The router's configs both Smart Queue and Traffic priorities start from. */
export async function sqmSources(): Promise<SqmSources> {
  const [sqm, firewall, interfaces, devices, milkflint, network, mwan3] = await Promise.all([
    getConfig('sqm').catch(missingConfig),
    getConfig('firewall'),
    getInterfaces(),
    getDevices(),
    getConfig('milkflint').catch(missingConfig),
    getConfig('network'),
    getConfig('mwan3').catch(emptyIfMissing),
  ]);
  const primary = internetLink(resolveUplinks(interfaces, { mwan3, network, firewall }))?.iface;
  const wan = primary ?? interfaces.find((i) => i.interface === 'wan');
  return {
    sqm,
    firewall,
    milkflint,
    wanDevice: wan?.l3_device ?? wan?.device,
    wanProto: wan?.proto,
    devices: Object.keys(devices),
    network: { config: network, interfaces },
  };
}

export async function loadSqm(): Promise<SqmData> {
  return sqmData(await sqmSources());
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

const rateSchema = z.object({ shaped: z.number(), min: z.number(), typical: z.number(), max: z.number() }).nullable();
const autorateSchema = z.object({
  lines: z.array(
    z.object({
      device: z.string(),
      state: z.enum(['waiting', 'unsupported', 'measuring', 'idle', 'no_reply']),
      delay_ms: z.number().nullable(),
      download: rateSchema,
      upload: rateSchema,
    }),
  ),
});

/** A varying line as milkflint-autorate has it now; speeds in kbit/s. */
export type AutorateLine = z.output<typeof autorateSchema>['lines'][number];

/** The varying lines; null while no line's speed varies (the daemon isn't running then). */
export async function getAutorate(): Promise<AutorateLine[] | null> {
  try {
    return (await call('milkflint.autorate', 'status', {}, autorateSchema)).lines;
  } catch (e) {
    // no such object: uhttpd says so as "access denied"
    if (e instanceof UbusError && (e.code === UbusStatus.notFound || e.code === UbusStatus.permissionDenied)) return null;
    throw e;
  }
}
