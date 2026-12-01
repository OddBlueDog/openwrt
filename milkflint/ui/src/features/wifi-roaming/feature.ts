import { WifiSyncIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { Feature } from '../types';
import { roamingQueries } from './queries';

export const feature = {
  id: 'wifi-roaming',
  title: 'Wi-Fi roaming',
  description: 'Smooth handoff between this router and your other access points (802.11r, k and v).',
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
} satisfies Feature;
