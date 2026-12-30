import { GaugeIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { sqmQueries } from './queries';

export const feature = {
  id: 'sqm',
  icon: GaugeIcon,
  group: 'speed',
  order: 10,
  routerOnly: true,
  page: lazyPage(
    () => import('./page'),
    (m) => m.SqmPage,
  ),
  prefetch: (client) => {
    // Going to a part of the page runs the splat loader too. Keep the current
    // form and the reading version until a save or an explicit refresh.
    const settings = sqmQueries.settings();
    if (client.getQueryCache().find(settings)?.isActive() === true) return;
    client.query(settings).catch(() => undefined);
  },
} satisfies FeatureDef;
