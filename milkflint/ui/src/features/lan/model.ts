import { tx } from '@/i18n/core';
// The LAN page's settings: the router's own address and network size, and
// the DHCP server's pool (first address, how many, lease time), with the UCI
// changes that make them. Plain functions, so ui/tests can run them.
import { z } from 'zod';
import { intToIp, ipToInt, type NamedRange, netmaskOf, overlaps } from '@/lib/api/network';
import type { Change } from '@/lib/api/uci';
import { ipv4, isIpv4, isPrivateIpv4 } from '@/lib/schemas';
import { OVPN, ovpnPushRoute } from '../remote-access/sections';
import { lostTargets, subnetTarget } from '../subnet-targets';

export { prefixes } from '../mode/model';

export const leaseTimes = [
  {
    value: '30m',
    get label(): string {
      return tx('lan', 'model.30Minutes');
    },
  },
  {
    value: '1h',
    get label(): string {
      return tx('lan', 'leaseTime.oneHour');
    },
  },
  {
    value: '6h',
    get label(): string {
      return tx('lan', 'model.6Hours');
    },
  },
  {
    value: '12h',
    get label(): string {
      return tx('lan', 'leaseTime.twelveHours');
    },
  },
  {
    value: '24h',
    get label(): string {
      return tx('lan', 'leaseTime.oneDay');
    },
  },
  {
    value: '7d',
    get label(): string {
      return tx('lan', 'leaseTime.oneWeek');
    },
  },
] as const;

/**
 * The form: the router's address and network size, and the DHCP pool. The
 * address must be a private one that's neither the network's nor its
 * broadcast address, and the pool has to fit in the network.
 */
export const lanFormSchema = z
  .object({
    ipaddr: ipv4(() => tx('lan', 'error.ipaddr.invalid')),
    prefix: z.string(),
    dhcp: z.boolean(),
    relay: z.boolean().optional(),
    target: z.string().optional(),
    customRelay: z.boolean().optional(),
    automatic: z.boolean().optional(),
    gateway: z.string().optional(),
    pool: z.string().optional(),
    dhcpOptions: z.array(z.string()).optional(),
    addedOptions: z.array(z.string()).optional(),
    apServer: z.boolean().optional(),
    otherIps: z.array(z.string()).optional(),
    aliasMask: z.string().optional(),
    v4: z.string().optional(),
    start: z.string(),
    limit: z.string(),
    leasetime: z.string(),
    /** network.lan.ipaddr holds address/prefix (no netmask option) */
    cidrStyle: z.boolean(),
    /** openvpn.ovpn_in push list when OpenVPN Remote access is configured, kept in sync when the LAN subnet moves */
    ovpnPush: z.array(z.string()).optional(),
    targets: z.array(subnetTarget).optional(),
  })
  .superRefine((f, ctx) => {
    const size = 2 ** (32 - Number(f.prefix));
    if (!Number.isInteger(Number(f.prefix)) || Number(f.prefix) < 8 || Number(f.prefix) > 30)
      ctx.addIssue({ code: 'custom', path: ['prefix'], message: tx('lan', 'model.chooseANetworkSizeFrom8To') });
    if (f.dhcp && f.relay === true)
      ctx.addIssue({
        code: 'custom',
        path: ['dhcp'],
        message: tx('lan', 'model.turnOffTheRelayInLANDHCP'),
      });
    if (f.relay ?? false) {
      const target = f.target ?? '';
      const first = Number(target.split('.')[0]);
      const dest = ipToInt(target);
      const own = ipToInt(f.ipaddr);
      const invalidHost =
        dest !== undefined &&
        own !== undefined &&
        Math.floor(dest / size) === Math.floor(own / size) &&
        (dest % size === 0 || dest % size === size - 1);
      if (
        !isIpv4(target) ||
        target === f.ipaddr ||
        (f.otherIps ?? []).some((ip) => ip.split('/')[0] === target) ||
        first === 0 ||
        first === 127 ||
        first >= 224 ||
        invalidHost
      )
        ctx.addIssue({ code: 'custom', path: ['target'], message: tx('lan', 'model.enterTheIPv4AddressOfADifferent') });
    }
    const ip = ipToInt(f.ipaddr);
    if (ip !== undefined) {
      const host = ip % size;
      if (!isPrivateIpv4(ip) && (f.gateway ?? '') === '')
        ctx.addIssue({ code: 'custom', path: ['ipaddr'], message: tx('lan', 'error.ipaddr.notPrivate') });
      else if (host === 0 || host === size - 1)
        ctx.addIssue({
          code: 'custom',
          path: ['ipaddr'],
          message: tx('lan', 'error.ipaddr.reserved'),
        });
    }
    if (!f.dhcp) return;
    const start = Number(f.start);
    const limit = Number(f.limit);
    const gateway = ipToInt(f.gateway ?? '');
    if (
      gateway !== undefined &&
      ip !== undefined &&
      gateway >= ip - (ip % size) + start &&
      gateway < ip - (ip % size) + start + limit
    )
      ctx.addIssue({ code: 'custom', path: ['limit'], message: tx('lan', 'model.leaveTheMainRoutersAddressOutsideThe') });
    if (!/^\d+$/.test(f.start) || !Number.isInteger(start) || start < 1 || start >= size - 1)
      ctx.addIssue({ code: 'custom', path: ['start'], message: tx('lan', 'model.use1To', { value: String(size - 2) }) });
    if (!/^\d+$/.test(f.limit) || !Number.isInteger(limit) || limit < 1 || start + limit > size - 1)
      ctx.addIssue({ code: 'custom', path: ['limit'], message: tx('lan', 'error.limit.pastEnd') });
  });

