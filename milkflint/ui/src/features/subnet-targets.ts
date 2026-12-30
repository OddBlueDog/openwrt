// When an inside network moves, a forward or route to a former neighbour
// mustn't start sending traffic elsewhere. Keep the rule for editing, off.
import { z } from 'zod';
import { ifaceAddress, inSubnet } from '@/lib/api/network';
import { bool, type Change, type Section, str } from '@/lib/api/uci';
import { fw4Enabled, networkZone } from '@/lib/api/zones';

export const subnetTarget = z.object({ config: z.enum(['network', 'firewall']), section: z.string(), ip: z.string() });
type Target = z.infer<typeof subnetTarget>;

export function subnetTargets(id: string, network: readonly Section[], firewall: readonly Section[]): Target[] {
  const zone = networkZone(firewall, id);
  const targets: Target[] = [];
  for (const s of firewall) {
    const ip = str(s, 'dest_ip');
    if (
      zone !== undefined &&
      ip !== undefined &&
      s['.type'] === 'redirect' &&
      str(s, 'dest') === zone &&
      (str(s, 'target') ?? 'DNAT').toUpperCase() === 'DNAT' &&
      fw4Enabled(s)
    )
      targets.push({ config: 'firewall', section: s['.name'], ip });
  }
  for (const s of network) {
    const ip = str(s, 'gateway');
    if (ip !== undefined && s['.type'] === 'route' && str(s, 'interface') === id && !bool(s, 'disabled'))
      targets.push({ config: 'network', section: s['.name'], ip });
  }
  return targets;
}

interface Address {
  ipaddr: string;
  prefix: string;
  otherIps?: string[] | undefined;
  aliasMask?: string | undefined;
}

export function lostTargets(targets: readonly Target[], before: Address, next: Address): Change[] {
  if (before.ipaddr === next.ipaddr && before.prefix === next.prefix) return [];
  const aliases = (next.otherIps ?? []).map((ip) => ifaceAddress(ip, next.aliasMask ?? next.prefix));
  return targets
    .filter(
      ({ ip }) =>
        ip !== before.ipaddr &&
        inSubnet(ip, before.ipaddr, Number(before.prefix)) &&
        (ip === next.ipaddr ||
          (!inSubnet(ip, next.ipaddr, Number(next.prefix)) &&
            !aliases.some((a) => a !== undefined && inSubnet(ip, a.ip, a.prefix)))),
    )
    .map(({ config, section }) => ({
      op: 'set',
      config,
      section,
      values: config === 'firewall' ? { enabled: '0' } : { disabled: '1' },
    }));
}
