import { dateTimeFormat as formatter } from '@/i18n/intl';
import { tx } from '@/i18n/core';
import { z } from 'zod';
import { call } from '@/lib/ubus';

// milkflint.devices seen (rpcd.uc): when the router first and last saw each
// device, from dnsmasq's DHCP and neighbour events. Times are epoch seconds,
// keys are lower-case MACs; `since` is when the record began (null: none yet).
const seenSchema = z.object({
  since: z.number().nullable(),
  devices: z.record(z.string(), z.tuple([z.number(), z.number()])),
});
export type Seen = z.output<typeof seenSchema>;

export function getSeen(): Promise<Seen> {
  return call('milkflint.devices', 'seen', {}, seenSchema);
}

/** A device first seen within this long of the record starting may have been there before it. */
const BEFORE_RECORD = 600;

/** While the record is younger than this, a first-seen date says when the records began. */
const YOUNG_RECORD = 7 * 86_400;

const dateFormat = () => formatter({ day: 'numeric', month: 'short', year: 'numeric' });
const dateTimeFormat = () =>
  formatter({
    day: 'numeric',
    month: 'short',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });

/** The recorder updates at most once per day. A time would imply precision it doesn't have. */
export function lastSeenDay(seen: Seen, mac: string): string | undefined {
  const last = seen.devices[mac.toLowerCase()]?.[1];
  return last === undefined || last <= 0 ? undefined : dateFormat().format(new Date(last * 1000));
}

/** "First seen 3 Nov 2026, 14:05", or "First seen on or before 3 Nov 2026" for a device already there when the record began (either with " (records began 1 Nov 2026)" while the record is under a week old); undefined when it isn't recorded. */
export function firstSeenText(seen: Seen, mac: string): string | undefined {
  const entry = seen.devices[mac.toLowerCase()];
  if (entry === undefined) return undefined;
  const first = new Date(entry[0] * 1000);
  // a record that is only days old can't say when a device really arrived
  const began =
    seen.since !== null && entry[0] - seen.since < YOUNG_RECORD
      ? tx('api', 'seen.recordsBegan', { value: dateFormat().format(new Date(seen.since * 1000)) })
      : '';
  if (seen.since !== null && entry[0] - seen.since < BEFORE_RECORD)
    return tx('api', 'seen.firstSeenOnOrBefore', { value: dateFormat().format(first), began });
  return tx('api', 'seen.firstSeen', { value: dateTimeFormat().format(first), began });
}
