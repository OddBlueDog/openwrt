import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// The traffic map's words and figures: the internet and how far away it is,
// how full each way of the line is, and what the router's doing about it.
// Each says a little on the map and the rest to whoever points at it.
import { Link } from '@tanstack/react-router';
import { ArrowDownIcon, ArrowUpIcon } from 'lucide-react';
import type { ReactElement, ReactNode } from 'react';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';
import { formatBitrate, formatBitrateOf, formatNumber, formatPercent } from '@/lib/format';
import { pageLink } from '@/lib/router';
import { cn } from '@/lib/utils';
import type { Glance } from '../glance';
import { CORE_BUSY, ms } from '../model';
import type { Dashboard } from '../use-dashboard';
import { Dot, Way } from '../widget';
import { type Away, type LineWords, measures, type QueueNow, serverName, SLOWED_S } from './figures';
import { coreWords, STONE_BOX } from './front';
import type { MapLayout } from './geometry';
import { LINE_BUSY, type Uses } from './model';

const FOCUS = 'rounded-md focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring';

/** A tooltip's list of figures, after a sentence that says what they are. */
function Figures({
  title,
  children,
  rows,
}: {
  title: string;
  children?: ReactNode;
  rows: readonly (readonly [label: string, value: string | undefined])[];
}): ReactElement {
  const known = rows.filter((r): r is readonly [string, string] => r[1] !== undefined);
  return (
    <>
      <p className="font-medium">{title}</p>
      {children !== undefined && <p className="mt-0.5 opacity-80">{children}</p>}
      {known.length > 0 && (
        <dl className="mt-1.5 grid grid-cols-[auto_auto] gap-x-6 gap-y-0.5 tabular">
          {known.map(([label, value]) => (
            <div key={label} className="contents">
              <dt className="opacity-70">{label}</dt>
              <dd className="text-right">{value}</dd>
            </div>
          ))}
        </dl>
      )}
    </>
  );
}

/** The map's two colours. */
const WAY_INK = { down: 'text-chart-2', up: 'text-chart-1' } as const;

const time = (v: number | undefined): string | undefined => (v === undefined ? undefined : ms(v));

/** The ball and the words under it: the way to the internet's page, and how long it takes to answer. */
export function InternetPlace({
  layout,
  way,
  away,
  unmeasured,
}: {
  layout: MapLayout;
  way: Glance;
  /** Undefined while Network Quality doesn't measure it, and in access point mode. */
  away: Away | undefined;
  /** Network Quality is off, as far as is known. */
  unmeasured: boolean;
}): ReactElement {
  const { x, y, w, h } = layout.internet;
  const online = way.tone === 'success';
  const now = online ? away?.now : undefined;
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Link
          {...pageLink(way.route)}
          style={{ left: x, top: y - h / 2, width: w, height: h }}
          className={cn('group absolute flex flex-col items-center justify-end text-center', FOCUS)}
        >
          <span className="max-w-full truncate text-sm font-medium underline-offset-4 group-hover:underline">{way.title}</span>
          {now === undefined ? (
            <span className="flex items-center gap-1.5 text-xs text-muted-foreground">
              <Dot tone={way.tone ?? 'off'} /> {way.value}
            </span>
          ) : (
            <span className="text-xs text-muted-foreground tabular">
              <span className={cn((away?.late ?? 0) > 0.15 && 'font-medium text-warning')}>{ms(now)}</span>{' '}
              {tx('dashboard', 'details.away')}
            </span>
          )}
        </Link>
      </TooltipTrigger>
      <TooltipContent side="bottom" className="text-pretty">
        {away === undefined ? (
          <Figures title={`${way.title}: ${way.value}`} rows={[]}>
            {way.route === 'internet' && online && unmeasured
              ? tx('dashboard', 'details.turnOnNetworkQualityToSeeHow')
              : undefined}
          </Figures>
        ) : (
          <Figures
            title={
              away.target === undefined
                ? tx('dashboard', 'details.thereAndBack')
                : tx('dashboard', 'details.thereAndBackTo', { value: serverName(away.target) })
            }
            rows={[
              [
                tx('dashboard', 'chart.now'),
                online
                  ? (time(away.now) ?? (away.waiting ? tx('dashboard', 'resp.measuring') : tx('dashboard', 'details.noAnswer')))
                  : tx('dashboard', 'state.offline'),
              ],
              [tx('dashboard', 'details.usually'), time(away.typical)],
              [tx('dashboard', 'resp.slowest'), time(away.slowest)],
              [tx('dashboard', 'details.slowest'), time(away.peak)],
              [tx('dashboard', 'resp.jitter'), time(away.jitter)],
              [tx('dashboard', 'resp.pingLost'), away.lost === undefined ? undefined : formatPercent(away.lost)],
              [tx('dashboard', 'resp.dns'), time(away.dns)],
            ]}
          >
            {tx('dashboard', 'details.networkQualityPingsItEveryFewSeconds')}
          </Figures>
        )}
      </TooltipContent>
    </Tooltip>
  );
}

