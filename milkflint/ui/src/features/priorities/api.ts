// Traffic priorities' settings as saved, with the Smart Queue settings they go
// with, and what the worker and the Wi-Fi networks' priority maps say now.
import { z } from 'zod';
import { bool, getConfig, list, str, type Section } from '@/lib/api/uci';
import { call } from '@/lib/ubus';
import { isExtraIface } from '../networks';
import { sqmSources } from '../sqm/api';
import { type PriorityData, priorityData } from './model';

export async function loadPriorities(): Promise<PriorityData> {
  return priorityData(await sqmSources());
}

export const priorityStatus = z.object({
  counters_ok: z.boolean().optional(),
  generation: z.string().nullish(),
  classifier_state: z.enum(['active', 'off', 'uncertain']).optional(),
  detector_state: z.enum(['active', 'off', 'unavailable', 'waiting']).optional(),
  dscp_learn: z.boolean().nullish(),
  dscp_restore: z.boolean().nullish(),
  /** what Smart Queue makes of the marks: no queue, sorted by them, or running with other settings */
  queue: z.enum(['off', 'sorted', 'unsorted']).nullish(),
  /**
   * what gives downloads their connection's mark back: Smart Queue, the router on the way to the LAN, or nothing, for
   * good (its kernel can't) or until a next try
   */
  restored: z.enum(['queue', 'router', 'nowhere', 'retrying']).nullish(),
  /** the speed large downloads are judged against, when there's one */
  line_kbit: z.number().nullish(),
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
