import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { memo, type ReactElement } from 'react';
import { niceCeil } from '@/components/charts/scale';
import { clockText } from '@/components/charts/time-axis';
import type { ChartBand } from '@/components/charts/time-chart';
import { TimeChart } from './priority-charts';
import { Button } from '@/components/ui/button';
import { formatBitrate, formatBytes, formatNumber } from '@/lib/format';
import { delayMs } from '../sqm/cake';
import { sideLabel, colors, classNames, classOrder, type ClassIndex, type Side } from '../sqm/priority-classes';
import { duration, performanceText, queueText, utilisation } from '../sqm/priority-figures';
import { busySummary } from '../sqm/priority-load';
import type { QueueHistory, QueueInterval } from '../sqm/priority-queues';
import { epochSeconds, historySeconds } from '../sqm/priority-samples';

function bandsOf(rows: readonly QueueInterval[]): ChartBand[] {
  const bands: ChartBand[] = [];
  for (const row of rows) {
    if (!row.busy) continue;
    const to = epochSeconds(row.at);
    const from = to - row.seconds;
    const last = bands.at(-1);
    if (last && Math.abs(last.to - from) < 0.001) last.to = to;
    else bands.push({ from, to });
  }
  return bands;
}

function timeAxis(line: QueueHistory) {
  const to = epochSeconds(line.at);
  const from = to - historySeconds;
  return {
    from,
    to,
    step: 2,
    left: 64,
    bands: bandsOf(line.intervals),
    xLabels: [from, (from + to) / 2, to].map((t) => ({ t, label: clockText(t, true) })),
    className: 'h-36 w-full',
  };
}

// The line totals are useful even when CAKE only has a single class.
export const LineUse = memo(function LineUse({ line, side }: { line: QueueHistory; side: Side }): ReactElement {
  const useRate = line.latest?.share === undefined;
  const usage = line.intervals.map((r) => [epochSeconds(r.at), (useRate ? r.rate : r.share) ?? null] as const);
  return (
    <>
      <h5 className="font-medium">
        <T
          ns="priorities"
          k="priorityPerformance.lineUse"
          values={{ value: useRate ? 'bit/s' : tx('priorities', 'priorityPerformance.ofLimit') }}
        />
      </h5>
      <TimeChart
        {...timeAxis(line)}
        lines={[
          {
            label: tx('priorities', 'priorityPerformance.lineUse2'),
            points: usage,
            color: side === 'Upload' ? 'var(--chart-1)' : 'var(--chart-2)',
          },
        ]}
        max={niceCeil(Math.max(1, ...usage.map(([, v]) => v ?? 0)))}
        format={useRate ? formatBitrate : utilisation}
        label={sideLabel(side) + tx('priorities', 'priorityPerformance.lineUse3')}
        empty={usage.every(([, v]) => v === null) ? tx('priorities', 'priorityActivity.waitingForReadings') : undefined}
      />
    </>
  );
});

const number = (v: number | undefined) => (v === undefined ? '—' : formatNumber(v));

export const PriorityPerformance = memo(function PriorityPerformance({
  line,
  side,
  tin,
  solo,
  isolate,
}: {
  line: QueueHistory;
  side: Side;
  tin: ClassIndex;
  solo: boolean;
  isolate: (v: boolean) => void;
}): ReactElement {
  const rows = line.intervals;
  const c = line.latest?.classes[tin];
  const name = classNames[tin];
  const selected = solo ? [tin] : [...classOrder.filter((i) => i !== tin), tin];
  const delays = selected.map((i) => ({
    label: classNames[i],
    color: colors[i],
    dots: i === tin,
    points: rows.map((r) => [epochSeconds(r.at), r.classes[i]?.avg ?? null] as const),
  }));
  const evidence = busySummary(rows, tin);
  return (
    <section
      className="grid min-w-0 grid-cols-1 gap-3 text-sm"
      aria-label={sideLabel(side) + ' ' + name + tx('priorities', 'priorityPerformance.history')}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h4 className="font-semibold">
          {sideLabel(side)} · {name}
        </h4>
        <Button
          type="button"
          size="sm"
          variant="outline"
          aria-pressed={solo}
          onClick={() => {
            isolate(!solo);
          }}
        >
          {solo ? tx('priorities', 'priorityPerformance.showAllClasses') : tx('priorities', 'priorityPerformance.onlyThisClass')}
        </Button>
      </div>
      <dl className="grid grid-cols-2 gap-x-3 gap-y-3 text-xs tabular @min-[36rem]:grid-cols-3">
        {[
          [tx('priorities', 'priorityPerformance.averageWait'), delayMs(c?.avg) + queueText(c?.avgQueue)],
          [tx('priorities', 'priorityPerformance.peakEstimate'), delayMs(c?.peak) + queueText(c?.peakQueue)],
          [tx('priorities', 'priorityPerformance.backlog'), c?.backlog === undefined ? '—' : formatBytes(c.backlog)],
          [tx('priorities', 'priorityPerformance.drops'), number(c?.drops)],
          [tx('priorities', 'priorityPerformance.eCNMarks'), number(c?.marks)],
          [tx('priorities', 'priorityPerformance.aCKsFiltered'), number(c?.acks)],
        ].map(([title, value]) => (
          <div key={title}>
            <dt className="text-muted-foreground">{title}</dt>
            <dd className="mt-0.5 text-sm font-medium">{value}</dd>
          </div>
        ))}
      </dl>
      <p className="text-xs text-muted-foreground">
        <T
          ns="priorities"
          k="priorityPerformance.lastQIdentifiesTheQueueWithThat"
          values={{ value: duration(line.latest?.seconds ?? 0) }}
        />
      </p>
      {c?.waiting === true && <strong>{tx('priorities', 'priorityPerformance.trafficWaitingDelayMayBeOld')}</strong>}
      <div className="flex flex-wrap justify-between gap-1">
        <h5 className="font-medium">{tx('priorities', 'priorityPerformance.queueDelayMs')}</h5>
        <span className="text-xs text-muted-foreground">
          {tx('priorities', 'priorityPerformance.lastFiveMinutesBusyPeriodsShaded')}
        </span>
      </div>
      <TimeChart
        {...timeAxis(line)}
        lines={delays}
        max={niceCeil(Math.max(100, ...delays.flatMap((l) => l.points.map(([, v]) => v ?? 0))) * 1.05)}
        format={delayMs}
        label={sideLabel(side) + tx('priorities', 'priorityPerformance.averageQueueDelayInMilliseconds')}
        empty={
          delays.every((l) => l.points.every(([, v]) => v === null))
            ? tx('priorities', 'priorityPerformance.noActiveDelayReadings')
            : undefined
        }
      />
      <LineUse line={line} side={side} />
      <p className="tabular">
        <strong>{name}</strong> · {performanceText(evidence)}
        <br />
        <span className="text-xs text-muted-foreground">
          <T
            ns="priorities"
            k="priorityPerformance.activeReadingsInBusyIntervalsAt80"
            values={{
              count: evidence.count,
              busy: evidence.busy,
              value: duration(evidence.duration),
              value2: evidence.busy === 0 ? tx('priorities', 'priorityPerformance.tryAgainDuringABusyTransfer') : '',
            }}
          />
        </span>
      </p>
      <p className="text-xs text-muted-foreground">
        {tx('priorities', 'priorityPerformance.queueAveragesCanMissShortSpikesSee')}
      </p>
    </section>
  );
});
