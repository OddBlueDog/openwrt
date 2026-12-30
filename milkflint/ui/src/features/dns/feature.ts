import { ServerIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { dnsQueries } from './queries';

export const feature = {
  id: 'dns',
  icon: ServerIcon,
  group: 'network',
  order: 10,
  routerOnly: true,
  page: lazyPage(
    () => import('./page'),
    (m) => m.DnsPage,
  ),
  prefetch: (client) => {
    client.query(dnsQueries.settings()).catch(() => undefined);
  },
} satisfies FeatureDef;
