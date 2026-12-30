// A UPS's router side: milkflint.ups, which its monitor serves only on a
// router with a UPS (rust/crates/milkflint-system/src/ups), and its settings
// in milkflint.ups.
import { z } from 'zod';
import { getConfig, type Section } from '@/lib/api/uci';
import { call, UbusError, UbusStatus } from '@/lib/ubus';

const statusSchema = z.object({
  source: z.enum(['usb', 'apcupsd', 'nut']),
  link: z.enum(['connected', 'lost', 'unsupported']),
  name: z.string(),
  serial: z.string(),
  power: z.enum(['mains', 'battery', 'low']),
  since: z.number(),
  charging: z.boolean().nullable(),
  replace: z.boolean(),
  overload: z.boolean(),
  charge: z.number().nullable(),
  runtime: z.number().nullable(),
  load: z.number().nullable(),
  watts: z.number().nullable(),
  input_volts: z.number().nullable(),
  battery_volts: z.number().nullable(),
  drives_unmounted: z.boolean(),
});

export type UpsStatus = z.output<typeof statusSchema>;

/** The UPS as it was last seen; null on a router that hasn't seen one (its monitor isn't running then). */
export async function getUps(): Promise<UpsStatus | null> {
  try {
    const status = await call('milkflint.ups', 'status', {}, statusSchema);
    return status.link === 'lost' && status.name === '' ? null : status;
  } catch (e) {
    // no such object: uhttpd says so as "access denied"
    if (e instanceof UbusError && (e.code === UbusStatus.notFound || e.code === UbusStatus.permissionDenied)) return null;
    throw e;
  }
}

const readingsSchema = z.object({
  readings: z.array(z.object({ usage: z.string(), report: z.number(), value: z.number() })),
});

export type RawReading = z.output<typeof readingsSchema>['readings'][number];

/** The numbers as the UPS sends them. */
export async function getReadings(): Promise<RawReading[]> {
  return (await call('milkflint.ups', 'readings', {}, readingsSchema)).readings;
}

export function loadSections(): Promise<Section[]> {
  return getConfig('milkflint');
}
