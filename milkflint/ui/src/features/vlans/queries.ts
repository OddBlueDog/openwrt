// What the Subnets & VLANs page reads (see ARCHITECTURE.md).
import { getLeases, type Lease } from '@/lib/api/network';
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import { loadVlanLive, loadVlans, type VlanLive } from './api';
import type { VlanData } from './model';

export const vlanQueries = {
  settings: (): RouterQuery<VlanData> => settingsQuery(['vlans', 'settings'], loadVlans),
  /** each port's link and the VLANs the bridge runs now, every 10 s */
  live: (): LiveQuery<VlanLive> => liveQuery(['vlans', 'live'], loadVlanLive, 10_000),
  /** who holds an address now, for each subnet's count, every 30 s */
  leases: (): LiveQuery<Lease[]> => liveQuery(['vlans', 'leases'], getLeases, 30_000),
};
