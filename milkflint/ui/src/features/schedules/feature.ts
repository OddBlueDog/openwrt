import { CalendarClockIcon } from 'lucide-react';
import { lazyPage } from '../lazy-page';
import type { FeatureDef } from '../types';
import { schedulesQueries } from './queries';

export const feature = {
  id: 'schedules',
  icon: CalendarClockIcon,
  group: 'system',
  order: 50,
  page: lazyPage(
    () => import('./page'),
    (m) => m.SchedulesPage,
  ),
  prefetch: (client) => {
    client.query(schedulesQueries.crontab()).catch(() => undefined);
  },
} satisfies FeatureDef;
