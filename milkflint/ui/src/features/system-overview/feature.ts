import { RouterIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';

export const feature = {
  id: 'system-overview',
  icon: RouterIcon,
  group: 'system',
  order: 10,
  page: lazyPage(
    () => import('./page'),
    (m) => m.SystemOverviewPage,
  ),
} satisfies FeatureDef;
