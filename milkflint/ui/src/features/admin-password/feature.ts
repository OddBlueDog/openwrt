import { KeyRoundIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';

export const feature = {
  id: 'admin-password',
  icon: KeyRoundIcon,
  group: 'security',
  order: 60,
  page: lazyPage(
    () => import('./page'),
    (m) => m.RouterAccessPage,
  ),
} satisfies FeatureDef;
