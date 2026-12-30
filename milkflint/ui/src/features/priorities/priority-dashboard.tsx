import { restorationLabel } from './priority-labels';
import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { ChevronRightIcon, TriangleAlertIcon } from 'lucide-react';
import { memo, type ReactElement, useState } from 'react';
import type { QueueHistory } from '../sqm/priority-queues';
import { Sparkline } from './priority-charts';
import { Note } from '@/components/note';
import { Segmented } from '@/components/ui/segmented';
import { Button } from '@/components/ui/button';
import { formatBitrate } from '@/lib/format';
import { cn } from '@/lib/utils';
import { delayMs } from '../sqm/cake';
import { isOn, type PriorityData } from './model';
import { sideLabel, colors, classNames, classOrder, directions, type ClassIndex, type Side } from '../sqm/priority-classes';
import { classShare, type Issue } from '../sqm/priority-diagnostics';
import { restoration } from './priority-diagnostics';
import { arrivalText, busier, queueLabel } from '../sqm/priority-figures';
import { LineUse, PriorityPerformance } from './priority-performance';
import type { PriorityReadings } from './priority-readings';
import { epochSeconds } from '../sqm/priority-samples';
import { clockText } from '@/components/charts/time-axis';

const Trend = memo(function Trend({ line, i }: { line: QueueHistory | undefined; i: ClassIndex }): ReactElement {
  const values = line?.mode === 'diffserv4' ? line.intervals.map((r) => r.classes[i]?.rate) : [];
  return (
    <Sparkline
      values={values}
      slots={60}
      step={2}
      max={Math.max(1, ...values.map((v) => v ?? 0))}
      timeOf={(j) => {
        const r = line?.intervals[j + values.length - 60];
        return r ? epochSeconds(r.at) : undefined;
      }}
      color={colors[i]}
      className="h-5 w-full"
    />
  );
});

type ViewQueues = (side: Side, queue?: number) => void;

export function Diagnostic({
  issue,
  last,
  settings,
  advanced,
  refresh,
  viewQueues,
  activity,
}: {
  issue: Issue;
  last: number | undefined;
  settings: () => void;
  advanced: (() => void) | undefined;
  refresh: () => void;
  viewQueues: ViewQueues;
  activity: (tin?: ClassIndex) => void;
}): ReactElement {
  const { action, queue, side, tin } = issue;
  const share = tin === undefined ? undefined : classShare[tin];
  const link =
    action === 'refresh'
      ? tx('priorities', 'priorityDashboard.refreshSavedSettings')
      : action === 'activity'
        ? tin === undefined
          ? tx('priorities', 'priorityDashboard.viewClassActivity')
          : tx('priorities', 'priorityDashboard.viewActivity', { name: classNames[tin] })
        : action === 'queues'
          ? (queue ?? 0) > 0
            ? tx('priorities', 'priorityDashboard.viewQueue') + String(queue)
            : tx('priorities', 'priorityDashboard.queuesAndProcessors')
          : action === 'advanced' && advanced !== undefined
            ? tx('priorities', 'priorityDashboard.advanced')
            : tx('priorities', 'priorityDashboard.queueSettings');
  return (
    <Note tone="warning" icon={<TriangleAlertIcon />} title={issue.evidence}>
      <div className="flex flex-wrap items-center gap-x-4">
        <Button
          type="button"
          variant="link"
          onClick={
            action === 'refresh'
              ? refresh
              : action === 'activity'
                ? () => {
                    activity(tin);
                  }
                : action === 'queues'
                  ? () => {
                      if (side !== undefined) viewQueues(side, queue);
                    }
                  : action === 'advanced'
                    ? (advanced ?? settings)
                    : settings
          }
        >
          {link}
        </Button>
        <details className="text-xs">
          <summary className="cursor-pointer">{tx('priorities', 'priorityDashboard.why')}</summary>
          <p>
            {action === 'refresh'
              ? tx('priorities', 'priorityDashboard.theClassifierChangedReloadSavedPositionsBefore')
              : action === 'activity'
                ? tx('priorities', 'priorityDashboard.thisClassKeepsItsPriorityForUp') +
                  (share?.words ?? tx('priorities', 'priorityDashboard.aShare')) +
                  tx('priorities', 'priorityDashboard.ofTheLinesSpeedItHasCarried')
                : action === 'queues'
                  ? tx('priorities', 'priorityDashboard.anActiveQueueAveragedOverTwiceIts')
                  : tx('priorities', 'priorityDashboard.checkTheSavedModeAndDownloadWash')}
          </p>
          <p>
            <T
              ns="priorities"
              k="priorityDashboard.lastGoodReading"
              values={{ value: last === undefined ? '—' : clockText(epochSeconds(last), true) }}
            />
          </p>
        </details>
      </div>
    </Note>
  );
}

