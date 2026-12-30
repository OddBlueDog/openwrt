import { ShieldXIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { banipQueries } from './queries';

export const feature = {
  id: 'banip',
  icon: ShieldXIcon,
  group: 'blocking',
  order: 50,
  routerOnly: true,
  page: lazyPage(
    () => import('./page'),
    (m) => m.BanipPage,
  ),
  prefetch: (client) => {
    client.query(banipQueries.config()).catch(() => undefined);
  },
} satisfies FeatureDef;
