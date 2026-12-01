import { WaypointsIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { Feature } from '../types';
import { meshQueries } from './queries';

export const feature = {
  id: 'mesh',
  title: 'Mesh',
  description: 'Wireless 802.11s backhaul between OpenWrt access points (mesh11sd).',
  icon: WaypointsIcon,
  group: 'wifi',
  order: 28,
  page: lazyPage(
    () => import('./page'),
    (m) => m.MeshPage,
  ),
  prefetch: (client) => {
    client.query(meshQueries.settings()).catch(() => undefined);
  },
} satisfies Feature;
