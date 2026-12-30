import { MilkIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { dnsFilterQueries } from './queries';

export const feature = {
  id: 'dnsfilter',
  icon: MilkIcon,
  group: 'blocking',
  order: 39,
  routerOnly: true,
  page: lazyPage(
    () => import('./page'),
    (m) => m.DnsFilterPage,
  ),
  prefetch: (client) => {
    client.query(dnsFilterQueries.settings()).catch(() => undefined);
  },
} satisfies FeatureDef;
