import { WaypointsIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { meshQueries } from './queries';

export const feature = {
  id: 'mesh',
  icon: WaypointsIcon,
  group: 'wifi',
  order: 28,
  page: lazyPage(
    () => import('./page'),
    (m) => m.MeshPage,
  ),
  prefetch: (client) => {
    client.query(meshQueries.settings()).catch(() => undefined);
  },
} satisfies FeatureDef;
