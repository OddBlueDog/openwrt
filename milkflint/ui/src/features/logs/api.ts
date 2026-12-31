import { z } from 'zod';
import type { LogSettings } from './model';
import { call } from '@/lib/ubus';
import { bool, type Change, getConfig, type Section, str } from '@/lib/api/uci';

export type LogKind = 'system' | 'kernel' | 'wifi' | 'radar' | 'debug' | 'dns' | 'banip' | 'crash';

const readSchema = z.object({
  lines: z.array(z.string()),
  /** fewer lines than asked for: only the newest that fit in one reply (absent from older routers) */
  truncated: z.boolean().optional(),
});
export type LogLines = z.output<typeof readSchema>;

/**
 * The last `lines` lines of the system log, the kernel log, the Wi-Fi log,
 * the radar log, the debug log, the DNS log, or the kernel's crash reports and the memory
 * errors KFENCE caught. With the logs
 * kept across reboots, the system and kernel logs come from the router's
 * saved copy once there is one, which goes back past the last restart. `hideBanip` leaves
 * banIP's lines out of those two before the last ones are taken.
 */
export function readLog(kind: LogKind, lines: number, hideBanip = false): Promise<LogLines> {
  return call('milkflint.logs', 'read', { kind, lines, ...(hideBanip ? { hide_banip: true } : {}) }, readSchema);
}

const statusSchema = z.object({
  persist: z.boolean(),
  wifi: z.boolean(),
  /** what the Wi-Fi log adds to its device lines (absent from older routers) */
  channel: z.boolean().optional(),
  mu: z.boolean().optional(),
  rrm: z.boolean().optional(),
  net: z.boolean().optional(),
  /** the radar log (absent from older routers) */
  radar: z.boolean().optional(),
  /** the debug log's counters and snapshots (absent from older routers) */
  counters: z.boolean().optional(),
  snapshot: z.boolean().optional(),
  /** the DNS log (absent from older routers) */
  dns: z.boolean().optional(),
  /** banIP's lines may be in the system and kernel logs (absent from older routers) */
  banip: z.boolean().optional(),
  /** the memory error checker (KFENCE) is turned on (absent from older routers) */
  kfence: z.boolean().optional(),
  /** KFENCE is watching allocations now; null when the kernel has none (absent from older routers) */
  kfence_active: z.boolean().nullish(),
  /** the log keeper is running */
  recording: z.boolean(),
  /** where the logs are written */
  dir: z.string(),
  /** the saved system log's size, both halves; null when there's none, and the system and kernel logs are the live ones */
  system_bytes: z.number().nullable(),
  wifi_bytes: z.number().nullable(),
  radar_bytes: z.number().nullish(),
  debug_bytes: z.number().nullish(),
  dns_bytes: z.number().nullish(),
  /** the kernel's crash reports kept since the last restart (pstore) */
  crash_reports: z.number().optional(),
  /** memory errors KFENCE reported in the kernel log, which ran on, while it was on (absent from older routers) */
  memory_reports: z.number().optional(),
});
export type LogStatus = z.output<typeof statusSchema>;

export function getLogStatus(): Promise<LogStatus> {
  return call('milkflint.logs', 'status', {}, statusSchema);
}

export type { LogSettings } from './model';

/** nlbwmon's database folder when its config doesn't say (OpenWrt's, in RAM). */
export const NLBWMON_RAM = '/var/lib/nlbwmon';
/** Where the Logs page keeps it on the router's storage. */
export const NLBWMON_KEPT = '/etc/nlbwmon';

/** Whether a folder is on the router's storage: anywhere but /tmp and /var, which are in RAM. */
export function onStorage(dir: string): boolean {
  return dir !== '' && !/^\/(tmp|var)(\/|$)/.test(dir);
}

export async function getLogSettings(): Promise<LogSettings> {
  const [milkflint, dhcp, nlbwmon] = await Promise.all([
    getConfig('milkflint'),
    getConfig('dhcp'),
    getConfig('nlbwmon').catch((): Section[] => []),
  ]);
  const s = milkflint.find((x) => x['.name'] === 'logs');
  const n = nlbwmon.find((x) => x['.type'] === 'nlbwmon');
  return {
    persist: bool(s, 'persist', false),
    // not there in a logs section from before them (a backup from then, restored): kept, as they always were
    keepNetquality: bool(s, 'persist_netquality', s !== undefined),
    keepUsage: onStorage(str(n, 'database_directory') ?? NLBWMON_RAM),
    keepSeen: bool(s, 'persist_seen', s !== undefined),
    size: str(s, 'size') ?? '3',
    wifi: bool(s, 'wifi', true),
    interval: str(s, 'wifi_interval') ?? '10',
    channel: bool(s, 'wifi_channel', true),
    mu: bool(s, 'wifi_mu', true),
    rrm: bool(s, 'wifi_rrm', true),
    net: bool(s, 'wifi_net', true),
    radar: bool(s, 'radar', true),
    counters: bool(s, 'debug_counters', false),
    snapshot: bool(s, 'debug_snapshot', false),
    dns: bool(s, 'dns', false),
    kfence: bool(s, 'kfence', false),
    dnsmasq: dhcp.find((x) => x['.type'] === 'dnsmasq')?.['.name'],
    nlbwmon: n?.['.name'],
  };
}

/**
 * The settings as uci changes; dnsmasq's logqueries only when the DNS log is turned on or off (it restarts dnsmasq),
 * nlbwmon's database folder only when Data usage's switch changes (nlbwmon restarts, and its counts move across).
 */
export function logSettingsChanges(f: LogSettings, before: LogSettings): Change[] {
  const dnsmasq: Change[] =
    f.dns === before.dns || f.dnsmasq === undefined
      ? []
      : [
          f.dns
            ? { op: 'set', config: 'dhcp', section: f.dnsmasq, values: { logqueries: '1' } }
            : { op: 'unset', config: 'dhcp', section: f.dnsmasq, options: ['logqueries'] },
        ];
  const nlbwmon: Change[] =
    f.keepUsage === before.keepUsage || f.nlbwmon === undefined
      ? []
      : [
          {
            op: 'set',
            config: 'nlbwmon',
            section: f.nlbwmon,
            values: { database_directory: f.keepUsage ? NLBWMON_KEPT : NLBWMON_RAM },
          },
        ];
  return [
    {
      op: 'set',
      config: 'milkflint',
      section: 'logs',
      values: {
        persist: f.persist ? '1' : '0',
        persist_netquality: f.keepNetquality ? '1' : '0',
        persist_seen: f.keepSeen ? '1' : '0',
        size: f.size,
        wifi: f.wifi ? '1' : '0',
        wifi_interval: f.interval,
        wifi_channel: f.channel ? '1' : '0',
        wifi_mu: f.mu ? '1' : '0',
        wifi_rrm: f.rrm ? '1' : '0',
        wifi_net: f.net ? '1' : '0',
        radar: f.radar ? '1' : '0',
        debug_counters: f.counters ? '1' : '0',
        debug_snapshot: f.snapshot ? '1' : '0',
        dns: f.dns ? '1' : '0',
        kfence: f.kfence ? '1' : '0',
      },
    },
    ...dnsmasq,
    ...nlbwmon,
  ];
}
