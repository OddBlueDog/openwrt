// What's behind the figures at MilkGlance's foot: the processor, the memory,
// the temperatures and how quickly the internet answers, from what Home and
// the Processes page already read.
import type { ReactElement, ReactNode } from 'react';
import { Sparkline } from '@/components/charts/sparkline';
import { TimeChart } from '@/components/charts/time-chart';
import { formatShare, type ProcessRow } from '@/components/processes/model';
import { timeTicks } from '@/features/network-quality/chart-data';
import type { Live } from '@/features/network-quality/live';
import { rating, summarize } from '@/features/network-quality/score';
import { ms, pingScale, temperatureLevel } from '@/features/dashboard/model';
import { CpuHistory } from '@/features/dashboard/resources-cards';
import { sensorLabel, slotted, STEP_S, useSensorHistory } from '@/features/dashboard/sensors';
import type { Dashboard } from '@/features/dashboard/use-dashboard';
import { useProcessesLive } from '@/features/processes/use-processes';
import { tx, useT } from '@/i18n';
import { memoryInUse } from '@/lib/api/system';
import { formatBytes, formatPercent } from '@/lib/format';
import { cn } from '@/lib/utils';
import { isCpu } from './model';
import { ViewMore } from './pane';

interface Props {
  d: Dashboard | undefined;
  navigate: () => void;
}
const HOUR = 3600;
/** As many programs as the card has room for: the processor's has its graph as well. */
const TOP = { cpu: 3, memory: 5 };
const wide = (share: number): string => `${String(Math.max(0, Math.min(1, share)) * 100)}%`;
const TONES = { success: 'text-success', warning: 'text-warning', destructive: 'text-destructive' };

function Scroll({ children, name }: { children: ReactNode; name: string }): ReactElement {
  return (
    <div className="mf-glance-scroll flex flex-col gap-3 px-4 pb-1" data-slot={`glance-${name}`}>
      {children}
    </div>
  );
}

/** A chart takes the height the card has spare; on a phone that's nearly the screen, so only some of it. */
function Graph({ children }: { children: ReactNode }): ReactElement {
  return <div className="flex max-h-44 flex-1 flex-col">{children}</div>;
}

/** What a chart shows, and what it comes to. */
function Caption({ children, value }: { children: ReactNode; value?: ReactNode }): ReactElement {
  return (
    <p className="-mb-1.5 flex items-baseline justify-between gap-3 text-xs text-muted-foreground tabular">
      <span className="min-w-0 truncate">{children}</span>
      <span className="shrink-0">{value}</span>
    </p>
  );
}

/** The few programs with the largest share of it, their bars against the first's. */
function TopPrograms({ by }: { by: 'cpu' | 'memory' }): ReactElement | null {
  const t = useT('shell');
  const { snap, error } = useProcessesLive(false);
  if (snap === undefined && error !== undefined) return null;
  const share = (r: ProcessRow): number => r[by] ?? 0;
  const rows = [...(snap?.rows ?? [])]
    .filter((r) => share(r) > 0)
    .sort((a, b) => (share(a) === share(b) ? b.p.rss - a.p.rss : share(b) - share(a)))
    .slice(0, TOP[by]);
  const most = rows[0] === undefined ? 0 : share(rows[0]);
  const known = by === 'memory' ? snap !== undefined : snap?.cpu !== undefined;
  // an idle router: nothing to name
  if (known && rows.length === 0) return null;
  return (
    <section aria-label={t(by === 'cpu' ? 'glance.topCpu' : 'glance.topMemory')}>
      <h3 className="border-b pb-1 text-xs font-semibold">{t(by === 'cpu' ? 'glance.topCpu' : 'glance.topMemory')}</h3>
      {/* as tall before they're known, so nothing moves when they are */}
      <ul className="grid content-start pt-1 text-xs" style={{ minHeight: `${String(TOP[by] * 1.5 + 0.25)}rem` }}>
        {!known ? (
          <li className="text-muted-foreground">{t('glance.checking')}</li>
        ) : (
          rows.map((r) => (
            <li key={r.key} className="grid h-6 grid-cols-[minmax(0,1fr)_5rem_4rem] items-center gap-3">
              <span className="truncate" title={r.name}>
                {r.name}
              </span>
              <span aria-hidden className="h-1.5 overflow-hidden rounded-full bg-muted">
                <span
                  className="block h-full rounded-full bg-chart-1 transition-[width] duration-base"
                  style={{ width: wide(most > 0 ? share(r) / most : 0) }}
                />
              </span>
              <span className="text-right text-muted-foreground tabular">
                {by === 'cpu' ? formatShare(share(r)) : formatBytes(r.p.rss)}
              </span>
            </li>
          ))
        )}
      </ul>
    </section>
  );
}

export function Processor({ d, navigate }: Props): ReactElement {
  return (
    <>
      <Scroll name="cpu">
        {d && (
          <Graph>
            <CpuHistory d={d} core={undefined} />
          </Graph>
        )}
        <TopPrograms by="cpu" />
      </Scroll>
      <ViewMore to="processes" navigate={navigate} />
    </>
  );
}

