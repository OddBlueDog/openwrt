import { tx } from '@/i18n/core';
// Lookups and blocked lookups over time, with their totals as the key: the
// DNS pages' chart (AdGuard Home's figures, the DNS filter's), so the two
// read alike.
import type { ReactElement } from 'react';
import { formatNumber } from '@/lib/format';
import { cn } from '@/lib/utils';
import { niceCeil } from './scale';
import { seriesDash } from './series';
import { SeriesSwatch } from './series-swatch';
import type { TimePoint } from './time-axis';
import { TimeChart } from './time-chart';

const LOOKUPS = 'var(--chart-1)';
const BLOCKED = 'var(--chart-2)';

export function LookupsChart({
  lookups,
  blocked,
  total,
  totalBlocked,
  from,
  to,
  step,
  label,
  xLabels,
  className,
  empty,
  dots,
  fill = false,
  keyBeside = false,
}: {
  /** [time, count] per slot, oldest first, in epoch seconds. */
  lookups: readonly TimePoint[];
  blocked: readonly TimePoint[];
  /** The keys' figures, as the page words them. */
  total: string;
  totalBlocked: string;
  from: number;
  to: number;
  /** Seconds a slot. */
  step: number;
  /** What the chart shows, for screen readers. */
  label: string;
  xLabels: readonly { t: number; label: string }[];
  /** The chart's height. */
  className: string;
  /** Said in the plot when nothing was counted. */
  empty?: string | undefined;
  /** A dot on every point: a count only a few slots old shows plainly. */
  dots?: boolean | undefined;
  /** In a Home widget: the chart grows into the height its card has spare (its parent a flex column), at least the className's. */
  fill?: boolean;
  /** One row tall on Home: the key beside the chart where its card is wide enough, so the chart has the height. */
  keyBeside?: boolean;
}): ReactElement {
  const peak = Math.max(0, ...lookups.map(([, v]) => v ?? 0));
  return (
    <div className={cn('flex flex-col gap-3', fill && 'flex-1', keyBeside && '@sm:flex-row @sm:gap-6')}>
      <dl
        className={cn(
          'flex flex-wrap gap-x-8 gap-y-2',
          keyBeside && '@sm:shrink-0 @sm:flex-col @sm:flex-nowrap @sm:justify-center @sm:gap-1',
        )}
      >
        <Key color={LOOKUPS} label={tx('components', 'lookupsChart.lookups')} value={total} />
        <Key color={BLOCKED} label={tx('components', 'lookupsChart.blocked')} value={totalBlocked} />
      </dl>
      <TimeChart
        lines={[
          { label: tx('components', 'lookupsChart.lookups'), color: LOOKUPS, points: lookups, area: true, dots },
          { label: tx('components', 'lookupsChart.blocked'), color: BLOCKED, points: blocked, area: true, dots },
        ]}
        from={from}
        to={to}
        max={niceCeil(Math.max(peak * 1.1, 10))}
        step={step}
        format={(v) => formatNumber(v)}
        label={label}
        xLabels={xLabels}
        className={className}
        empty={empty}
        fill={fill}
      />
    </div>
  );
}

function Key({ color, label, value }: { color: string; label: string; value: string }): ReactElement {
  return (
    <div className="flex flex-col gap-0.5">
      <dt className="flex items-center gap-1.5 text-xs text-muted-foreground">
        <SeriesSwatch color={color} dash={seriesDash(color, 2)} />
        {label}
      </dt>
      <dd className="text-xl font-semibold tracking-tight tabular">{value}</dd>
    </div>
  );
}
