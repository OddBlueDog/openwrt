// What's on the router's USB port and what's asked of it: milkflint.usbinternet
// (rust/crates/milkflint-system/src/usb_internet).
import { z } from 'zod';
import { wanZone } from '../multi-wan/sections';
import { getConfig, type Section } from '@/lib/api/uci';
import { call, UbusError, UbusStatus } from '@/lib/ubus';

const modemSchema = z.object({
  sim: z.enum(['ready', 'pin', 'puk', 'missing', 'unknown']),
  /** PIN tries the SIM has left, while it asks for one and says */
  tries: z.number().nullable(),
  /** the saved PIN: none, kept, refused, kept but only one try left, or LuCI's own on the interface */
  pin: z.enum(['unset', 'saved', 'refused', 'lasttry', 'luci']),
  /** it couldn't be asked just now */
  busy: z.boolean(),
  carrier: z.string().nullable(),
  network: z.enum(['2G', '3G', '4G', '5G']).nullable(),
  band: z.number().nullable(),
  /** null: the modem didn’t say */
  roaming: z.boolean().nullable(),
  rsrp: z.number().nullable(),
  rsrq: z.number().nullable(),
  sinr: z.number().nullable(),
});

const statusSchema = z.object({
  kind: z.enum(['none', 'qmi', 'mbim', 'phone', 'iphone']),
  name: z.string(),
  /** a modem's control device, a phone's network device */
  device: z.string(),
  /** other devices share the USB port, so it's on a hub */
  shared: z.boolean(),
  modem: modemSchema.nullable(),
});

export type ModemStatus = z.output<typeof modemSchema>;
export type UsbStatus = z.output<typeof statusSchema>;

/** What's on the USB port now; null on a router that can't say. */
export async function getUsbStatus(): Promise<UsbStatus | null> {
  try {
    return await call('milkflint.usbinternet', 'status', {}, statusSchema);
  } catch (e) {
    // no such object: uhttpd says so as "access denied"
    if (e instanceof UbusError && (e.code === UbusStatus.notFound || e.code === UbusStatus.permissionDenied)) return null;
    throw e;
  }
}

/**
 * Puts the saved settings on a modem and connects: after a save, with a PIN
 * that was typed, or to confirm a SIM's last try. The PIN goes to the router
 * and nowhere else; it's never read back.
 */
export function connectModem(args: { pin?: string; confirm?: boolean }): Promise<UsbStatus> {
  return call('milkflint.usbinternet', 'connect', args, statusSchema);
}

const family = z.record(z.string(), z.array(z.object({ interface: z.string(), percent: z.number() })));
const policies = z.object({
  policies: z.object({ ipv4: family.optional(), ipv6: family.optional() }),
});

/** The interfaces Multi-WAN sends new connections over now. */
export async function getCarrying(): Promise<string[]> {
  const r = await call('mwan3', 'status', { section: 'policies' }, policies);
  const { ipv4, ipv6 } = r.policies;
  return [...(ipv4?.['mf_ipv4'] ?? []), ...(ipv6?.['mf_ipv6'] ?? [])].filter((m) => m.percent > 0).map((m) => m.interface);
}

export interface UsbConfig {
  network: Section[];
  /** the firewall zone wan is in, to put another connection in it */
  zone: Section | undefined;
}

export async function loadUsbConfig(): Promise<UsbConfig> {
  const [network, firewall] = await Promise.all([getConfig('network'), getConfig('firewall')]);
  return { network, zone: wanZone(firewall) };
}
