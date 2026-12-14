// The router's processor and memory: each core's use now, the load average
// and the last two minutes, with the process list a click away; memory in
// use with its buffers and cache beside it.
import { type ReactElement, useState } from 'react';
import { seriesDash } from '@/components/charts/series';
import { SeriesSwatch } from '@/components/charts/series-swatch';
import { TimeChart } from '@/components/charts/time-chart';
import { ProcessesButton } from '@/components/processes/processes-sheet';
import { Progress } from '@/components/ui/progress';
import { memoryInUse } from '@/lib/api/system';
import { formatBytes, formatPercent } from '@/lib/format';
import { cn } from '@/lib/utils';
import { agoLabels, CORE_BUSY } from './model';
import { CoreRings } from './core-rings';
import { AVERAGE_COLOR, coreColor, cpuLines, cpuScale } from './cpu';
import { type Dashboard, HISTORY, POLL_MS } from './use-dashboard';
import { Widget } from './widget';
import { useWidgetInfo } from './widget-info';

const SPAN_S = (HISTORY * POLL_MS) / 1000;

/** The card and the compact tile share the same readings and hover. */
export function CpuHistory({ d, bare = false, core }: { d: Dashboard; bare?: boolean; core: number | undefined }): ReactElement {
  const to = d.history.at(-1)?.t ?? 0;
  const from = to - SPAN_S + POLL_MS / 1000;
  const lines = cpuLines(d);
  return (
    <TimeChart
      fill
      bare={bare}
      portalTooltip
      lines={lines}
      highlight={core}
      from={from}
      to={to}
      max={cpuScale(lines)}
      step={POLL_MS / 1000}
      format={formatPercent}
      hoverFormat={(v) => `${String(Math.round(v * 1000) / 10)}%`}
      label={`CPU use over the last ${String(SPAN_S / 60)} minutes${lines.length > 1 ? ', average and each core' : ''}`}
      xLabels={agoLabels(from, to, `${String(SPAN_S / 60)} min`)}
      className={bare ? 'min-h-6 overflow-hidden rounded-b-[calc(var(--mf-radius-xl)-1px)]' : 'min-h-24 @sm:min-h-16'}
    />
  );
}

export function CpuCard({ d }: { d: Dashboard }): ReactElement {
  const [core, setCore] = useState<number>();
  // one row tall: the figures, each core as a ring, and the graph; each core's bar needs two
  const tall = useWidgetInfo().size.h === 2;
  const load = d.info.load.map((l) => (l / 65536).toFixed(2));
  const multi = d.cores.length > 1;

  return (
    <Widget
      status={multi ? `${String(d.cores.length)} cores` : undefined}
      aside={<ProcessesButton look="widget" />}
      className={cn(!tall && 'gap-3 py-4')}
    >
      <div className={cn('flex flex-1 flex-col px-5', tall ? 'gap-4' : 'gap-2')}>
        <div className="flex flex-wrap items-end justify-between gap-x-3 gap-y-2">
          <div className="flex flex-col">
            <span className="flex items-center gap-1.5 text-xs text-muted-foreground">
              {multi ? (
                <>
                  <SeriesSwatch color={AVERAGE_COLOR} />
                  Average now
                </>
              ) : (
                'In use now'
              )}
            </span>
            <span className="text-3xl font-semibold tracking-tight tabular">
              {d.cpu === undefined ? '—' : formatPercent(d.cpu)}
            </span>
          </div>
          {tall || !multi ? (
            <dl className="flex flex-col @xs:items-end @xs:text-right">
              <dt className="text-xs text-muted-foreground">Load, 1 · 5 · 15 min</dt>
              <dd className="text-sm font-medium tabular">{load.join(' · ')}</dd>
            </dl>
          ) : (
            // one row tall: each core as a ring beside the total, the load on a line under them
            <CoreRings cores={d.cores} onHighlight={setCore} />
          )}
        </div>
        {!tall && multi && (
          <p data-fit className="text-xs text-muted-foreground tabular">
            Load {load.join(' · ')} (1, 5 and 15 min)
          </p>
        )}
        {tall && multi && (
          <ul className="flex flex-col gap-1.5" aria-label="Each core">
            {d.cores.map((c, i) => {
              const name = `Core ${String(i + 1)}`;
              const color = coreColor(i);
              const busy = c !== null && c >= CORE_BUSY;
              return (
                <li
                  key={i}
                  className="grid grid-cols-[auto_minmax(0,1fr)_2.75rem] items-center gap-2 text-sm tabular"
                  onPointerEnter={() => {
                    setCore(i);
                  }}
                  onPointerLeave={() => {
                    setCore(undefined);
                  }}
                >
                  <span className="flex items-center gap-1 whitespace-nowrap text-muted-foreground" aria-hidden="true">
                    <SeriesSwatch color={color} dash={seriesDash(color, 2)} />
                    {name}
                  </span>
                  {c === null ? (
                    <span className="h-2 rounded-full bg-muted">
                      <span className="sr-only">{name} has no reading</span>
                    </span>
                  ) : (
                    <Progress
                      value={c * 100}
                      aria-label={name}
                      style={{ color }}
                      indicatorClassName={busy ? 'bg-warning' : 'bg-current'}
                    />
                  )}
                  <span className={cn('text-right font-medium', busy && 'text-warning')}>
                    {c === null ? '—' : formatPercent(c)}
                  </span>
                </li>
              );
            })}
          </ul>
        )}
        <CpuHistory d={d} core={core} />
      </div>
    </Widget>
  );
}

