import { CloudUploadIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';

export const feature = {
  id: 'upgrade',
  icon: CloudUploadIcon,
  group: 'system',
  order: 20,
  page: lazyPage(
    () => import('./page'),
    (m) => m.UpgradePage,
  ),
} satisfies FeatureDef;
