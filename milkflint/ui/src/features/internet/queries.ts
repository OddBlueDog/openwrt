// What the Internet page reads (see ARCHITECTURE.md).
import { getInterfaces, type NetworkInterface } from '@/lib/api/network';
import { type LiveQuery, liveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import { type Health, readInterfaceHealth } from '../multi-wan/api';
import { loadInternet, loadInternetData } from './api';
import type { InternetData, InternetForm } from './model';

export const internetQueries = {
  settings: (): RouterQuery<InternetForm> => settingsQuery(['internet', 'settings'], loadInternet),
  /** All configurable WAN connections (`wan` + Multi-WAN / secondary WANs) and Multi-WAN state. */
  data: (): RouterQuery<InternetData> => settingsQuery(['internet', 'data'], loadInternetData),
  /** the connections now, every 5 s */
  interfaces: (): LiveQuery<NetworkInterface[]> => liveQuery(['internet', 'interfaces'], getInterfaces, 5000),
  /** mwan3 reachability per link when Multi-WAN is active, every 5 s */
  mwan3Health: (): LiveQuery<Record<string, Health> | null> =>
    liveQuery(['internet', 'mwan3-health'], () => readInterfaceHealth().catch(() => null), 5000),
};
