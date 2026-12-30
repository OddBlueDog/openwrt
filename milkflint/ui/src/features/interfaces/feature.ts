import { EthernetPortIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { interfacesQueries } from './queries';

export const feature = {
  id: 'interfaces',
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
} satisfies FeatureDef;
