import { RouteIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { Feature } from '../types';
import { vpnClientQueries } from './queries';

export const feature = {
  id: 'vpn-client',
  title: 'Send through a VPN',
  description: 'Send chosen devices’ internet traffic through a VPN provider’s WireGuard or OpenVPN server.',
  icon: RouteIcon,
  group: 'vpn',
  order: 20,
  routerOnly: true,
  page: lazyPage(
    () => import('./page'),
    (m) => m.VpnClientPage,
  ),
  prefetch: (client) => {
    client.query(vpnClientQueries.settings()).catch(() => undefined);
  },
} satisfies Feature;
