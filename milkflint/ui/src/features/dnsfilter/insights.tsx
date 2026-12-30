import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// What the filter is doing, as the AdGuard Home page shows its own:
// lookups and blocked every five minutes over the last day (by the hour from
// an older router), the busiest names and
// devices, and the last lookups, each under its heading and as far as each
// switch keeps them. Kept in the router's memory only. Home's Filtered Milk
// lookups widget draws the same chart (LookupsBody), with the busiest as
// AdGuard Home's widget lists them (BusiestLists).
import { useSuspenseQuery } from '@tanstack/react-query';
import { BarChart3Icon, EraserIcon } from 'lucide-react';
import { type ReactElement, type ReactNode, useId, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { LookupsChart } from '@/components/charts/lookups-chart';
import { clockText } from '@/components/charts/time-axis';
import { type Column, DataTable, ShowMore } from '@/components/data-table';
import { Ranked, RankedLists } from '@/components/ranked-list';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Segmented } from '@/components/ui/segmented';
import { formatNumber } from '@/lib/format';
import { type Live, useLive } from '@/lib/query/use-live';
import { agoLabels } from '../dashboard/model';
import { clearFigures, type LastLookup, type TopList, type TopRow } from './api';
import { outcomeText, toForm, tookText, typeName } from './model';
import { type Lookups, dnsFilterQueries, useFilterWrite, useHousehold, useLookups } from './queries';
import { useAppName } from '../device-control/queries';

const TOP_LABELS: Record<TopList, string> = {
  get blocked(): string {
    return tx('dnsfilter', 'insights.mostBlocked');
  },
  get allowed(): string {
    return tx('dnsfilter', 'insights.mostAsked');
  },
  get devices(): string {
    return tx('dnsfilter', 'insights.devices');
  },
};

/** Rows a table shows at a time. */
const PAGE = 50;

/** The most last lookups the front keeps. */
const KEPT_MOST = 2000;

/** Where its switches are, for a part that is off. */
const switchesText = (): string => tx('dnsfilter', 'insights.turnItOnUnderUpdatesAndWhat');

export function Insights(): ReactElement {
  const { data } = useSuspenseQuery(dnsFilterQueries.settings());
  const saved = toForm(data.sections, data.catalog);
  const names = new Map(data.catalog.lists.map((l) => [l.id, l.name]));
  const write = useFilterWrite();
  return (
    <Card>
      <CardHeading
        icon={BarChart3Icon}
        title={tx('dnsfilter', 'insights.whatItIsDoing')}
        description={tx('dnsfilter', 'insights.theLastDayKeptInTheRouters')}
        action={
          <Button
            size="sm"
            variant="outline"
            disabled={write.isPending}
            onClick={() => {
              write.mutate(clearFigures);
            }}
          >
            <EraserIcon /> {tx('dnsfilter', 'insights.clear')}
          </Button>
        }
      />
      <CardContent className="flex flex-col gap-8">
        {saved.stats ? (
          <LookupsPart />
        ) : (
          <Part title={tx('dnsfilter', 'insights.lookupsAndBlocked')}>
            <Off what={tx('dnsfilter', 'page.countLookups')} />
          </Part>
        )}
        <Part title={tx('dnsfilter', 'insights.busiest')}>
          {saved.statsNames ? <Busiest /> : <Off what={tx('dnsfilter', 'page.keepTheBusiestNamesAndDevices')} />}
        </Part>
        <Part title={tx('dnsfilter', 'insights.theLastLookups')}>
          {saved.recent ? (
            <LastLookups listName={(id) => names.get(id) ?? id} />
          ) : (
            <Off what={tx('dnsfilter', 'page.keepTheLastLookups')} />
          )}
        </Part>
      </CardContent>
    </Card>
  );
}

/** A part of the card under its own heading. */
function Part({ title, children }: { title: string; children: ReactNode }): ReactElement {
  const id = useId();
  return (
    <section aria-labelledby={id} className="flex min-w-0 flex-col gap-3">
      <h3 id={id} className="text-sm font-medium">
        {title}
      </h3>
      {children}
    </section>
  );
}

