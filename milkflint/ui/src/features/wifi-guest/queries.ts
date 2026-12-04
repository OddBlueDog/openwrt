// What the Guest Wi-Fi page reads besides the subnets' settings (vlanQueries): who's on each guest network now.
import { type LiveQuery, liveQuery } from '@/lib/query/options';
import { type Guest, loadAllGuests } from './api';
import type { GuestId } from './guest';

export const guestQueries = {
  /** the devices on every guest network, in one look at the access points, every 5 s */
  clients: (): LiveQuery<Record<GuestId, Guest[]>> => liveQuery(['wifi-guest', 'clients'], loadAllGuests, 5000),
};
