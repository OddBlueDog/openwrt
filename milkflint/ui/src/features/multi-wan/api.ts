import { tx } from '@/i18n/core';
import { z } from 'zod';
import { getBuiltinPorts } from '@/lib/api/network';
import { getConfig, applyVerified, whenReachable, firewallError, missingConfig, emptyIfMissing } from '@/lib/api/uci';
import { call, type CallOptions, getSessionId, requireSession } from '@/lib/ubus';
import { getServices } from '../startup/api';
import { changes, targets, type Plan, type Config } from './model';

const tracking = z.object({
  status: z.string(),
  up: z.boolean(),
  running: z.boolean(),
  tracking: z.string(),
  online: z.number().nullish(),
  track_ip: z.array(
    z.object({ ip: z.string(), status: z.string(), latency: z.number().nullish(), packetloss: z.number().nullish() }),
  ),
});
const distribution = z.record(z.string(), z.array(z.object({ interface: z.string(), percent: z.number() })));
export type Health = z.infer<typeof tracking>;

/** Lightweight per-interface mwan3 health (used by the uplink resolver and pages). */
export async function readInterfaceHealth(options: CallOptions = {}): Promise<Record<string, Health>> {
  const res = await call(
    'mwan3',
    'status',
    { section: 'interfaces' },
    z.object({ interfaces: z.record(z.string(), tracking) }),
    options,
  );
  return res.interfaces;
}

export async function readHealth(options: CallOptions = {}): Promise<{
  interfaces: Record<string, Health>;
  installed: Record<string, number>;
  policies: Record<'ipv4' | 'ipv6', z.infer<typeof distribution>>;
}> {
  const [interfaces, policies] = await Promise.all([
    readInterfaceHealth(options),
    call(
      'mwan3',
      'status',
      { section: 'policies' },
      z.object({ installed: z.record(z.string(), z.number()), policies: z.object({ ipv4: distribution, ipv6: distribution }) }),
      options,
    ),
  ]);
  return { interfaces, ...policies };
}
// A disconnected modem has a paused tracker. An absent tracker or a
// missing firewall hook can still echo all targets from UCI.
export function activated(plan: Plan, health: Pick<Awaited<ReturnType<typeof readHealth>>, 'interfaces' | 'installed'>): boolean {
  return plan.links.every((l) => {
    const h = health.interfaces[l.name];
    const count = 1 + plan.rules.filter((r) => r.family === l.family).length;
    return (
      h !== undefined &&
      (h.running || (!h.up && h.tracking === 'paused')) &&
      h.track_ip.map((t) => t.ip).join(' ') === targets(l).join(' ') &&
      health.installed[l.family] === count
    );
  });
}

export async function loadConfig(): Promise<Config | null> {
  const mwan3 = await getConfig('mwan3').catch(missingConfig);
  if (mwan3 === undefined || mwan3.length === 0) return null;
  const [network, firewall, ports, ddns] = await Promise.all([
    getConfig('network'),
    getConfig('firewall'),
    getBuiltinPorts().catch(() => []),
    // Removing a modem port also updates the services pinned to it.
    getConfig('ddns').catch(emptyIfMissing),
  ]);
  return { mwan3, network, firewall, ports, ddns };
}
const wait = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
export async function applyPlan(plan: Plan, before: Config, session = getSessionId()): Promise<void> {
  requireSession(session);
  const current = await loadConfig();
  if (!current || JSON.stringify(current) !== JSON.stringify(before))
    throw new Error(tx('multi-wan', 'api.networkSettingsChangedReloadThisPageBefore'));
  const ops = changes(plan, current);
  if (ops.length === 0) return;
  await applyVerified(
    ops,
    async (until) => {
      if (ops.some((c) => c.config === 'firewall')) {
        const fault = await firewallError(until);
        if (fault !== undefined) throw new Error(fault);
      }
      // Give netifd time to move the port before confirming reachability.
      for (let i = 0; i < 12; i++) {
        await wait(i === 0 ? 4500 : 1000);
        requireSession(session);
        const svc = (await whenReachable(getServices, until)).find((s) => s.name === 'mwan3');
        if (svc?.enabled !== plan.enabled || (svc.running === true) !== plan.enabled) continue;
        if (plan.enabled && !activated(plan, await whenReachable(readHealth, until))) continue;
        return;
      }
      throw new Error(tx('multi-wan', 'api.multiWANDidNotReachTheRequested'));
    },
    session,
  );
}