export type LanForm = z.infer<typeof lanFormSchema>;

/**
 * The form's checks, and a new address or size kept clear of `taken`, every
 * other network's range (a guest network's, a subnet's, the internet
 * side's): two networks on one range and devices on one can't be reached.
 * An address already set is left alone, so it never blocks a DHCP change.
 */
export function lanSchema(saved: LanForm, taken: readonly NamedRange[]): z.ZodType<LanForm, LanForm> {
  return lanFormSchema.superRefine((f, ctx) => {
    const ip = ipToInt(f.ipaddr);
    if (ip === undefined || !moves(f, saved)) return;
    const clash = taken.find((u) => overlaps(ip, Number(f.prefix), u.ip, u.prefix));
    if (clash !== undefined)
      ctx.addIssue({
        code: 'custom',
        path: ['ipaddr'],
        message: tx('lan', 'model.usesThatRangePickAnother', { name: clash.name }),
      });
  });
}

export { netmaskOf };

/** How many addresses a network of this prefix has for devices and the router. */
export function hostCount(prefix: number): number {
  return 2 ** (32 - prefix) - 2;
}

/** First and last address the DHCP server hands out. */
export function range(f: LanForm): { first: string; last: string } | undefined {
  const ip = ipToInt(f.ipaddr);
  const start = Number(f.start);
  const limit = Number(f.limit);
  if (ip === undefined || !Number.isInteger(start) || !Number.isInteger(limit)) return undefined;
  const size = 2 ** (32 - Number(f.prefix));
  const base = Math.floor(ip / size) * size;
  return { first: intToIp(base + start), last: intToIp(base + start + limit - 1) };
}

/** A lease time as words: the list's label, or what OpenWrt has ("2h") when it's another. */
export function leaseLabel(value: string): string {
  return leaseTimes.find((t) => t.value === value)?.label ?? value;
}

