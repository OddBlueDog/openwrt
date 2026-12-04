import { Layers3Icon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { Feature } from '../types';
import { vlanQueries } from './queries';

export const feature = {
  id: 'subnets',
  title: 'Subnets & VLANs',
  description:
    'Networks of their own for smart-home devices, cameras or work, on the Wi-Fi names and ports you choose; VLANs for a switch or access point.',
  icon: Layers3Icon,
  group: 'network',
  order: 35,
  routerOnly: true,
  page: lazyPage(
    () => import('./page'),
    (m) => m.SubnetsPage,
  ),
  prefetch: (client) => {
    client.query(vlanQueries.settings()).catch(() => undefined);
  },
} satisfies Feature;
