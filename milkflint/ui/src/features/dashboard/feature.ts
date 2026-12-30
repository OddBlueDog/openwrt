import { LayoutDashboardIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';

export const feature = {
  id: 'dashboard',
  icon: LayoutDashboardIcon,
  order: 0,
  page: lazyPage(
    () => import('./page'),
    (m) => m.DashboardPage,
  ),
} satisfies FeatureDef;
