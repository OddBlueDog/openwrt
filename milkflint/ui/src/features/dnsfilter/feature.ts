import { MilkIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { Feature } from '../types';
import { dnsFilterQueries } from './queries';

export const feature = {
  id: 'dnsfilter',
  title: 'Filtered Milk',
  description: 'Blocks ads, trackers and harmful sites for every device at the DNS level, from lists you turn on.',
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
} satisfies Feature;