/** The memory widget's parts, in the track's order: each one's share, its swatch and its words. */
const MEMORY_PARTS = [
  { key: 'used', label: 'In use', swatch: 'bg-chart-1' },
  { key: 'buffered', label: 'Buffered', swatch: 'bg-chart-1/60' },
  { key: 'cached', label: 'Cached', swatch: 'bg-chart-1/30' },
] as const;

export function MemoryCard({ d }: { d: Dashboard }): ReactElement {
  const mem = d.info.memory;
  const amounts = { used: memoryInUse(mem), buffered: mem.buffered, cached: mem.cached ?? 0 };
  const share = (n: number): number => (mem.total > 0 ? Math.max(0, Math.min(1, n / mem.total)) * 100 : 0);

  return (
    <Widget>
      <div className="flex flex-1 flex-col gap-3 px-5">
        <div className="flex flex-col">
          {/* the figure is the track's first part, so it carries that part's swatch instead of a row of its own */}
          <span className="flex items-center gap-2 text-xs text-muted-foreground">
            <span className={cn('size-2 shrink-0 rounded-full', MEMORY_PARTS[0].swatch)} aria-hidden="true" />
            In use
          </span>
          <span className="text-3xl font-semibold tracking-tight tabular">{formatPercent(amounts.used / mem.total)}</span>
          <span className="text-sm text-muted-foreground tabular">
            <span className="whitespace-nowrap">{formatBytes(amounts.used)}</span> of{' '}
            <span className="whitespace-nowrap">{formatBytes(mem.total)}</span>
          </span>
        </div>
        {/* in use, then buffers and cache, on one track (the rest is free), at the widget's foot however tall its cell */}
        <div className="mt-auto flex flex-col gap-3">
          <div
            role="img"
            aria-label={`${formatBytes(amounts.used)} in use, ${formatBytes(amounts.buffered)} buffered and ${formatBytes(amounts.cached)} cached, of ${formatBytes(mem.total)}`}
            className="flex h-2 gap-0.5 overflow-hidden rounded-full bg-muted forced-colors:border"
          >
            {MEMORY_PARTS.map((p) => (
              <div key={p.key} className={cn('rounded-full', p.swatch)} style={{ width: `${String(share(amounts[p.key]))}%` }} />
            ))}
          </div>
          <dl className="flex flex-col gap-1.5 text-sm">
            {/* in use is the figure above: buffers and cache both fit in a one-row cell, free and the note when there's room */}
            {MEMORY_PARTS.slice(1).map((p) => (
              <div key={p.key} data-fit className="flex items-baseline justify-between gap-3">
                <dt className="flex items-center gap-2 text-muted-foreground">
                  <span className={cn('size-2 shrink-0 rounded-full', p.swatch)} aria-hidden="true" />
                  {p.label}
                </dt>
                <dd className="font-medium tabular">{formatBytes(amounts[p.key])}</dd>
              </div>
            ))}
            <div data-fit className="flex items-baseline justify-between gap-3">
              <dt className="flex items-center gap-2 text-muted-foreground">
                <span className="size-2 shrink-0 rounded-full border border-muted-foreground" aria-hidden="true" />
                Free
              </dt>
              <dd className="font-medium tabular">{formatBytes(mem.free)}</dd>
            </div>
          </dl>
          <p data-fit className="text-xs text-muted-foreground">
            Buffers and cache aren’t counted as in use: Linux frees them whenever they’re needed.
          </p>
        </div>
      </div>
    </Widget>
  );
}
