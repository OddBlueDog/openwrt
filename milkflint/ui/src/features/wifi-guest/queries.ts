// What the Guest Wi-Fi page reads besides the subnets' settings (vlanQueries): who's on each network it lists now.
import { type LiveQuery, liveQuery } from '@/lib/query/options';
import { type Guest, loadAllGuests } from './api';
import type { ExtraId } from '../networks';

export const guestQueries = {
  /** the devices on every guest network and subnet, in one look at the access points, every 5 s */
  clients: (): LiveQuery<Record<ExtraId, Guest[]>> => liveQuery(['wifi-guest', 'clients'], loadAllGuests, 5000),
};