/** A line shorter than this has no room for what it can carry beside what it does, px: pointing at it says that. */
const OF_W = 124;

/** Over and under the two tubes: what each way carries, of what it can. */
export function LineLabels({
  layout,
  line,
  uses,
  busiest,
  onLineSpeed,
}: {
  layout: MapLayout;
  line: { down: number | undefined; up: number | undefined };
  uses: Uses;
  /** The most each way carried in the last hour, bit/s. */
  busiest: { down: number; up: number };
  onLineSpeed: () => void;
}): ReactElement {
  const label = (dir: 'down' | 'up'): ReactElement | null => {
    const rate = line[dir];
    if (rate === undefined) return null;
    const use = uses[dir];
    const name = dir === 'down' ? tx('dashboard', 'tile.internet.spark') : tx('dashboard', 'sqm.upload');
    const Arrow = dir === 'down' ? ArrowDownIcon : ArrowUpIcon;
    const says = (
      <>
        <span className={layout.kind === 'narrow' ? 'sr-only' : 'block truncate text-sm/4 font-medium'}>{name} </span>
        <span
          className={cn(
            'block truncate text-xs tabular',
            use === undefined
              ? 'text-muted-foreground'
              : cn(
                  'underline decoration-muted-foreground/50 decoration-dotted underline-offset-4',
                  use.share >= LINE_BUSY ? 'font-medium text-warning' : 'text-muted-foreground',
                ),
          )}
        >
          {layout.kind === 'narrow' && (
            <Arrow aria-hidden="true" className={cn('mr-1 inline size-[1em] align-[-0.125em]', WAY_INK[dir])} />
          )}
          {use === undefined ? (
            formatBitrate(rate)
          ) : layout.line.w < OF_W ? (
            <>
              {formatBitrate(use.rate)}
              <span className="sr-only">
                {' '}
                <T ns="dashboard" k="internetDetailsCard.of" values={{ value: formatBitrate(use.limit) }} />
              </span>
            </>
          ) : (
            formatBitrateOf(use.rate, use.limit)
          )}
        </span>
      </>
    );
    const style = { left: layout.line.x, top: layout.line[dir], maxWidth: layout.line.w };
    if (use === undefined)
      return (
        <p key={dir} className="absolute" style={style}>
          {says}
        </p>
      );
    return (
      <Tooltip key={dir}>
        <TooltipTrigger
          type="button"
          aria-haspopup="dialog"
          onClick={onLineSpeed}
          style={style}
          className={cn('absolute cursor-pointer text-left', FOCUS)}
        >
          {says}
          <span className="sr-only">{tx('dashboard', 'details.changeTheLineSpeed')}</span>
        </TooltipTrigger>
        <TooltipContent side={dir === 'down' ? 'top' : 'bottom'} className="text-pretty">
          <Figures
            title={tx('dashboard', 'details.full', {
              name,
              value: use.share < 0.01 ? tx('dashboard', 'details.under1') : formatPercent(use.share),
            })}
            rows={[
              [tx('dashboard', 'chart.now'), formatBitrate(use.rate)],
              [tx('dashboard', 'details.busiestLastHour'), formatBitrate(busiest[dir])],
              [tx('dashboard', 'details.canCarry'), formatBitrate(use.limit)],
            ]}
          >
            {tx('dashboard', 'details.pressToChangeTheLinesSpeed')}
          </Figures>
        </TooltipContent>
      </Tooltip>
    );
  };
  return (
    <>
      {label('down')}
      {label('up')}
    </>
  );
}

/** Round the stone, by its struck edges: how busy each core is. */
export function CoreWords({ layout, cores }: { layout: MapLayout; cores: Dashboard['cores'] }): ReactElement | null {
  if (!layout.coreWords || cores.length < 2 || cores.length > 4) return null;
  const { x, y, size } = layout.stone;
  const scale = size / STONE_BOX;
  return (
    // the processor's figure says the same to a screen reader
    <div aria-hidden="true">
      {coreWords(cores.length).map((at, i) => {
        const busy = cores[i] ?? undefined;
        return (
          <p
            key={at.x + at.y}
            className="absolute w-16 -translate-1/2 text-center text-xs/4 tabular"
            style={{ left: x + at.x * scale, top: y + at.y * scale }}
          >
            <span className={cn('font-medium', busy !== undefined && busy >= CORE_BUSY && 'text-warning')}>
              {busy === undefined ? '—' : formatPercent(busy)}
            </span>
            <br />
            <span className="text-muted-foreground">
              {tx('dashboard', 'details.core')} {i + 1}
            </span>
          </p>
        );
      })}
    </div>
  );
}

