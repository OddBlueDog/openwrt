import { ShieldBanIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { adguardQueries } from './queries';

export const feature = {
  id: 'adguardhome',
  icon: ShieldBanIcon,
  group: 'blocking',
  order: 40,
  routerOnly: true,
  page: lazyPage(
    () => import('./page'),
    (m) => m.AdGuardHomePage,
  ),
  prefetch: (client) => {
    client.query(adguardQueries.around()).catch(() => undefined);
  },
} satisfies FeatureDef;
