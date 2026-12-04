// The devices connected to each guest network now, as the access points
// report them, named from the DHCP leases. The guest networks' settings are
// read with every other subnet's (../vlans/api.ts).
import { getLeases } from '@/lib/api/network';
import { bandOf, getAccessPoints, stationSnr } from '@/lib/api/wireless';
import type { GuestId } from './guest';

export interface Guest {
  mac: string;
  name: string | undefined;
  ip: string | undefined;
  band: string | undefined;
  signal: number | undefined;
  /** Signal-to-noise ratio, dB. */
  snr: number | undefined;
  connected: number | undefined;
}

/** The devices connected to a guest network now, strongest first. */
export async function loadGuests(id: GuestId): Promise<Guest[]> {
  return (await loadAllGuests())[id];
}

/** The devices connected to each guest network now, strongest first: one look at the access points for all of them. */
export async function loadAllGuests(): Promise<Record<GuestId, Guest[]>> {
  const [aps, leases] = await Promise.all([getAccessPoints(), getLeases().catch(() => [])]);
  const byMac = new Map(leases.map((l) => [l.macaddr.toLowerCase(), l]));
  const of = (id: GuestId): Guest[] =>
    aps
      .filter((ap) => ap.networks.includes(id))
      .flatMap((ap) =>
        ap.stations.map((s): Guest => {
          const lease = byMac.get(s.mac.toLowerCase());
          return {
            mac: s.mac.toLowerCase(),
            name: lease?.hostname,
            ip: lease?.ipaddr,
            band: bandOf(ap.info?.frequency),
            signal: s.signal_avg ?? s.signal,
            snr: stationSnr(s, ap.info?.noise),
            connected: s.connected_time,
          };
        }),
      )
      .sort((a, b) => (b.signal ?? -200) - (a.signal ?? -200));
  return { guest: of('guest'), guest2: of('guest2'), guest3: of('guest3') };
}
