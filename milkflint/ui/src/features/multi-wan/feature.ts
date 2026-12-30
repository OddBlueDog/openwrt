import { NetworkIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
export const feature = {
  id: 'multi-wan',
  group: 'network',
  order: 41,
  routerOnly: true,
  icon: NetworkIcon,
  page: lazyPage(
    () => import('./page'),
    (m) => m.MultiWanPage,
  ),
} satisfies FeatureDef;
