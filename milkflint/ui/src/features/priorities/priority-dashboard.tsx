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
import { colors, classNames, classOrder, directions, type ClassIndex, type Side } from '../sqm/priority-classes';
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
      ? 'Refresh saved settings'
      : action === 'activity'
        ? 'View ' + (tin === undefined ? 'class' : classNames[tin]) + ' activity'
        : action === 'queues'
          ? (queue ?? 0) > 0
            ? 'View queue ' + String(queue)
            : 'Queues and processors'
          : action === 'advanced' && advanced !== undefined
            ? 'Advanced'
            : 'Queue settings';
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
          <summary className="cursor-pointer">Why?</summary>
          <p>
            {action === 'refresh'
              ? 'The classifier changed. Reload saved positions before associating counters. Your edits are kept.'
              : action === 'activity'
                ? 'This class keeps its priority for up to ' +
                  (share?.words ?? 'a share') +
                  ' of the line’s speed. It has carried more than that for ten seconds, and the extra gives way to other traffic. Check for a rule that matches more than you meant, or move heavy traffic such as video and downloads to a lower priority.'
                : action === 'queues'
                  ? 'An active queue averaged over twice its own target in three consecutive busy readings. This is advisory. Other traffic on that queue does not establish a cause.'
                  : 'Check the saved mode and download wash in Smart Queue. Allow time for the queues to restart.'}
          </p>
          <p>Last good reading · {last === undefined ? '—' : clockText(epochSeconds(last), true)}</p>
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
        <h3 className="font-semibold">CAKE classes · All devices</h3>
        <Segmented
          label="History direction"
          options={directions.map((value) => ({ label: value, value }))}
          value={side}
          onChange={choose}
        />
      </div>
      {directions.some((s) => lines[s]?.mode === 'diffserv4') && (
        <>
          <table className="w-full table-fixed text-right text-xs tabular @min-[40rem]:text-sm">
            <caption className="sr-only">Class arrivals and active average waits for all devices</caption>
            <thead>
              <tr className="border-b text-muted-foreground [&>th]:py-2 [&>th]:font-medium">
                <th scope="col" className="w-[36%] text-left @min-[35rem]:w-1/4">
                  Class · {side} trend
                </th>
                {directions.flatMap((s) => [
                  <th key={s} scope="col" className={cn(visibility(s), 'wrap-anywhere')}>
                    {s}
                    <span className="sr-only"> arrival rate</span>
                  </th>,
                  <th key={s + 'wait'} scope="col" className={visibility(s)}>
                    <span className="sr-only">{s} average </span>Wait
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
                          {c?.waiting === true ? 'Waiting' : delayMs(c?.avg)}
                        </td>,
                      ];
                    })}
                  </tr>
                );
              })}
            </tbody>
          </table>
          <p className="text-xs text-muted-foreground">
            Rates include dropped traffic. Wait shows the highest active queue average.
          </p>
        </>
      )}
      {line && label === 'Diffserv4' && <PriorityPerformance line={line} side={side} tin={tin} solo={solo} isolate={isolate} />}
      {label !== 'Diffserv4' && (
        <div className="grid gap-1 border-y py-5">
          <p className="font-medium">
            {side} · {label}
          </p>
          {line?.latest?.rate !== undefined && <p className="text-xl font-semibold tabular">{formatBitrate(line.latest.rate)}</p>}
          <p className="text-muted-foreground">
            {line?.mode === undefined || line.mode === 'diffserv4'
              ? 'Class history needs a live Diffserv4 reading.'
              : isOn(data.form)
                ? 'This queue needs Diffserv4 to report traffic by class. Check the queue settings.'
                : 'Turn on automatic priorities or custom rules to see traffic by class.'}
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
                View {s.toLowerCase()} queues <ChevronRightIcon />
              </Button>
            ),
        )}
      </div>
      <p className="text-xs text-muted-foreground">
        Reply priorities · {reply}
        {reply === 'Configured' && ' (kernel status unknown)'}. Totals cover all devices.
      </p>
    </div>
  );
}
