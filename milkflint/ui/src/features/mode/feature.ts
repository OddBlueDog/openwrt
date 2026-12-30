import { RouterIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';

export const feature = {
  id: 'mode',
  icon: RouterIcon,
  group: 'network',
  order: 40,
  page: lazyPage(
    () => import('./page'),
    (m) => m.ModePage,
  ),
} satisfies FeatureDef;
