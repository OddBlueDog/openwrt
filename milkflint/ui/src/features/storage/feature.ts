import { HardDriveIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { Feature } from '../types';
import { storageQueries } from './queries';

export const feature = {
  id: 'storage',
  title: 'USB storage',
  description: 'Drives plugged into the router, shared with the computers and TVs at home.',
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
} satisfies Feature;
