// The devices connected to each guest network (and each other subnet with
// Wi-Fi of its own) now, as the access points report them, named from the
// DHCP leases. Their settings are read with every other subnet's
// (../vlans/api.ts).
import { getLeases } from '@/lib/api/network';
import { bandOf, getAccessPoints, stationSnr } from '@/lib/api/wireless';
import { EXTRA_IDS, type ExtraId } from '../networks';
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

/** The devices connected to each guest network and subnet now, strongest first: one look at the access points for all of them. */
export async function loadAllGuests(): Promise<Record<ExtraId, Guest[]>> {
  const [aps, leases] = await Promise.all([getAccessPoints(), getLeases().catch(() => [])]);
  const byMac = new Map(leases.map((l) => [l.macaddr.toLowerCase(), l]));
  const of = (id: ExtraId): Guest[] =>
    aps
      .flatMap((ap) =>
        // on a VLAN of an extra password, the VLAN's network; else the access point's
        ap.stations
          .filter((s) => (s.network === undefined ? ap.networks.includes(id) : s.network === id))
          .map((s): Guest => {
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
  return Object.fromEntries(EXTRA_IDS.map((id) => [id, of(id)])) as Record<ExtraId, Guest[]>;
}
