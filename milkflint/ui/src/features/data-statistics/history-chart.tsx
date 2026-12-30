import { tx } from '@/i18n/core';
// The chart of the last 24 hours, every device's together or one's: on Data
// usage, and in a device's panel.
import type { ReactElement } from 'react';
import { niceCeil } from '@/components/charts/scale';
import { TimeChart } from '@/components/charts/time-chart';
import { formatBitrate } from '@/lib/format';
import { chartSeries, type History, STEP } from './history';

const DOWN = 'var(--chart-2)';
const UP = 'var(--chart-1)';

/** Download and upload as an average speed over each 5 minutes, across the last day. */
export function HistoryChart({ h, now, className = 'h-36' }: { h: History; now: number; className?: string }): ReactElement {
  const s = chartSeries(h, now);
  const peak = Math.max(0, ...s.down.map((p) => p[1] ?? 0), ...s.up.map((p) => p[1] ?? 0));
  const quiet = h.series.length === 0;
  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-wrap gap-x-5 gap-y-1 text-xs text-muted-foreground">
        <span className="flex items-center gap-1.5">
          <span className="h-0.5 w-4 rounded-full" style={{ background: DOWN }} aria-hidden="true" />
          {tx('data-statistics', 'list.column.download')}
        </span>
        <span className="flex items-center gap-1.5">
          <span className="h-0.5 w-4 rounded-full" style={{ background: UP }} aria-hidden="true" />
          {tx('data-statistics', 'list.column.upload')}
        </span>
        <span>{tx('data-statistics', 'historyChart.averageSpeedInEach5Minutes')}</span>
      </div>
      <TimeChart
        lines={[
          { label: tx('data-statistics', 'list.column.download'), color: DOWN, points: s.down },
          { label: tx('data-statistics', 'list.column.upload'), color: UP, points: s.up },
        ]}
        from={s.from}
        to={s.to}
        max={niceCeil(Math.max(peak * 1.1, 1000))}
        step={STEP}
        format={formatBitrate}
        label={tx('data-statistics', 'historyChart.downloadAndUploadOverTheLast24')}
        xLabels={[
          { t: s.from, label: tx('data-statistics', 'historyChart.24HAgo') },
          { t: s.from + 28_800, label: tx('data-statistics', 'historyChart.16HAgo') },
          { t: s.from + 57_600, label: tx('data-statistics', 'historyChart.8HAgo') },
          { t: s.to, label: tx('data-statistics', 'historyChart.now') },
        ]}
        className={className}
        empty={quiet ? tx('data-statistics', 'historyChart.nothingHasMovedYet') : undefined}
      />
    </div>
  );
}
