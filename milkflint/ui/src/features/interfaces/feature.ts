import { EthernetPortIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { Feature } from '../types';
import { interfacesQueries } from './queries';

export const feature = {
  id: 'interfaces',
  title: 'Interfaces & devices',
  description:
    'Every network interface and what it runs on: start, stop or restart one, or give a port its own MAC address or MTU.',
  icon: EthernetPortIcon,
  group: 'network',
  order: 42,
  page: lazyPage(
    () => import('./page'),
    (m) => m.InterfacesPage,
  ),
  prefetch: (client) => {
    client.query(interfacesQueries.config()).catch(() => undefined);
  },
} satisfies Feature;
