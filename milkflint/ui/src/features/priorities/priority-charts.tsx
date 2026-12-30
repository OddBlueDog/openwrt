import { tx } from '@/i18n/core';
import { type ComponentProps, lazy, type ReactElement, Suspense } from 'react';

// The priority map and rules need no charts. Load them only on a visit to activity.
// Reserve the plot's height while it loads so controls and focus stay put.
const History = lazy(async () => ({ default: (await import('@/components/charts/time-chart')).TimeChart }));
const Trend = lazy(async () => ({ default: (await import('@/components/charts/sparkline')).Sparkline }));

export function TimeChart(props: ComponentProps<typeof History>): ReactElement {
  return (
    <Suspense
      fallback={
        <div className={props.className} role="status">
          {tx('priorities', 'priorityCharts.loadingChart')}
        </div>
      }
    >
      <History {...props} />
    </Suspense>
  );
}

export function Sparkline(props: ComponentProps<typeof Trend>): ReactElement {
  return (
    <Suspense fallback={<div aria-hidden className={props.className} />}>
      <Trend {...props} />
    </Suspense>
  );
}