export function Memory({ d, navigate }: Props): ReactElement {
  const m = d?.info.memory;
  const parts: [label: string, bytes: number, swatch: string][] = m
    ? [
        [tx('dashboard', 'memory.used'), memoryInUse(m), 'bg-chart-1'],
        [tx('dashboard', 'memory.cached'), m.cached ?? 0, 'bg-chart-1/30'],
        [tx('dashboard', 'memory.buffered'), m.buffered, 'bg-chart-1/60'],
        [tx('dashboard', 'memory.free'), m.free, 'border border-muted-foreground'],
      ]
    : [];
  return (
    <>
      <Scroll name="memory">
        {m && m.total > 0 && (
          <div className="flex flex-col gap-2">
            {/* the figures are under it: the rest of the track is what's free */}
            <div aria-hidden className="flex h-2 gap-0.5 overflow-hidden rounded-full bg-muted forced-colors:border">
              {parts.slice(0, 3).map(([label, bytes, swatch]) => (
                <span key={label} className={cn('rounded-full', swatch)} style={{ width: wide(bytes / m.total) }} />
              ))}
            </div>
            <dl className="grid grid-cols-2 gap-x-6 gap-y-1 text-xs">
              {parts.map(([label, bytes, swatch]) => (
                <div key={label} className="flex items-baseline justify-between gap-2">
                  <dt className="flex min-w-0 items-center gap-1.5 text-muted-foreground">
                    <span aria-hidden className={cn('size-2 shrink-0 rounded-full', swatch)} />
                    {label}
                  </dt>
                  <dd className="font-medium whitespace-nowrap tabular">{formatBytes(bytes)}</dd>
                </div>
              ))}
            </dl>
          </div>
        )}
        <TopPrograms by="memory" />
      </Scroll>
      <ViewMore to="processes" navigate={navigate} />
    </>
  );
}
export function Temperatures({ d, navigate }: Props): ReactElement {
  const sensors = d?.stats.temperatures ?? [];
  const history = useSensorHistory(sensors);
  const { data } = history;
  const step = data?.interval ?? STEP_S;
  const slots = Math.round(HOUR / step);
  const to = data?.now ?? 0;
  const from = to - (slots - 1) * step;
  const recorded = data !== undefined && data.samples.length > 0;
  const degrees = (v: number): string => `${v.toFixed(0)} ${tx('dashboard', 'unit.celsius.symbol')}`;
  const read = sensors.map((s) => {
    const values = data === undefined ? [] : slotted(data.samples, s.name, data.now, slots, step);
    const seen = [s.celsius, ...values.filter((v) => v !== undefined)];
    const [low, high] = [Math.min(...seen), Math.max(...seen)];
    // its own range, but never under 10 °C: a steady temperature draws flat
    const span = Math.max(10, high - low);
    return { s, name: d === undefined ? s.name : sensorLabel(s, d), values, low, high, span, floor: (low + high - span) / 2 };
  });
  const cpu = read.find(({ s }) => isCpu(s));
  const shown = ['CPU', tx('dashboard', 'temps.window.hourDescription')].join(' · ');
  const level = cpu === undefined ? 'normal' : temperatureLevel(cpu.s.celsius);
  return (
    <>
      <Scroll name="temperatures">
        {d !== undefined && sensors.length === 0 && (
          <p className="text-sm text-muted-foreground">{tx('dashboard', 'temps.none')}</p>
        )}
        {sensors.length > 0 && !recorded && history.error !== undefined && (
          <p className="text-xs text-muted-foreground">{tx('dashboard', 'temps.notRecorded')}</p>
        )}
        {cpu !== undefined && recorded && (
          <>
            <Caption
              value={
                <>
                  {level !== 'normal' && (
                    <span className={cn('mr-1.5 font-medium', level === 'hot' ? 'text-destructive' : 'text-warning')}>
                      {tx('dashboard', level === 'hot' ? 'temps.hot' : 'temps.warm')}
                    </span>
                  )}
                  {tx('dashboard', 'temperaturesCard.c', { value: cpu.low.toFixed(0), value2: cpu.high.toFixed(0) })}
                </>
              }
            >
              {shown}
            </Caption>
            <Graph>
              <TimeChart
                fill
                portalTooltip
                lines={[
                  {
                    label: 'CPU',
                    color: 'var(--chart-3)',
                    points: cpu.values.map((v, i) => [from + i * step, v ?? null] as const),
                    area: true,
                  },
                ]}
                from={from}
                to={to}
                min={Math.floor(cpu.floor)}
                max={Math.ceil(cpu.floor + cpu.span)}
                step={step}
                format={(v) => `${v.toFixed(0)}°`}
                hoverFormat={(v) => `${v.toFixed(1)} °C`}
                label={shown}
                xLabels={[
                  { t: from, label: tx('dashboard', 'resp.chart.hourAgo') },
                  { t: to, label: tx('dashboard', 'chart.now') },
                ]}
                className="min-h-20"
              />
            </Graph>
          </>
        )}
        <ul className="grid grid-cols-[auto_minmax(0,1fr)_auto] gap-x-3 gap-y-1 text-xs">
          {read
            .filter((r) => r !== cpu || !recorded)
            .map(({ s, name, values, low, high, span, floor }) => (
              <li
                key={s.name}
                className="col-span-3 grid grid-cols-subgrid items-center"
                title={tx('dashboard', 'temperaturesCard.lowestCHighestC', { value: low.toFixed(0), value2: high.toFixed(0) })}
              >
                <span className="text-muted-foreground">{name}</span>
                {recorded ? (
                  <Sparkline
                    values={values.map((v) => (v === undefined ? undefined : v - floor))}
                    max={span}
                    slots={slots}
                    step={step}
                    color="var(--chart-3)"
                    className="h-5 w-full"
                    label={name}
                    format={(v) => `${(v + floor).toFixed(1)} °C`}
                    timeOf={(slot) => from + slot * step}
                  />
                ) : (
                  <span />
                )}
                <span className="text-right font-medium tabular">{degrees(s.celsius)}</span>
              </li>
            ))}
        </ul>
      </Scroll>
      <ViewMore to="system-overview" navigate={navigate} />
    </>
  );
}

