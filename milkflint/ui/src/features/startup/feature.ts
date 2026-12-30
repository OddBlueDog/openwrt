import { PowerIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';

export const feature = {
  id: 'startup',
  icon: PowerIcon,
  group: 'system',
  order: 55,
  page: lazyPage(
    () => import('./page'),
    (m) => m.StartupPage,
  ),
} satisfies FeatureDef;
