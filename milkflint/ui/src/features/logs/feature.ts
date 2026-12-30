import { ScrollTextIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';

export const feature = {
  id: 'logs',
  icon: ScrollTextIcon,
  group: 'system',
  order: 60,
  page: lazyPage(
    () => import('./page'),
    (m) => m.LogsPage,
  ),
} satisfies FeatureDef;