export function Responsiveness({
  live,
  score,
  offline = false,
  checking = false,
  unavailable = false,
  navigate,
}: {
  live: Live | undefined;
  score: number | undefined;
  offline?: boolean;
  checking?: boolean;
  unavailable?: boolean;
  navigate: () => void;
}): ReactElement {
  if (live === undefined)
    return (
      <>
        <Scroll name="responsiveness">
          <p className="text-sm text-muted-foreground">
            {offline
              ? tx('dashboard', 'state.offline')
              : checking
                ? tx('shell', 'glance.checking')
                : unavailable
                  ? tx('dashboard', 'glance.unavailable')
                  : tx('dashboard', 'resp.intro')}
          </p>
        </Scroll>
        <ViewMore to="network-quality" navigate={navigate} />
      </>
    );
  const { status, samples } = live;
  const to = status.now;
  const from = to - HOUR;
  const hour = samples.filter((s) => s.t > from);
  const { probes, jitter } = summarize(hour, status.gateway_answers);
  const { top } = pingScale(hour.flatMap((s) => (s.internet === null ? [] : [s.internet])));
  const time = (v: number | undefined): string => (v === undefined ? '—' : ms(v));
  const target = status.targets?.internet;
  const rated = score === undefined ? undefined : rating(score);
  const figures: [label: string, value: string][] = [
    [tx('dashboard', 'resp.typical'), time(probes.internet.typical)],
    [tx('dashboard', 'resp.slowest'), time(probes.internet.worst)],
    [tx('dashboard', 'resp.peak'), time(probes.internet.peak)],
    [tx('dashboard', 'resp.pingLost'), probes.internet.asked > 0 ? formatPercent(probes.internet.loss) : '—'],
    [tx('dashboard', 'resp.jitter'), time(jitter)],
    [tx('dashboard', 'resp.dns'), time(probes.dns.typical)],
  ];
  return (
    <>
      <Scroll name="responsiveness">
        <Caption value={rated && <span className={cn('font-medium', TONES[rated.tone])}>{rated.label}</span>}>
          {target === undefined ? tx('dashboard', 'temps.window.hourDescription') : tx('dashboard', 'resp.target', { target })}
        </Caption>
        <Graph>
          <TimeChart
            fill
            portalTooltip
            lines={[
              {
                label: tx('dashboard', 'tile.responsiveness.spark'),
                color: 'var(--chart-1)',
                points: hour.map((s) => [s.t, s.internet] as const),
                area: true,
              },
            ]}
            from={from}
            to={to}
            max={top}
            step={status.interval ?? 5}
            format={(v) => `${String(Math.round(v))} ms`}
            hoverFormat={ms}
            label={tx('dashboard', 'responsivenessCard.pingOverTheLastHourTypicallyLost', {
              value: time(probes.internet.typical),
              value2: formatPercent(probes.internet.loss),
            })}
            xLabels={[
              { t: from, label: tx('dashboard', 'resp.chart.hourAgo') },
              ...timeTicks(from, to).filter((t) => t.t - from > 900 && to - t.t > 900),
              { t: to, label: tx('dashboard', 'chart.now') },
            ]}
            marks={[
              {
                label: tx('dashboard', 'resp.pingLost'),
                color: 'var(--destructive)',
                times: hour.filter((s) => s.internet === null).map((s) => s.t),
              },
            ]}
            className="min-h-20"
          />
        </Graph>
        <dl className="grid grid-cols-3 gap-x-3 gap-y-2">
          {figures.map(([label, value]) => (
            <div key={label} className="min-w-0">
              <dt className="truncate text-xs text-muted-foreground" title={label}>
                {label}
              </dt>
              <dd className="text-sm font-semibold tabular">{value}</dd>
            </div>
          ))}
        </dl>
      </Scroll>
      <ViewMore to="network-quality" navigate={navigate} />
    </>
  );
}
