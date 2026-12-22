import { BlocksIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { Feature } from '../types';
import { tailscaleQueries } from './queries';

export const feature = {
  id: 'tailscale',
  title: 'Tailscale',
  description: 'Your devices, wherever they are, in one private network: reach home from anywhere, with no server to run.',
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
} satisfies Feature;
