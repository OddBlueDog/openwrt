import { GlobeIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { internetQueries } from './queries';

export const feature = {
  id: 'internet',
  icon: GlobeIcon,
  order: 30,
  routerOnly: true,
  page: lazyPage(
    () => import('./page'),
    (m) => m.InternetPage,
  ),
  prefetch: (client) => {
    client.query(internetQueries.data()).catch(() => undefined);
  },
} satisfies FeatureDef;
