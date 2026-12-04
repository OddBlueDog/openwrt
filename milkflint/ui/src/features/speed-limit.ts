// A speed limit as its boxes take it, the same for a subnet (Subnets & VLANs,
// Guest Wi-Fi) and a device (All devices): '' for none that way, or Mbit/s to
// a tenth. No imports, so either page can use it without the other's model.

/** '' (none) or Mbit/s, to a tenth, from 0.5 to 10,000. */
export function speedOk(v: string): boolean {
  return v === '' || (/^\d+(\.\d)?$/.test(v) && Number(v) >= 0.5 && Number(v) <= 10000);
}

/** What a box that isn't one says. */
export const SPEED_ERROR = 'Use 0.5 to 10,000 Mbit/s, or leave it empty for no limit.';
