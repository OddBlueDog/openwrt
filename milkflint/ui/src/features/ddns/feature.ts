import { SignpostIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { ddnsQueries } from './queries';

export const feature = {
  id: 'ddns',
  icon: SignpostIcon,
  group: 'network',
  order: 25,
  routerOnly: true,
  page: lazyPage(
    () => import('./page'),
    (m) => m.DdnsPage,
  ),
  prefetch: (client) => {
    client.query(ddnsQueries.settings()).catch(() => undefined);
  },
} satisfies FeatureDef;
