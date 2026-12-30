import { StethoscopeIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { diagnosticsQueries } from './queries';

export const feature = {
  id: 'diagnostics',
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
} satisfies FeatureDef;