export function PriorityDashboard({
  visible,
  data,
  readings,
  viewQueues,
  tin,
  select,
}: {
  visible: boolean;
  data: PriorityData;
  readings: PriorityReadings;
  tin: ClassIndex;
  select: (i: ClassIndex) => void;
  viewQueues: ViewQueues;
}): ReactElement | null {
  const { queues, lan } = readings;
  const { lines } = queues;
  const [chosen, choose] = useState<Side>();
  const [solo, isolate] = useState(false);
  // Keep the direction and class selection between views without drawing hidden charts.
  if (!visible) return null;
  const side = chosen ?? busier(lines.Download, lines.Upload);
  if (chosen === undefined && (lines.Download?.latest || lines.Upload?.latest)) choose(side);
  const line = lines[side];
  const reply = restoration(data, lan.status, lines.Download?.source);
  const label = queueLabel(data.sqm, queues, side);
  const visibility = (s: Side) => (side === s ? '' : 'hidden @min-[35rem]:table-cell');
  return (
    <div id="priority-dashboard" className="grid min-w-0 grid-cols-1 gap-4 text-sm">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="font-semibold">{tx('priorities', 'priorityDashboard.cAKEClassesAllDevices')}</h3>
        <Segmented
          label={tx('priorities', 'priorityDashboard.historyDirection')}
          options={directions.map((value) => ({ label: sideLabel(value), value }))}
          value={side}
          onChange={choose}
        />
      </div>
      {directions.some((s) => lines[s]?.mode === 'diffserv4') && (
        <>
          <table className="w-full table-fixed text-right text-xs tabular @min-[40rem]:text-sm">
            <caption className="sr-only">{tx('priorities', 'priorityDashboard.classArrivalsAndActiveAverageWaitsFor')}</caption>
            <thead>
              <tr className="border-b text-muted-foreground [&>th]:py-2 [&>th]:font-medium">
                <th scope="col" className="w-[36%] text-left @min-[35rem]:w-1/4">
                  <T ns="priorities" k="priorityDashboard.classTrend" values={{ side: sideLabel(side) }} />
                </th>
                {directions.flatMap((s) => [
                  <th key={s} scope="col" className={cn(visibility(s), 'wrap-anywhere')}>
                    {sideLabel(s)}
                    <span className="sr-only"> {tx('priorities', 'priorityDashboard.arrivalRate')}</span>
                  </th>,
                  <th key={s + 'wait'} scope="col" className={visibility(s)}>
                    <span className="sr-only">
                      <T ns="priorities" k="priorityDashboard.average" values={{ s: sideLabel(s) }} />
                    </span>
                    {tx('priorities', 'priorityDashboard.wait')}
                  </th>,
                ])}
              </tr>
            </thead>
            <tbody className="divide-y">
              {classOrder.map((i) => {
                return (
                  <tr key={i} className={cn('wrap-anywhere', tin === i && 'bg-primary-subtle text-primary-subtle-foreground')}>
                    <th scope="row" className="text-left font-medium">
                      <button
                        className="flex min-h-12 w-full cursor-pointer flex-wrap items-center gap-x-2 px-1 py-1.5 text-left hover:underline"
                        type="button"
                        id={'priority-tin-' + String(i)}
                        aria-pressed={tin === i}
                        onClick={() => {
                          select(i);
                        }}
                      >
                        <span>{classNames[i]}</span>
                        <span aria-hidden className="w-16 max-w-full">
                          <Trend line={line} i={i} />
                        </span>
                      </button>
                    </th>
                    {directions.flatMap((s) => {
                      const c = queueLabel(data.sqm, queues, s) === 'Diffserv4' ? lines[s]?.latest?.classes[i] : undefined;
                      return [
                        <td key={s} className={visibility(s)}>
                          {arrivalText(c)}
                        </td>,
                        <td key={s + 'wait'} className={visibility(s)}>
                          {c?.waiting === true ? tx('priorities', 'priorityDashboard.waiting') : delayMs(c?.avg)}
                        </td>,
                      ];
                    })}
                  </tr>
                );
              })}
            </tbody>
          </table>
          <p className="text-xs text-muted-foreground">
            {tx('priorities', 'priorityDashboard.ratesIncludeDroppedTrafficWaitShowsThe')}
          </p>
        </>
      )}
      {line && label === 'Diffserv4' && <PriorityPerformance line={line} side={side} tin={tin} solo={solo} isolate={isolate} />}
      {label !== 'Diffserv4' && (
        <div className="grid gap-1 border-y py-5">
          <p className="font-medium">
            {sideLabel(side)} · {label}
          </p>
          {line?.latest?.rate !== undefined && <p className="text-xl font-semibold tabular">{formatBitrate(line.latest.rate)}</p>}
          <p className="text-muted-foreground">
            {line?.mode === undefined || line.mode === 'diffserv4'
              ? tx('priorities', 'priorityDashboard.classHistoryNeedsALiveDiffserv4Reading')
              : isOn(data.form)
                ? tx('priorities', 'priorityDashboard.thisQueueNeedsDiffserv4ToReportTraffic')
                : tx('priorities', 'priorityDashboard.turnOnAutomaticPrioritiesOrCustomRules')}
          </p>
        </div>
      )}
      {line && label !== 'Diffserv4' && line.latest?.rate !== undefined && <LineUse line={line} side={side} />}
      <div className="flex flex-wrap gap-x-5 empty:hidden">
        {directions.map(
          (s) =>
            lines[s] && (
              <Button
                key={s}
                className="h-auto min-h-8 gap-0.5 px-0 text-xs"
                type="button"
                variant="link"
                onClick={() => {
                  viewQueues(s);
                }}
              >
                {tx('priorities', 'priorityDashboard.viewQueuesOf', { side: s })} <ChevronRightIcon />
              </Button>
            ),
        )}
      </div>
      <p className="text-xs text-muted-foreground">
        {tx('priorities', 'priorityCheck.replyPriorities')} {restorationLabel(reply)}
        {reply === 'Configured' && tx('priorities', 'priorityDashboard.kernelStatusUnknown')}
        {tx('priorities', 'priorityDashboard.totalsCoverAllDevices')}
      </p>
    </div>
  );
}
