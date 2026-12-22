import { NetworkIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { Feature } from '../types';
export const feature = {
  id: 'multi-wan',
  title: 'Multi-WAN',
  description: 'Fail over to a backup internet connection or share traffic across links.',
  group: 'network',
  order: 41,
  routerOnly: true,
  icon: NetworkIcon,
  page: lazyPage(
    () => import('./page'),
    (m) => m.MultiWanPage,
  ),
} satisfies Feature;
