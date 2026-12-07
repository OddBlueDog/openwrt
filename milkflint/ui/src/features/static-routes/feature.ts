import { RouteIcon } from 'lucide-react';
import { interfacesQueries } from '../interfaces/queries';
import { lazyPage } from '../lazy-page';
import type { Feature } from '../types';

export const feature = {
  id: 'static-routes',
  title: 'Static routes',
  description: 'Reach a network through another router at home, or straight out of an interface.',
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
} satisfies Feature;
