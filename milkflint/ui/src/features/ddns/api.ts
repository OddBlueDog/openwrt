// Dynamic DNS router side: /etc/config/ddns sections via UCI, live runtime
// status and log from milkflint.ddns, and the current WAN addresses.
import { z } from 'zod';
import { getInterfaces } from '@/lib/api/network';
import { getConfig, type Section } from '@/lib/api/uci';
import { call } from '@/lib/ubus';
import { type DdnsEntry, type DdnsStatus, entriesFrom, type WanSummary, wanSummary } from './model';

const runtimeSchema = z.object({
  running: z.boolean(),
  registered_ip: z.string().nullable(),
  last_update: z.number().nullable(),
  last_error: z.string().nullable(),
});

const statusSchema = z.object({
  installed: z.boolean(),
  now: z.number(),
  running: z.boolean(),
  services: z.record(z.string(), runtimeSchema),
  available_services: z.array(z.string()),
});

const syncSchema = z.object({
  installed: z.boolean(),
  enabled_count: z.number(),
  active: z.boolean(),
});

const updateSchema = z.object({
  ok: z.boolean(),
  error: z.string().optional(),
});

const logSchema = z.object({
  lines: z.array(z.string()),
});

export interface DdnsData {
  installed: boolean;
  entries: DdnsEntry[];
  sections: Section[];
  availableServices: string[];
  wan: WanSummary;
  status: DdnsStatus | null;
}

export function getDdnsStatus(): Promise<DdnsStatus> {
  return call('milkflint.ddns', 'status', {}, statusSchema);
}

export async function loadDdns(): Promise<DdnsData> {
  const [sections, status, interfaces] = await Promise.all([
    getConfig('ddns').catch((): Section[] => []),
    getDdnsStatus().catch((): DdnsStatus | null => null),
    getInterfaces().catch(() => []),
  ]);
  const installed = status?.installed ?? sections.length > 0;
  return {
    installed,
    entries: entriesFrom(sections),
    sections,
    availableServices: status === null ? [] : [...status.available_services],
    wan: wanSummary(interfaces),
    status,
  };
}

/** Enable/restart /etc/init.d/ddns when any service is on, or stop/disable it when none are. */
export async function syncDdns(): Promise<z.output<typeof syncSchema>> {
  return call('milkflint.ddns', 'sync', {}, syncSchema);
}

/** Trigger an immediate update for one DDNS service section. */
export async function updateDdns(section: string): Promise<void> {
  const res = await call('milkflint.ddns', 'update', { section }, updateSchema);
  if (!res.ok) throw new Error(res.error ?? 'Could not trigger update.');
}

/** Recent log lines for one DDNS service section. */
export async function getDdnsLog(section: string): Promise<string[]> {
  const res = await call('milkflint.ddns', 'log', { section }, logSchema);
  return res.lines;
}