/** One of the three figures under the stone; `tight` on one line, where there's little room. */
function Stat({
  label,
  value,
  tight,
  warn = false,
  children,
}: {
  label: string;
  value: string;
  tight: boolean;
  warn?: boolean;
  children: ReactNode;
}): ReactElement {
  return (
    <Tooltip>
      <TooltipTrigger
        className={cn('flex cursor-default whitespace-nowrap', tight ? 'gap-1 text-xs' : 'flex-col items-center', FOCUS)}
      >
        <span className="text-xs text-muted-foreground">{label} </span>
        <span className={cn('tabular', tight ? 'font-medium' : 'text-lg/6 font-semibold', warn && 'text-warning')}>{value}</span>
      </TooltipTrigger>
      <TooltipContent side="bottom" className="text-pretty">
        {children}
      </TooltipContent>
    </Tooltip>
  );
}

/** A wait worth a warning, ms: a call notices about here. */
const LONG_WAIT_MS = 40;
/** From here a wait is there to be explained, ms: one answer is always a little later than another. */
const SOME_WAIT_MS = 5;
const wait = (v: number): string =>
  v < 1 ? tx('dashboard', 'details.under1Ms') : tx('network-quality', 'unit.ms', { value: formatNumber(v) });

/** Under the stone (beside the stem when narrow): how the line is doing, and the router. */
export function RouterWords({
  layout,
  d,
  ap,
  online,
  devices,
  words,
  uses,
  queue,
  away,
  average,
  slowed,
  onLineSpeed,
}: {
  layout: MapLayout;
  d: Dashboard;
  ap: boolean;
  online: boolean;
  devices: number;
  words: LineWords;
  uses: Uses;
  queue: QueueNow;
  away: Away | undefined;
  /** The processor's cores together, 0 to 1. */
  average: number | undefined;
  /** Packets Smart Queue dropped or marked in the last seconds. */
  slowed: number | undefined;
  onLineSpeed: () => void;
}): ReactElement {
  const { words: at, kind } = layout;
  const tight = kind === 'narrow';
  const asks = online && !ap && uses.down === undefined && uses.up === undefined;
  const over = away?.now === undefined || away.typical === undefined ? undefined : Math.max(0, away.now - away.typical);
  // Smart Queue measures its own; without it only the pings tell
  const extra = !online || ap ? undefined : queue.on === true ? queue.waitMs : over;
  const [title, detail]: [string, string | undefined] = ap
    ? [tx('dashboard', 'details.thisAccessPoint'), tx('dashboard', 'details.onItsWiFi', { count: devices })]
    : online
      ? [words.title, words.detail]
      : [tx('dashboard', 'details.yourRouter'), tx('dashboard', 'details.noInternet')];
  const each = (direction: boolean, what: 'avgDelayUs' | 'peakDelayUs'): string | undefined => {
    const c = d.cake.find((q) => q.download === direction);
    // a quiet way keeps the last delays it measured: they say nothing of now
    if (c === undefined || measures(c) !== true)
      return c === undefined || what === 'peakDelayUs' ? undefined : tx('dashboard', 'details.quiet');
    const us = c[what];
    return us === undefined ? undefined : ms(us / 1000);
  };
  return (
    <div
      className={cn('absolute flex flex-col', tight ? 'items-start' : 'items-center text-center')}
      style={{ left: at.x, top: at.y, width: at.w }}
    >
      {asks ? (
        <button
          type="button"
          aria-haspopup="dialog"
          onClick={onLineSpeed}
          className={cn(
            'cursor-pointer text-sm font-medium underline decoration-muted-foreground/50 decoration-dotted underline-offset-4',
            FOCUS,
          )}
        >
          {tx('dashboard', 'details.setYourLineSpeed')}
        </button>
      ) : (
        <p className={cn('max-w-full truncate text-sm font-semibold', words.busy && online && !ap && 'text-warning')}>{title}</p>
      )}
      {(!tight || ap || !online) && (asks || detail !== undefined) && (
        <p className="line-clamp-2 text-xs text-pretty text-muted-foreground tabular">
          {asks ? tx('dashboard', 'details.toSeeHowFullItIs') : detail}
        </p>
      )}
      <div className={cn('flex justify-center', tight ? 'flex-wrap gap-x-3' : 'mt-2 gap-x-5')}>
        {average !== undefined && (
          <Stat label={tight ? 'CPU' : tx('dashboard', 'details.processor')} value={formatPercent(average)} tight={tight}>
            <Figures
              title={tx('dashboard', 'details.theRoutersProcessor')}
              rows={d.cores.map(
                (c, i) => [tx('dashboard', 'cpu.core2', { value: String(i + 1) }), c === null ? '—' : formatPercent(c)] as const,
              )}
            >
              {tx('dashboard', 'details.allItsCoresTogetherEachEdgeOf')}
            </Figures>
          </Stat>
        )}
        {extra !== undefined && (
          <Stat label={tx('dashboard', 'details.extraWait')} value={wait(extra)} tight={tight} warn={extra >= LONG_WAIT_MS}>
            {queue.on === true ? (
              <Figures
                title={tx('dashboard', 'details.howLongSmartQueueHoldsTraffic')}
                rows={[
                  [tx('dashboard', 'details.downloadOnAverage'), each(true, 'avgDelayUs')],
                  [tx('dashboard', 'details.downloadAtMost'), each(true, 'peakDelayUs')],
                  [tx('dashboard', 'details.uploadOnAverage'), each(false, 'avgDelayUs')],
                  [tx('dashboard', 'details.uploadAtMost'), each(false, 'peakDelayUs')],
                ]}
              >
                {tx('dashboard', 'details.whatAFullLineAddsToEvery')}
              </Figures>
            ) : (
              <Figures
                title={tx('dashboard', 'details.longerThanUsualToTheInternetAnd')}
                rows={[
                  [tx('dashboard', 'chart.now'), time(away?.now)],
                  [tx('dashboard', 'details.usually'), time(away?.typical)],
                ]}
              >
                {words.busy
                  ? tx('dashboard', 'details.whatAFullLineAddsToEvery2', {
                      value: queue.on === false ? tx('dashboard', 'details.smartQueueWouldKeepItShort') : '',
                    })
                  : tx('dashboard', 'details.howMuchLaterTheAnswerComesThan', {
                      value:
                        uses.down === undefined || uses.up === undefined || extra < SOME_WAIT_MS
                          ? ''
                          : tx('dashboard', 'details.theLineIsntFullTheWaitIs'),
                    })}
              </Figures>
            )}
          </Stat>
        )}
        {queue.on === true && online && slowed !== undefined && (
          <Stat
            label={
              tight ? tx('dashboard', 'details.slowed') : tx('dashboard', 'details.slowedLastS', { SLOWED_S: String(SLOWED_S) })
            }
            value={slowed === 0 ? tx('dashboard', 'tile.temperature.none') : formatNumber(slowed)}
            tight={tight}
          >
            <Figures
              title={tx('dashboard', 'details.packetsTurnedBackInTheLastSeconds', { SLOWED_S: String(SLOWED_S) })}
              rows={[]}
            >
              {tx('dashboard', 'details.smartQueueDropsOrMarksAFew')}
            </Figures>
          </Stat>
        )}
      </div>
    </div>
  );
}

