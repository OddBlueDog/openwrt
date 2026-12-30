import { HardDriveIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { storageQueries } from './queries';

export const feature = {
  id: 'storage',
  icon: HardDriveIcon,
  group: 'network',
  order: 47,
  page: lazyPage(
    () => import('./page'),
    (m) => m.StoragePage,
  ),
  prefetch: (client) => {
    client.query(storageQueries.settings()).catch(() => undefined);
  },
} satisfies FeatureDef;
