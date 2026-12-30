import { FlaskConicalIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';

export const feature = {
  id: 'test-bench',
  icon: FlaskConicalIcon,
  group: 'speed',
  order: 30,
  page: lazyPage(
    () => import('./page'),
    (m) => m.TestBenchPage,
  ),
} satisfies FeatureDef;
