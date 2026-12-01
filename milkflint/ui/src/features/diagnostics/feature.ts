import { StethoscopeIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { Feature } from '../types';
import { diagnosticsQueries } from './queries';

export const feature = {
  id: 'diagnostics',
  title: 'Diagnostics',
  description: 'Test reachability, trace routes, look up DNS records and inspect local neighbours from the router.',
  icon: StethoscopeIcon,
  group: 'network',
  order: 50,
  page: lazyPage(
    () => import('./page'),
    (m) => m.DiagnosticsPage,
  ),
  prefetch: (client) => {
    client.query(diagnosticsQueries.context()).catch(() => undefined);
  },
} satisfies Feature;