function Off({ what }: { what: string }): ReactElement {
  return (
    <p className="text-sm text-muted-foreground">
      <T ns="dnsfilter" k="insights.isOff" values={{ what, SWITCHES: switchesText() }} />
    </p>
  );
}

/** Lookups and blocked over the span counted, under a heading that says it. */
function LookupsPart(): ReactElement {
  const lookups = useLookups();
  return (
    <Part
      title={
        lookups.view === undefined
          ? tx('dnsfilter', 'insights.lookupsAndBlocked')
          : tx('dnsfilter', 'insights.lookupsAndBlockedTheLast', { last: lookups.view.last })
      }
    >
      <LookupsBody lookups={lookups} />
    </Part>
  );
}

/**
 * Lookups and blocked over the span counted, the day's totals as its key.
 * On the page, since when it counts under it. In Home's widget (`widget`,
 * its span in the widget's heading) the chart is shorter, as AdGuard Home's
 * is above its lists; the widget's only part (`alone`, one row tall) it
 * takes the widget's height instead, its key beside it where there's room.
 */
export function LookupsBody({
  lookups,
  widget = false,
  alone = false,
}: {
  lookups: Lookups;
  widget?: boolean;
  alone?: boolean;
}): ReactElement {
  const { view, error } = lookups;
  if (view === undefined)
    return (
      <p className="text-sm text-muted-foreground">
        {error === undefined ? tx('dnsfilter', 'insights.readingItsFigures') : tx('dnsfilter', 'insights.theFilterDidntAnswer')}
      </p>
    );
  const { series, totals } = view;
  return (
    <>
      <LookupsChart
        lookups={series.asked}
        blocked={series.blocked}
        total={formatNumber(totals.asked)}
        totalBlocked={view.blockedFigure}
        from={series.from}
        to={series.to}
        step={series.step}
        label={view.label}
        xLabels={agoLabels(series.from, series.to, series.span)}
        // alone on Home: as tall as a widget's chart on a phone (where a widget is as tall as it needs), else what's left
        className={widget ? (alone ? 'min-h-28 @2xl/home:min-h-12' : 'h-28') : 'h-36'}
        fill={alone}
        keyBeside={alone}
        empty={totals.asked === 0 ? tx('dnsfilter', 'insights.noLookupsCountedYet') : undefined}
        dots={series.dots}
      />
      {!widget && view.since !== undefined && <p className="text-sm text-muted-foreground">{view.since}</p>}
    </>
  );
}

/** The busiest on Home: the first ten of each at most, as many of them as fit. */
const ON_HOME = 10;

/**
 * Home's widget's lists of the busiest, as AdGuard Home's widget has them:
 * the names it blocked and let through most, and the devices asking most
 * (by the router's name for each, its address under it). The page's
 * Busiest reads the same.
 */
export function BusiestLists(): ReactElement {
  const blocked = useLive(dnsFilterQueries.top('blocked'));
  const allowed = useLive(dnsFilterQueries.top('allowed'));
  const devices = useLive(dnsFilterQueries.top('devices'));
  const empty = (top: Live<TopRow[]>, none: string): string =>
    top.data !== undefined
      ? none
      : top.error === undefined
        ? tx('dnsfilter', 'insights.readingItsFigures')
        : tx('dnsfilter', 'insights.theFilterDidntAnswer');
  const ranked = (top: Live<TopRow[]>): { name: string; count: number }[] =>
    (top.data ?? []).slice(0, ON_HOME).map((r) => ({ name: r.key, count: r.count }));
  const names = new Map((devices.data ?? []).map((r) => [r.key, r.name ?? undefined]));
  return (
    <RankedLists widget>
      <Ranked
        widget
        title={TOP_LABELS.blocked}
        rows={ranked(blocked)}
        color="bg-chart-2"
        empty={empty(blocked, tx('dnsfilter', 'insights.nothingBlockedYet'))}
      />
      <Ranked
        widget
        title={TOP_LABELS.allowed}
        rows={ranked(allowed)}
        color="bg-chart-1"
        empty={empty(allowed, tx('dnsfilter', 'insights.nothingAskedForYet'))}
      />
      <Ranked
        widget
        title={tx('dnsfilter', 'insights.busiestDevices')}
        rows={ranked(devices)}
        color="bg-chart-1"
        empty={empty(devices, tx('dnsfilter', 'insights.noDevicesCountedYet'))}
        nameOf={(key) => names.get(key)}
      />
    </RankedLists>
  );
}

