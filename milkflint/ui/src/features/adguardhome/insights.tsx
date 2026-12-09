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
        title={span === undefined ? 'What it’s seeing' : `What it’s seeing, last ${span}`}
        description="From AdGuard Home’s own counts, read only while this page is open. Its query log and full lists are in its web interface."
        status={ready ? <Freshness at={at} next={next} /> : 'Refreshes every minute'}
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
        {error === undefined ? 'Reading its figures…' : 'The router couldn’t read its figures. It tries again in a minute.'}
      </p>
    );
  if (!ready)
    return (
      <p className="text-sm text-muted-foreground">
        It isn’t giving its figures yet: it may still be starting. It tries again in a minute.
      </p>
    );
  const lists = { widget };
  return (
    <>
      <Lookups data={data} at={data.at ?? 0} span={span ?? ''} chart={widget ? 'h-28' : 'h-36'} />
      <RankedLists widget={widget}>
        <Ranked
          {...lists}
          title="Asked for most"
          rows={data.top_queried ?? []}
          color="bg-chart-1"
          empty="Nothing asked for yet."
        />
        <Ranked
          {...lists}
          title="Blocked most"
          rows={data.top_blocked ?? []}
          color="bg-chart-2"
          empty={
            (data.total ?? 0) > 0
              ? 'Nothing blocked yet. Its blocklists are chosen in its web interface.'
              : 'Nothing blocked yet.'
          }
        />
        <Ranked
          {...lists}
          title="Devices asking most"
          rows={data.top_clients ?? []}
          color="bg-chart-1"
          empty="No devices counted yet."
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
      label={`Lookups and blocked lookups per ${data.unit === 'days' ? 'day' : 'hour'} over the last ${span}`}
      xLabels={agoLabels(from, at, span)}
      className={chart}
      empty={total === 0 ? 'No lookups counted yet' : undefined}
    />
  );
}
