import { LanguagesIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';

export const feature = {
  id: 'language',
  icon: LanguagesIcon,
  group: 'system',
  order: 75,
  page: lazyPage(
    () => import('./page'),
    (m) => m.LanguagePage,
  ),
} satisfies FeatureDef;
