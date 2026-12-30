import { NetworkIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { lanQueries } from './queries';

export const feature = {
  id: 'lan',
  icon: NetworkIcon,
  group: 'network',
  order: 30,
  page: lazyPage(
    () => import('./page'),
    (m) => m.LanPage,
  ),
  prefetch: (client) => {
    client.query(lanQueries.settings()).catch(() => undefined);
  },
} satisfies FeatureDef;
