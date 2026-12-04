import { SmartphoneIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { Feature } from '../types';
import { remoteAccessQueries } from './queries';

export const feature = {
  id: 'remote-access',
  title: 'Remote access',
  description: 'Reach home from anywhere: phones and laptops connect to this router with WireGuard or OpenVPN.',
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
} satisfies Feature;
