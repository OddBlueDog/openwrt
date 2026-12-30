import { Layers3Icon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { vlanQueries } from './queries';

export const feature = {
  id: 'subnets',
  icon: Layers3Icon,
  group: 'network',
  order: 35,
  routerOnly: true,
  page: lazyPage(
    () => import('./page'),
    (m) => m.SubnetsPage,
  ),
  prefetch: (client) => {
    client.query(vlanQueries.settings()).catch(() => undefined);
  },
} satisfies FeatureDef;
