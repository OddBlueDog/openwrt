// Wi-Fi roaming router side: /etc/config/wireless, /etc/config/usteer,
// /etc/config/milkflint, and live status/sync from milkflint.roaming.
import { z } from 'zod';
import { getConfig, type Section } from '@/lib/api/uci';
import { call } from '@/lib/ubus';
import { type ApIface, listApIfaces, type RoamingForm, type RoamingStatus, toForm } from './model';

const neighborSchema = z.object({
  node: z.string(),
  bssid: z.string().nullable(),
  ssid: z.string().nullable(),
  freq: z.number().nullable(),
  n_assoc: z.number().nullable(),
  load: z.number().nullable(),
  noise: z.number().nullable(),
});

const statusSchema = z.object({
  wpad_full: z.boolean().nullable(),
  usteer_installed: z.boolean(),
  usteer_running: z.boolean(),
  ft_ifaces: z.array(z.string()),
  local_nodes: z.number(),
  neighbors: z.array(neighborSchema),
});

const syncSchema = z.object({
  synced: z.boolean(),
  usteer_enabled: z.boolean(),
});

export interface RoamingData {
  form: RoamingForm;
  aps: ApIface[];
  wireless: Section[];
  usteer: Section[];
  milkflint: Section[];
  status: RoamingStatus | null;
}

export function getRoamingStatus(): Promise<RoamingStatus> {
  return call('milkflint.roaming', 'status', {}, statusSchema);
}

export async function loadRoaming(): Promise<RoamingData> {
  const [wireless, usteer, milkflint, status] = await Promise.all([
    getConfig('wireless'),
    getConfig('usteer').catch((): Section[] => []),
    getConfig('milkflint').catch((): Section[] => []),
    getRoamingStatus().catch((): RoamingStatus | null => null),
  ]);
  return {
    form: toForm(wireless, usteer, milkflint),
    aps: listApIfaces(wireless),
    wireless,
    usteer,
    milkflint,
    status,
  };
}

/** Reload hostapd and start/stop usteer to match saved UCI settings. */
export function syncRoaming(): Promise<z.output<typeof syncSchema>> {
  return call('milkflint.roaming', 'sync', {}, syncSchema);
}
