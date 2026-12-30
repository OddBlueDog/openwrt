import { BrickWallIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { firewallQueries } from './queries';

export const feature = {
  id: 'firewall',
  icon: BrickWallIcon,
  group: 'security',
  order: 10,
  routerOnly: true,
  page: lazyPage(
    () => import('./page'),
    (m) => m.FirewallPage,
  ),
  prefetch: (client) => {
    client.query(firewallQueries.config()).catch(() => undefined);
  },
} satisfies FeatureDef;
