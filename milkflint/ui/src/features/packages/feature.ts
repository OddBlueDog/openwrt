import { PackageIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';

export const feature = {
  id: 'packages',
  icon: PackageIcon,
  group: 'system',
  order: 25,
  page: lazyPage(
    () => import('./page'),
    (m) => m.PackagesPage,
  ),
} satisfies FeatureDef;