export function toChanges(f: LanForm, before: LanForm): Change[] {
  const changes: Change[] = [];
  if (before.customRelay === true) throw new Error(tx('lan', 'model.editThisRelayInLuCIToKeep'));
  if (f.ipaddr !== before.ipaddr || f.prefix !== before.prefix) {
    changes.push(...lostTargets(before.targets ?? [], before, f));
    changes.push(
      f.cidrStyle
        ? {
            op: 'set',
            config: 'network',
            section: 'lan',
            values: {
              ipaddr:
                f.otherIps && f.otherIps.length > 0 ? [`${f.ipaddr}/${f.prefix}`, ...f.otherIps] : `${f.ipaddr}/${f.prefix}`,
            },
          }
        : {
            op: 'set',
            config: 'network',
            section: 'lan',
            values: {
              ipaddr: f.otherIps && f.otherIps.length > 0 ? [f.ipaddr, ...f.otherIps] : f.ipaddr,
              netmask: netmaskOf(Number(f.prefix)),
            },
          },
    );
    if (before.ovpnPush !== undefined) {
      const oldRoute = ovpnPushRoute(before.ipaddr, Number(before.prefix));
      const newRoute = ovpnPushRoute(f.ipaddr, Number(f.prefix));
      if (oldRoute !== undefined && newRoute !== undefined && oldRoute !== newRoute && before.ovpnPush.includes(oldRoute)) {
        changes.push({
          op: 'set',
          config: 'openvpn',
          section: OVPN,
          values: { push: before.ovpnPush.map((p) => (p === oldRoute ? newRoute : p)) },
        });
      }
    }
  }
  const pool = before.pool ?? 'lan';
  const values: Record<string, string | string[]> = {
    ignore: f.dhcp || (f.relay ?? false) ? '0' : '1',
    start: f.start,
    limit: f.limit,
    leasetime: f.leasetime,
  };
  // ignore=1 would also suppress relayed packets. Only suppress the local range.
  if ((f.relay ?? false) || (before.relay ?? false) || before.v4 === 'disabled')
    values['dhcpv4'] = f.dhcp ? 'server' : 'disabled';
  // Only remove defaults that we added. A router/DNS option set in
  // LuCI, including one changed while DHCP was running, belongs to it.
  const options = before.dhcpOptions ?? [];
  if (f.dhcp && f.gateway !== undefined && f.gateway !== '' && !before.dhcp) {
    const add = [];
    if (!options.some((o) => /^(3|option:router)(,|$)/.test(o))) add.push('3,' + f.gateway);
    if (!options.some((o) => /^(6|option:dns-server)(,|$)/.test(o))) add.push('6,' + f.gateway);
    if (add.length > 0) {
      values['dhcp_option'] = [...options, ...add];
      values['mf_ap_options'] = add;
    }
    values['mf_ap_server'] = '1';
  }
  if (!f.dhcp && before.apServer === true) {
    const unset = ['mf_ap_server'];
    const added = before.addedOptions ?? [];
    if (added.length > 0) {
      unset.push('mf_ap_options');
      const kept = options.filter((o) => !added.includes(o));
      if (kept.length > 0) values['dhcp_option'] = kept;
      else if (options.length > 0) unset.push('dhcp_option');
    }
    changes.push({ op: 'unset', config: 'dhcp', section: pool, options: unset });
  }
  changes.push(
    pool.length > 0
      ? { op: 'set', config: 'dhcp', section: pool, values }
      : { op: 'add', config: 'dhcp', type: 'dhcp', name: 'lan', values: { interface: 'lan', ...values } },
  );
  const section = 'mf_lan_relay';
  if (f.relay ?? false) {
    const relay = { local_addr: f.ipaddr, server_addr: f.target ?? '' };
    changes.push(
      (before.relay ?? false)
        ? { op: 'set', config: 'dhcp', section, values: relay }
        : { op: 'add', config: 'dhcp', type: 'relay', name: section, values: relay },
    );
  } else if (before.relay ?? false) changes.push({ op: 'delete', config: 'dhcp', section });
  return changes;
}

/** Whether saving moves the router to another address (or network size): this page then loses it. */
export function moves(f: LanForm, before: LanForm): boolean {
  return f.ipaddr !== before.ipaddr || f.prefix !== before.prefix;
}

/** What's under More settings, as one line: the network size and, with DHCP on, the pool and lease time. */
export function moreSummary(f: LanForm): string {
  const size = tx('lan', 'model.networkSize', { prefix: f.prefix });
  if (!f.dhcp) return size;
  const r = range(f);
  return tx('lan', 'model.addressesLease', {
    size,
    limit: f.limit,
    value: r === undefined ? '' : tx('lan', 'pool.from', { first: r.first }),
    value2: leaseLabel(f.leasetime),
  });
}