/** What the picture's colours and shapes mean. */
export function Legend({ queue }: { queue: boolean | undefined }): ReactElement {
  return (
    <ul
      aria-label={tx('dashboard', 'details.whatTheColoursMean')}
      className="hidden items-center gap-4 text-sm text-muted-foreground @5xl:flex"
    >
      <li className="flex items-center gap-1.5">
        <span aria-hidden="true" className="size-2.5 rounded-full bg-chart-2" /> {tx('dashboard', 'tile.internet.spark')}
      </li>
      <li className="flex items-center gap-1.5">
        <span aria-hidden="true" className="size-2.5 rounded-full bg-chart-1" /> {tx('dashboard', 'sqm.upload')}
      </li>
      <li>
        <Tooltip>
          <TooltipTrigger className={cn('flex cursor-default items-center gap-1.5', FOCUS)}>
            <span aria-hidden="true" className="size-2.5 rounded-full border-2 border-chart-3" />{' '}
            {queue === true ? tx('dashboard', 'details.lightTrafficFirst') : tx('dashboard', 'details.lightTraffic')}
          </TooltipTrigger>
          <TooltipContent side="bottom" className="max-w-xs text-pretty">
            {tx('dashboard', 'details.aDeviceThatUsesLittleRightNow')}{' '}
            {queue === true && tx('dashboard', 'details.smartQueueLetsItPastTheBig')}
            {queue === false && tx('dashboard', 'details.withoutSmartQueueItWaitsInLine')}
          </TooltipContent>
        </Tooltip>
      </li>
    </ul>
  );
}

/** Down or up, in the map's colour for it. */
export function InkWay({ dir }: { dir: 'down' | 'up' }): ReactElement {
  return <Way dir={dir} className={WAY_INK[dir]} />;
}
