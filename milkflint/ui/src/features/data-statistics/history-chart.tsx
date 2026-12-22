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
          Download
        </span>
        <span className="flex items-center gap-1.5">
          <span className="h-0.5 w-4 rounded-full" style={{ background: UP }} aria-hidden="true" />
          Upload
        </span>
        <span>Average speed in each 5 minutes</span>
      </div>
      <TimeChart
        lines={[
          { label: 'Download', color: DOWN, points: s.down },
          { label: 'Upload', color: UP, points: s.up },
        ]}
        from={s.from}
        to={s.to}
        max={niceCeil(Math.max(peak * 1.1, 1000))}
        step={STEP}
        format={formatBitrate}
        label="Download and upload over the last 24 hours, as the average speed in each 5 minutes"
        xLabels={[
          { t: s.from, label: '24 h ago' },
          { t: s.from + 28_800, label: '16 h ago' },
          { t: s.from + 57_600, label: '8 h ago' },
          { t: s.to, label: 'Now' },
        ]}
        className={className}
        empty={quiet ? 'Nothing has moved yet' : undefined}
      />
    </div>
  );
}
