import { CpuIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { driverQueries } from './queries';

export const feature = {
  id: 'wifi-driver',
  icon: CpuIcon,
  group: 'advanced',
  order: 20,
  page: lazyPage(
    () => import('./page'),
    (m) => m.WifiDriverPage,
  ),
  prefetch: (client) => {
    client.query(driverQueries.settings()).catch(() => undefined);
  },
} satisfies FeatureDef;
