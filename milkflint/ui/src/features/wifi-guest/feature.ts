import { UsersIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { Feature } from '../types';
import { vlanQueries } from '../vlans/queries';

export const feature = {
  id: 'wifi-guest',
  title: 'Guest Wi-Fi',
  description: 'Wi-Fi of its own for visitors: the internet, but none of your devices, with a code to join by camera.',
  icon: UsersIcon,
  group: 'wifi',
  order: 20,
  routerOnly: true,
  page: lazyPage(
    () => import('./page'),
    (m) => m.GuestWifiPage,
  ),
  prefetch: (client) => {
    client.query(vlanQueries.settings()).catch(() => undefined);
  },
} satisfies Feature;
