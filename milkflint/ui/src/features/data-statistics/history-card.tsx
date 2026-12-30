import { tx } from '@/i18n/core';
// The Last 24 hours card (opt-in): each device's download and upload over the
// last 1, 4, 8 and 24 hours and a chart of the day, from what the router
// samples every 5 minutes. Off, it only says what the history keeps; the
// switch is on the Counting card. With a MAC it is one device's: its four
// windows and its own chart.
import type { ReactElement } from 'react';
import { Arrowed } from '@/components/dir';
import { Freshness } from '@/components/freshness';
import { CardHeading } from '@/components/card-heading';
import { DataTable } from '@/components/data-table';
import { LoadError } from '@/components/page-states';
import { Card, CardContent } from '@/components/ui/card';
import { Answer, AnswerCell } from '@/components/page-kit';
import { useLive } from '@/lib/query/use-live';
import { deviceWindows, firstFiguresText, type History, sinceText, volume, windowColumns, windowRows } from './history';
import { HistoryChart } from './history-chart';
import { dataUsageQueries } from './queries';

/** What the off card says besides what the history keeps: that it is off, and where the switch is. */
const historyOffNowText = (): string => tx('data-statistics', 'historyCard.offTurnOnKeepA24Hour');

const historyOffText = (): string => tx('data-statistics', 'historyCard.keptForADayEachHoursFigures');

const QUIET: [number, number] = [0, 0];

export function HistoryCard({
  on,
  mac,
  names,
  hide,
}: {
  /** milkflint.datastats.history, as saved */
  on: boolean;
  /** One device's history; none: every device's */
  mac?: string | undefined;
  names: ReadonlyMap<string, string>;
  /** The router's own MACs */
  hide: ReadonlySet<string>;
}): ReactElement {
  if (!on) {
    return (
      <Card>
        <CardHeading title={tx('data-statistics', 'deviceUsage.last24Hours')} description={historyOffText()} />
        <p className="px-5 pb-5 text-sm">{historyOffNowText()}</p>
      </Card>
    );
  }
  return <HistoryBody mac={mac} names={names} hide={hide} />;
}

function HistoryBody({
  mac,
  names,
  hide,
}: {
  mac: string | undefined;
  names: ReadonlyMap<string, string>;
  hide: ReadonlySet<string>;
}): ReactElement {
  // the router only has something new every 5 minutes, so there's no polling faster than that
  const poll = useLive(dataUsageQueries.history(mac));
  // the chart and "since" are drawn at the time the router answered, so a re-render doesn't move them
  const h = poll.at === undefined ? undefined : poll.data;
  const now = Math.floor((poll.at ?? 0) / 1000);
  const since = h === undefined ? '' : sinceText(h.since, now);
  return (
    <Card className="gap-0 pb-0">
      <CardHeading
        title={tx('data-statistics', 'deviceUsage.last24Hours')}
        description={
          mac === undefined
            ? tx('data-statistics', 'historyCard.whatEachDeviceDownloadedAndUploadedBusiest')
            : tx('data-statistics', 'historyCard.whatThisDeviceDownloadedAndUploaded')
        }
        status={
          <>
            {since !== '' && <span className="mr-3">{since}</span>}
            <Freshness at={poll.at} next={poll.next} />
          </>
        }
      />
      {h === undefined ? (
        poll.error === undefined ? (
          <p className="px-5 pb-5 text-sm text-muted-foreground">{tx('data-statistics', 'historyCard.loading')}</p>
        ) : (
          <LoadError error={poll.error} retry={poll.refresh} />
        )
      ) : !h.on ? (
        <p className="px-5 pb-5 text-sm text-muted-foreground">
          {tx('data-statistics', 'historyCard.theRouterIsntKeepingAHistoryRight')}
        </p>
      ) : (
        <>
          <CardContent className="pb-4">
            <HistoryChart h={h} now={now} />
          </CardContent>
          {mac === undefined ? (
            <DataTable
              columns={windowColumns}
              rows={windowRows(h, names, hide)}
              rowKey={(r) => r.mac}
              empty={
                h.since === null ? firstFiguresText() : tx('data-statistics', 'historyCard.nothingHasMovedSinceTheHistoryBegan')
              }
              label={tx('data-statistics', 'historyCard.dataUsedInTheLast24Hours')}
            />
          ) : (
            <DeviceWindows h={h} mac={mac} />
          )}
        </>
      )}
    </Card>
  );
}

function DeviceWindows({ h, mac }: { h: History; mac: string }): ReactElement {
  const w = deviceWindows(h, mac);
  const cell = (title: string, v: [number, number] | undefined): ReactElement => (
    <AnswerCell
      title={title}
      value={
        <span className="text-base font-semibold tabular">
          <Arrowed text={volume(v ?? QUIET)} />
        </span>
      }
    />
  );
  return (
    <div className="border-t">
      <Answer columns={4} label={tx('data-statistics', 'historyCard.thisDeviceInTheLast24Hours')}>
        {cell(tx('data-statistics', 'historyCard.1Hour'), w?.h1)}
        {cell(tx('data-statistics', 'historyCard.4Hours'), w?.h4)}
        {cell(tx('data-statistics', 'historyCard.8Hours'), w?.h8)}
        {cell(tx('data-statistics', 'historyCard.24Hours'), w?.h24)}
      </Answer>
      {w === undefined && (
        <p className="px-5 pb-4 text-sm text-muted-foreground">
          {h.since === null ? firstFiguresText() : tx('data-statistics', 'historyCard.nothingMovedInTheLast24Hours')}
        </p>
      )}
    </div>
  );
}
