import { tx } from '@/i18n/core';
// What AdGuard Home is seeing, on its page while it's on: lookups and blocks
// over its window, the names asked for and blocked most, and the devices
// asking most, as its own dashboard shows them. Read once a minute while the
// page is open and in view (a live read pauses while it's hidden); the router
// takes them from the reply it already keeps for the page's status, so
// reading them adds nothing for AdGuard Home to work out. Devices are named
// from the router's host hints, read every five minutes.
import type { ReactElement } from 'react';
import { LookupsChart } from '@/components/charts/lookups-chart';
import { CardHeading } from '@/components/card-heading';
import { Card, CardContent } from '@/components/ui/card';
import { Freshness } from '@/components/freshness';
import { Ranked, RankedLists } from '@/components/ranked-list';
import { formatNumber } from '@/lib/format';
import { agoLabels } from '../dashboard/model';
import type { AdGuardInsights } from './api';
import { slotSeconds, shareOf, slotTimes } from './model';
import { type Insights, useInsights } from './queries';

export function InsightsCard(): ReactElement {
  const insights = useInsights();
  const { ready, span, at, next } = insights;
  return (
    <Card>
      <CardHeading
        title={
          span === undefined
            ? tx('adguardhome', 'insights.title.plain')
            : tx('adguardhome', 'insights.whatItsSeeingLast', { span })
        }
        description={tx('adguardhome', 'insights.description')}
        status={ready ? <Freshness at={at} next={next} /> : tx('adguardhome', 'insights.status.idle')}
      />
      <CardContent className="flex flex-col gap-6">
        <InsightsBody insights={insights} />
      </CardContent>
    </Card>
  );
}

/**
 * What it's seeing: the totals and the chart, then the three top lists. In
 * Home's widget (`widget`) the chart is shorter, the lists sit side by side
 * from a narrower width, and the rows that don't fit go (fit.ts), the last
 * of each list first, rather than waiting behind "Show all".
 */
export function InsightsBody({ insights, widget = false }: { insights: Insights; widget?: boolean }): ReactElement {
  const { data, error, ready, span, names } = insights;
  if (data === undefined)
    return (
      <p className="text-sm text-muted-foreground">
        {error === undefined ? tx('adguardhome', 'insights.reading') : tx('adguardhome', 'insights.failed')}
      </p>
    );
  if (!ready) return <p className="text-sm text-muted-foreground">{tx('adguardhome', 'insights.itIsntGivingItsFiguresYetIt')}</p>;
  const lists = { widget };
  return (
    <>
      <Lookups data={data} at={data.at ?? 0} span={span ?? ''} chart={widget ? 'h-28' : 'h-36'} />
      <RankedLists widget={widget}>
        <Ranked
          {...lists}
          title={tx('adguardhome', 'insights.asked.title')}
          rows={data.top_queried ?? []}
          color="bg-chart-1"
          empty={tx('adguardhome', 'insights.empty')}
        />
        <Ranked
          {...lists}
          title={tx('adguardhome', 'insights.blocked.title')}
          rows={data.top_blocked ?? []}
          color="bg-chart-2"
          empty={
            (data.total ?? 0) > 0 ? tx('adguardhome', 'insights.blocked.emptyLists') : tx('adguardhome', 'insights.blocked.empty')
          }
        />
        <Ranked
          {...lists}
          title={tx('adguardhome', 'insights.devices.title')}
          rows={data.top_clients ?? []}
          color="bg-chart-1"
          empty={tx('adguardhome', 'insights.empty.NoDevicesCountedYet')}
          nameOf={(address) => names.get(address.toLowerCase())}
        />
      </RankedLists>
    </>
  );
}

/** Lookups and blocks per hour (or day) over its window, with the totals as the key. */
function Lookups({
  data,
  at,
  span,
  chart,
}: {
  data: AdGuardInsights;
  at: number;
  span: string;
  /** the chart's height */
  chart: string;
}): ReactElement {
  const queries = data.queries ?? [];
  const blocked = data.blocked ?? [];
  const times = slotTimes(queries.length, data.unit, at);
  const total = data.total ?? 0;
  const share = shareOf(data.total_blocked ?? 0, total);
  const from = times[0] ?? at;
  return (
    <LookupsChart
      lookups={queries.map((v, i) => [times[i] ?? at, v] as const)}
      blocked={blocked.map((v, i) => [times[i] ?? at, v] as const)}
      total={formatNumber(total)}
      totalBlocked={`${formatNumber(data.total_blocked ?? 0)}${share === undefined ? '' : ` · ${share}`}`}
      from={from}
      to={at}
      step={slotSeconds(data.unit)}
      label={tx('adguardhome', 'insights.chart.label', { unit: data.unit ?? 'hours', n: queries.length })}
      xLabels={agoLabels(from, at, span)}
      className={chart}
      empty={total === 0 ? tx('adguardhome', 'insights.chart.empty') : undefined}
    />
  );
}
