import { ShieldUserIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { deviceControlQueries } from './queries';

export const feature = {
  id: 'device-control',
  icon: ShieldUserIcon,
  group: 'devices',
  order: 15,
  routerOnly: true,
  page: lazyPage(
    () => import('./page'),
    (m) => m.DeviceControlPage,
  ),
  prefetch: (client) => {
    client.query(deviceControlQueries.settings()).catch(() => undefined);
  },
} satisfies FeatureDef;
