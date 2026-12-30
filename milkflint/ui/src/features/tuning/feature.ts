import { ZapIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';

export const feature = {
  id: 'tuning',
  icon: ZapIcon,
  group: 'advanced',
  order: 10,
  page: lazyPage(
    () => import('./page'),
    (m) => m.TuningPage,
  ),
} satisfies FeatureDef;
