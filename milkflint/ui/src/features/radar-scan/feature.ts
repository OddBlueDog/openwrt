import { SatelliteDishIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';

export const feature = {
  id: 'radar-scan',
  icon: SatelliteDishIcon,
  group: 'wifi',
  order: 40,
  // a tab of Nearby networks (#/wifi-scan/radar); this address opens it
  inMenu: false,
  page: lazyPage(
    () => import('./page'),
    (m) => m.RadarScanPage,
  ),
} satisfies FeatureDef;
