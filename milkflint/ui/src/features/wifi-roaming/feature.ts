import { WifiSyncIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { roamingQueries } from './queries';

export const feature = {
  id: 'wifi-roaming',
  icon: WifiSyncIcon,
  group: 'wifi',
  order: 25,
  page: lazyPage(
    () => import('./page'),
    (m) => m.WifiRoamingPage,
  ),
  prefetch: (client) => {
    client.query(roamingQueries.settings()).catch(() => undefined);
  },
} satisfies FeatureDef;
