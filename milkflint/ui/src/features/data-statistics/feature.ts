import { ChartColumnIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { dataUsageQueries } from './queries';

export const feature = {
  id: 'data-statistics',
  icon: ChartColumnIcon,
  group: 'devices',
  order: 20,
  routerOnly: true,
  page: lazyPage(
    () => import('./page'),
    (m) => m.DataStatisticsPage,
  ),
  prefetch: (client) => {
    client.query(dataUsageQueries.settings()).catch(() => undefined);
  },
} satisfies FeatureDef;
