// UPnP's router side: miniupnpd's settings (upnpd.config) and the ports
// devices have open now (milkflint.upnp), named by their DHCP leases: the
// IPv4 mappings, and the IPv6 ports devices opened to themselves (pinholes).
import { z } from 'zod';
import { getLeases } from '@/lib/api/network';
import { type AddressName, loadAddressNames } from '@/lib/api/names';
import { getConfig, type Section } from '@/lib/api/uci';
import { call, exec } from '@/lib/ubus';
import { type UpnpForm, toForm } from './model';

const mappingSchema = z.object({
  proto: z.string(),
  ext_port: z.number(),
  int_addr: z.string(),
  int_port: z.number(),
  remaining: z.number().nullable(),
  description: z.string(),
});

const pinholeSchema = z.object({
  proto: z.string(),
  int_addr: z.string(),
  int_port: z.number(),
  /** null: from anyone */
  rem_addr: z.string().nullable(),
  /** 0: from any port */
  rem_port: z.number(),
  remaining: z.number().nullable(),
  description: z.string(),
});

/**
 * A port a device opened: on the internet address (IPv4, forwarded to the
 * device) or on its own IPv6 address, where the internet port is the
 * device's own.
 */
export type Mapping = z.output<typeof mappingSchema> & {
  family: 'ipv4' | 'ipv6';
  device: string | undefined;
};

export async function getMappings(): Promise<Mapping[]> {
  const [{ mappings, pinholes }, leases] = await Promise.all([
    call(
      'milkflint.upnp',
      'mappings',
      {},
      z.object({ mappings: z.array(mappingSchema), pinholes: z.array(pinholeSchema).default([]) }),
    ),
    getLeases().catch(() => []),
  ]);
  const names = new Map(leases.map((l) => [l.ipaddr, l.hostname]));
  // IPv6 addresses' devices only when there are some to name
  const named6: Map<string, AddressName> =
    pinholes.length === 0 ? new Map<string, AddressName>() : await loadAddressNames().catch(() => new Map<string, AddressName>());
  return [
    ...mappings.map((m) => ({ ...m, family: 'ipv4' as const, device: names.get(m.int_addr) })),
    ...pinholes.map((p) => ({
      proto: p.proto,
      ext_port: p.int_port,
      int_addr: p.int_addr,
      int_port: p.int_port,
      remaining: p.remaining,
      description: p.description,
      family: 'ipv6' as const,
      device: named6.get(p.int_addr)?.name,
    })),
  ];
}

/** The saved settings; null when miniupnpd isn't installed. */
export async function loadUpnp(): Promise<UpnpForm | null> {
  const s = (await getConfig('upnpd').catch((): Section[] => [])).find((x) => x['.name'] === 'config');
  return s === undefined ? null : toForm(s);
}

/** Close every port devices opened, IPv4 and IPv6. */
export function clearMappings(): Promise<void> {
  return exec('milkflint.upnp', 'clear');
}
