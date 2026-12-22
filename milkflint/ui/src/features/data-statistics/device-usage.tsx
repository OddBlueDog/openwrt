// A device's last 24 hours, in its panel: how much it downloaded and
// uploaded, and when. From the router's 24-hour history, which is off until
// it's turned on under Data usage.
import type { ReactElement } from 'react';
import { Arrowed } from '@/components/dir';
import { GoLink } from '@/components/page-kit';
import { Button } from '@/components/ui/button';
import { Skeleton } from '@/components/ui/skeleton';
import { useLive } from '@/lib/query/use-live';
import { pageLink } from '@/lib/router';
import { deviceWindows, FIRST_FIGURES, sinceText, volume } from './history';
import { HistoryChart } from './history-chart';
import { dataUsageQueries } from './queries';

export function DeviceUsage({ mac }: { mac: string }): ReactElement {
  // the router only has something new every 5 minutes, so there's no polling faster than that
  const poll = useLive(dataUsageQueries.history(mac));
  // drawn at the time the router answered, so a re-render doesn't move it
  const h = poll.at === undefined ? undefined : poll.data;
  const now = Math.floor((poll.at ?? 0) / 1000);
  return (
    <section aria-labelledby="dev-usage" className="flex flex-col gap-3 border-t px-6 py-5">
      <div className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1">
        <h3 id="dev-usage" className="text-sm font-medium">
          Last 24 hours
        </h3>
        <GoLink to={pageLink('data-statistics', mac)}>Its data usage</GoLink>
      </div>
      {h === undefined ? (
        poll.error === undefined ? (
          <Skeleton className="h-40" />
        ) : (
          <p className="text-sm text-muted-foreground">
            Its last 24 hours couldn’t be read.{' '}
            <Button variant="link" size="sm" className="h-auto p-0" onClick={poll.refresh}>
              Try again
            </Button>
          </p>
        )
      ) : !h.on ? (
        <p className="text-sm text-muted-foreground">
          The router isn’t keeping a 24-hour history. To see a graph here, open Data usage and turn on “Keep a 24-hour history per
          device” under Counting.
        </p>
      ) : h.since === null ? (
        <p className="text-sm text-muted-foreground">{FIRST_FIGURES}</p>
      ) : (
        <>
          <p className="flex flex-wrap items-baseline justify-between gap-x-4">
            <span className="text-lg font-semibold tabular">
              <Arrowed text={volume(deviceWindows(h, mac)?.h24 ?? [0, 0])} />
            </span>
            <span className="text-xs text-muted-foreground tabular">{sinceText(h.since, now)}</span>
          </p>
          <HistoryChart h={h} now={now} className="h-28" />
        </>
      )}
    </section>
  );
}
