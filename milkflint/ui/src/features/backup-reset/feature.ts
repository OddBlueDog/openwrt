import { ArchiveRestoreIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';

export const feature = {
  id: 'backup-reset',
  icon: ArchiveRestoreIcon,
  group: 'system',
  order: 30,
  page: lazyPage(
    () => import('./page'),
    (m) => m.BackupResetPage,
  ),
} satisfies FeatureDef;
