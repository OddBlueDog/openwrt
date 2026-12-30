import { SmartphoneIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { remoteAccessQueries } from './queries';

export const feature = {
  id: 'remote-access',
  icon: SmartphoneIcon,
  group: 'vpn',
  order: 10,
  routerOnly: true,
  page: lazyPage(
    () => import('./page'),
    (m) => m.RemoteAccessPage,
  ),
  prefetch: (client) => {
    client.query(remoteAccessQueries.settings()).catch(() => undefined);
  },
} satisfies FeatureDef;
