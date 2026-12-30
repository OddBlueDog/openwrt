import { ArrowRightLeftIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';

export const feature = {
  id: 'port-forwards',
  icon: ArrowRightLeftIcon,
  group: 'security',
  order: 20,
  routerOnly: true,
  page: lazyPage(
    () => import('./page'),
    (m) => m.PortForwardsPage,
  ),
} satisfies FeatureDef;
