import { ListOrderedIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { priorityQueries } from './queries';

export const feature = {
  id: 'priorities',
  icon: ListOrderedIcon,
  group: 'speed',
  order: 15,
  routerOnly: true,
  page: lazyPage(
    () => import('./page'),
    (m) => m.PrioritiesPage,
  ),
  prefetch: (client) => {
    // Hovering a link to the page that's open runs this too. Keep the current
    // form and the reading version until a save or an explicit refresh.
    const settings = priorityQueries.settings();
    if (client.getQueryCache().find(settings)?.isActive() === true) return;
    client.query(settings).catch(() => undefined);
  },
} satisfies FeatureDef;
