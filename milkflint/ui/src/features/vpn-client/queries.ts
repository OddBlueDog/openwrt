// What the Send through a VPN page reads and writes (see ARCHITECTURE.md).
import type { OvpnStatus } from '@/lib/api/openvpn';
import type { WgStatus } from '@/lib/api/wireguard';
import { type LiveQuery, type RouterQuery, settingsQuery } from '@/lib/query/options';
import { ovpnStatusQuery, wgStatusQuery } from '../remote-access/queries';
import { loadClient } from './api';
import type { ClientData } from './model';

export const vpnClientQueries = {
  settings: (): RouterQuery<ClientData> => settingsQuery(['vpn-client', 'settings'], loadClient),
  /** every WireGuard interface that's up, and each tunnel's watcher, every 5 s (shared with Remote access) */
  status: (): LiveQuery<WgStatus> => wgStatusQuery(),
  /** OpenVPN's instances: whether each runs, its address and DNS, why it failed (shared with Remote access) */
  openvpn: (): LiveQuery<OvpnStatus> => ovpnStatusQuery(),
};
