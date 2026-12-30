import { UsersIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { vlanQueries } from '../vlans/queries';

export const feature = {
  id: 'wifi-guest',
  icon: UsersIcon,
  group: 'wifi',
  order: 20,
  routerOnly: true,
  page: lazyPage(
    () => import('./page'),
    (m) => m.GuestWifiPage,
  ),
  prefetch: (client) => {
    client.query(vlanQueries.settings()).catch(() => undefined);
  },
} satisfies FeatureDef;
