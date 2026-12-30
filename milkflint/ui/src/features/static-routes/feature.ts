import { RouteIcon } from 'lucide-react';
import { interfacesQueries } from '../interfaces/queries';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';

export const feature = {
  id: 'static-routes',
  icon: RouteIcon,
  group: 'network',
  order: 45,
  page: lazyPage(
    () => import('./page'),
    (m) => m.StaticRoutesPage,
  ),
  prefetch: (client) => {
    client.query(interfacesQueries.config()).catch(() => undefined);
  },
} satisfies FeatureDef;
