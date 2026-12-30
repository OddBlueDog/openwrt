import { RouteIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { vpnClientQueries } from './queries';

export const feature = {
  id: 'vpn-client',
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
} satisfies FeatureDef;
