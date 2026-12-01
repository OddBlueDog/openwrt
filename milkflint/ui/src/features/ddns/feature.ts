import { SignpostIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { Feature } from '../types';
import { ddnsQueries } from './queries';

export const feature = {
  id: 'ddns',
  title: 'Dynamic DNS',
  description: 'Keep a hostname pointing at your internet address.',
  icon: SignpostIcon,
  group: 'network',
  order: 25,
  routerOnly: true,
  page: lazyPage(
    () => import('./page'),
    (m) => m.DdnsPage,
  ),
  prefetch: (client) => {
    client.query(ddnsQueries.settings()).catch(() => undefined);
  },
} satisfies Feature;
