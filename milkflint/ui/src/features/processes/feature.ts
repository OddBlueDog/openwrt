import { ListIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { Feature } from '../types';
import { processesQueries } from './queries';

export const feature = {
  id: 'processes',
  title: 'Processes',
  description: 'Every program and kernel thread running on the router, with live CPU, memory and signal controls.',
  icon: ListIcon,
  group: 'system',
  order: 57,
  page: lazyPage(
    () => import('./page'),
    (m) => m.ProcessesPage,
  ),
  prefetch: (client) => {
    client.query(processesQueries.list()).catch(() => undefined);
  },
} satisfies Feature;
