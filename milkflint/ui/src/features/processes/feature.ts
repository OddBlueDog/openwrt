import { ListIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { processesQueries } from './queries';

export const feature = {
  id: 'processes',
  icon: ListIcon,
  group: 'system',
  order: 57,
  page: lazyPage(
    () => import('./page'),
    (m) => m.ProcessesPage,
  ),
  prefetch: (client) => {
    client.query(processesQueries.list()).catch(() => undefined);
  },
} satisfies FeatureDef;
