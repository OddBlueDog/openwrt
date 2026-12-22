import { PackageIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { Feature } from '../types';

export const feature = {
  id: 'packages',
  title: 'Packages',
  description: 'See the packages you added, and install again what an upgrade couldn’t bring.',
  icon: PackageIcon,
  group: 'system',
  order: 25,
  page: lazyPage(
    () => import('./page'),
    (m) => m.PackagesPage,
  ),
} satisfies Feature;
