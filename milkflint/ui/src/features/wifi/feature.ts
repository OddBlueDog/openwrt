import { RadioTowerIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';

export const feature = {
  id: 'wifi',
  icon: RadioTowerIcon,
  group: 'wifi',
  order: 10,
  page: lazyPage(
    () => import('./page'),
    (m) => m.WifiPage,
  ),
} satisfies FeatureDef;
