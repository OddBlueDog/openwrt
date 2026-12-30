import { tx } from '@/i18n/core';
// A speed limit as its boxes take it, the same for a subnet (Subnets & VLANs,
// Guest Wi-Fi) and a device (All devices): '' for none that way, or Mbit/s to
// a tenth; and a device's limit's queue, by its name. No imports, so any page
// can use it without the others' models.

/** '' (none) or Mbit/s, to a tenth, from 0.5 to 10,000. */
export function speedOk(v: string): boolean {
  return v === '' || (/^\d+(\.\d)?$/.test(v) && Number(v) >= 0.5 && Number(v) <= 10000);
}

/** What a box that isn't one says. */
export const speedErrorText = (): string => tx('api', 'speedLimit.use05To10000Mbit');

/**
 * A device's speed limit's own CAKE (/usr/libexec/milkflint/speed-limits):
 * on an ifb named sld (what it downloads) or slu (what it uploads) and the
 * device's MAC, 12 hex digits. Not the internet's Smart Queue.
 */
export function isDeviceShaper(device: string | undefined): boolean {
  return device !== undefined && /^sl[du][0-9a-f]{12}$/.test(device);
}
