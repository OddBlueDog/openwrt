import { RadarIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';

export const feature = {
  id: 'wifi-scan',
  icon: RadarIcon,
  group: 'wifi',
  order: 30,
  page: lazyPage(
    () => import('./page'),
    (m) => m.NearbyPage,
  ),
} satisfies FeatureDef;
