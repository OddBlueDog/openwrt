import { BlocksIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { tailscaleQueries } from './queries';

export const feature = {
  id: 'tailscale',
  icon: BlocksIcon,
  group: 'vpn',
  order: 30,
  routerOnly: true,
  page: lazyPage(
    () => import('./page'),
    (m) => m.TailscalePage,
  ),
  prefetch: (client) => {
    client.query(tailscaleQueries.settings()).catch(() => undefined);
  },
} satisfies FeatureDef;
