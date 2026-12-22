import { z } from 'zod';
import { getBuiltinPorts } from '@/lib/api/network';
import { getConfig, applyWithRollback, confirm, rollback, stage, firewallError, revertAll } from '@/lib/api/uci';
import { call, UbusError, UbusStatus } from '@/lib/ubus';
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
export async function readHealth(): Promise<{
  interfaces: Record<string, Health>;
  installed: Record<string, number>;
  policies: Record<'ipv4' | 'ipv6', z.infer<typeof distribution>>;
}> {
  const [links, policies] = await Promise.all([
    call('mwan3', 'status', { section: 'interfaces' }, z.object({ interfaces: z.record(z.string(), tracking) })),
    call(
      'mwan3',
      'status',
      { section: 'policies' },
      z.object({ installed: z.record(z.string(), z.number()), policies: z.object({ ipv4: distribution, ipv6: distribution }) }),
    ),
  ]);
  return { ...links, ...policies };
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
  const mwan3 = await getConfig('mwan3').catch((e: unknown) => {
    if (e instanceof UbusError && e.code === UbusStatus.notFound) return null;
    throw e;
  });
  if (mwan3 === null || mwan3.length === 0) return null;
  const [network, firewall, ports] = await Promise.all([
    getConfig('network'),
    getConfig('firewall'),
    getBuiltinPorts().catch(() => []),
  ]);
  return { mwan3, network, firewall, ports };
}
const wait = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
export async function applyPlan(plan: Plan, before: Config): Promise<void> {
  const current = await loadConfig();
  if (!current || JSON.stringify(current) !== JSON.stringify(before))
    throw new Error('Network settings changed. Reload this page before saving.');
  const ops = changes(plan, current);
  if (ops.length === 0) return;
  const configs = [...new Set(ops.map((c) => c.config))];
  let armed = false;
  try {
    await stage(ops);
    armed = await applyWithRollback(60);
    if (!armed) return;
    // Give netifd time to move the port before confirming reachability.
    if (configs.includes('firewall')) {
      const fault = await firewallError();
      if (fault !== undefined) throw new Error(fault);
    }
    for (let i = 0; i < 12; i++) {
      await wait(i === 0 ? 4500 : 1000);
      const svc = (await getServices()).find((s) => s.name === 'mwan3');
      if (svc?.enabled !== plan.enabled || (svc.running === true) !== plan.enabled) continue;
      if (plan.enabled && !activated(plan, await readHealth())) continue;
      await confirm();
      return;
    }
    throw new Error('Multi-WAN did not reach the requested state. Check Startup and the system log.');
  } catch (e) {
    if (armed) await rollback().catch(() => undefined);
    await revertAll(configs).catch(() => undefined);
    throw e;
  }
}