function Busiest(): ReactElement {
  const [list, setList] = useState<TopList>('blocked');
  const top = useLive(dnsFilterQueries.top(list));
  const columns: Column<TopRow>[] = [
    {
      label: list === 'devices' ? tx('dnsfilter', 'insights.device') : tx('dnsfilter', 'insights.name'),
      cell: (r) => r.name ?? r.key,
      sort: (r) => r.name ?? r.key,
    },
    { label: tx('dnsfilter', 'insights.lookups'), cell: (r) => formatNumber(r.count), sort: (r) => r.count, sortDescFirst: true },
    ...(list === 'devices'
      ? [
          {
            label: tx('dnsfilter', 'insights.blocked'),
            cell: (r: TopRow) => formatNumber(r.blocked),
            sort: (r: TopRow) => r.blocked,
            sortDescFirst: true,
          },
        ]
      : []),
  ];
  return (
    <>
      <Segmented
        label={tx('dnsfilter', 'insights.busiest')}
        value={list}
        options={(['blocked', 'allowed', 'devices'] as const).map((v) => ({ value: v, label: TOP_LABELS[v] }))}
        onChange={setList}
      />
      <DataTable
        key={list}
        label={TOP_LABELS[list]}
        columns={columns}
        rows={top.data ?? []}
        rowKey={(r) => r.key}
        pageSize={PAGE}
        defaultOrder={tx('dnsfilter', 'insights.defaultOrderBusiestFirst')}
        empty={
          top.data === undefined ? tx('dnsfilter', 'insights.readingItsFigures') : tx('dnsfilter', 'insights.nothingCountedYet')
        }
      />
    </>
  );
}

/** The last lookups: as many as it shows are asked for, 50 more at a time. */
function LastLookups({ listName }: { listName: (id: string) => string }): ReactElement {
  const [count, setCount] = useState(PAGE);
  const names = new Map(useHousehold().who.map((w) => [w.id, w.name]));
  const recent = useLive(dnsFilterQueries.recent(count));
  const appName = useAppName();
  const data = recent.data;
  const columns: Column<LastLookup>[] = [
    { label: tx('dnsfilter', 'insights.when'), cell: (r) => <span className="tabular">{clockText(r.when, true)}</span> },
    {
      label: tx('dnsfilter', 'insights.device'),
      cell: (r) => {
        const group = r.group === undefined ? undefined : names.get(r.group);
        // a device on its own goes by the same name: once is enough
        if (group === undefined || group === r.device) return r.device;
        return (
          <div>
            <div>{r.device}</div>
            <div className="text-xs text-muted-foreground">{group}</div>
          </div>
        );
      },
    },
    { label: tx('dnsfilter', 'insights.name'), cell: (r) => <span className="break-all">{r.name}</span> },
    { label: tx('dnsfilter', 'insights.type'), cell: (r) => typeName(r.type) },
    {
      label: tx('dnsfilter', 'insights.whatWasDone'),
      cell: (r) => outcomeText(r.outcome, r.lists.map(listName), r.apps?.map(appName)),
    },
    {
      label: tx('dnsfilter', 'insights.took'),
      cell: (r) => <span className="tabular">{tookText(r.took_us)}</span>,
      sort: (r) => r.took_us,
      sortDescFirst: true,
    },
  ];
  return (
    <>
      <DataTable
        label={tx('dnsfilter', 'insights.theLastLookups')}
        columns={columns}
        rows={data?.rows ?? []}
        rowKey={(r) => r.key}
        defaultOrder={tx('dnsfilter', 'insights.defaultOrderNewestFirst')}
        empty={data === undefined ? tx('dnsfilter', 'insights.readingTheLastLookups') : tx('dnsfilter', 'insights.noneYet')}
      />
      {data !== undefined && data.more && (
        <ShowMore
          shown={data.rows.length}
          total={data.kept}
          step={PAGE}
          onMore={() => {
            setCount(Math.min(data.rows.length + PAGE, KEPT_MOST));
          }}
        />
      )}
    </>
  );
}
