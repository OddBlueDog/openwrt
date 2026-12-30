import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// The Smart Queue page's opening answer: whether the line is shaped, at
// what speeds, and whether CAKE keeps the queues short (its own figures
// for each direction, every 2 s). While it's off: what it does, and how to
// set it up, with the pages that measure the line.
import { Link } from '@tanstack/react-router';
import { ArrowDownIcon, ArrowUpIcon, TriangleAlertIcon } from 'lucide-react';
import type { ReactElement, ReactNode } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Note } from '@/components/note';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Progress } from '@/components/ui/progress';
import { formatBitrate } from '@/lib/format';
import { pageLink, type Route } from '@/lib/router';
import { SHAPING_BUSY } from '../dashboard/model';
import { delayMs } from './cake';
import type { LiveDirection, SqmLive } from './live';
import type { QueueRead } from './priority-readings';
import { utilisation } from './priority-figures';
import type { VaryingReading } from './use-varying';
import { VaryingNow } from './varying-live';

/** A link to another page inside a sentence. */
function PageLink({ to, children }: { to: Route; children: ReactNode }): ReactElement {
  return (
    <Link {...pageLink(to)} className="font-medium text-primary underline underline-offset-4 hover:decoration-2">
      {children}
    </Link>
  );
}

function DirectionCell({ d, varying }: { d: LiveDirection; varying: readonly VaryingReading[] }): ReactElement {
  const s = d.summary;
  const name = d.download ? tx('sqm', 'direction.download') : tx('sqm', 'direction.upload');
  const Icon = d.download ? ArrowDownIcon : ArrowUpIcon;
  const share = d.history.latest?.share;
  // tc lists the Voice tin last in Diffserv4. The busiest class can look
  // healthy while a quieter game on a different queue sees a long wait.
  const voice = d.history.mode === 'diffserv4' ? d.history.latest?.classes[3] : undefined;
  return (
    <div className="flex min-w-0 flex-col gap-2.5 px-5 py-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="flex items-center gap-1.5 text-sm font-medium">
          <Icon className={d.download ? 'size-4 text-chart-2' : 'size-4 text-chart-1'} aria-hidden />
          {name}
        </h3>
        {share !== undefined && (
          <span className="text-xs text-muted-foreground tabular">
            <T ns="sqm" k="answer.inUse" values={{ value: utilisation(share) }} />
          </span>
        )}
      </div>
      <div className="flex flex-col gap-2">
        <div className="flex flex-wrap items-baseline gap-x-2 text-sm tabular">
          <span className="text-2xl font-semibold tracking-tight">{d.rate === undefined ? '—' : formatBitrate(d.rate)}</span>
          <span className="text-muted-foreground">
            {d.history.limit !== undefined
              ? tx('sqm', 'answer.of') + formatBitrate(d.history.limit)
              : d.root.options?.bandwidth === 'unlimited' || s.bandwidth === 0
                ? tx('sqm', 'answer.noLimit')
                : tx('sqm', 'answer.limitUnknown')}
          </span>
        </div>
        {share !== undefined && (
          <Progress
            value={Math.min(share, 1) * 100}
            aria-label={tx('sqm', 'answer.shareOfItsShapedSpeedInUse', { name })}
            indicatorClassName={share >= SHAPING_BUSY ? 'bg-warning' : d.download ? 'bg-chart-2' : 'bg-chart-1'}
          />
        )}
      </div>
      <VaryingNow dev={d.dev} download={d.download} readings={varying} />
      {d.history.mode === 'diffserv4' ? (
        <div className="flex flex-wrap justify-between gap-1 text-xs text-muted-foreground tabular">
          <span>{tx('sqm', 'answer.voiceGamesAverageWait')}</span>
          <strong className="font-medium text-foreground">
            {voice?.waiting === true ? tx('sqm', 'answer.trafficWaitingDelayMayBeOld') : delayMs(voice?.avg)}
          </strong>
        </div>
      ) : (
        <div className="flex flex-wrap justify-between gap-1 text-xs text-muted-foreground tabular">
          <span>
            <T ns="sqm" k="answer.lastAverageDelay" values={{ value: delayMs(s.avgDelayUs) }} />
          </span>
          <span>
            <T ns="sqm" k="answer.peakEstimate" values={{ value: delayMs(s.peakDelayUs) }} />
          </span>
        </div>
      )}
    </div>
  );
}

/** What Smart Queue is for and how to set it up, while it has never shaped or is off. */
function SetUp(): ReactElement {
  return (
    <CardContent>
      <ol className="grid gap-4 md:grid-cols-3 md:gap-6">
        {[
          [
            tx('sqm', 'answer.measureYourSpeed'),
            <>
              {tx('sqm', 'answer.withSmartQueueOffRunAWired')}{' '}
              <PageLink to="test-bench">{tx('sqm', 'answer.testBench')}</PageLink>
              {tx('sqm', 'answer.noteBothSpeeds')}
            </>,
          ],
          [
            tx('sqm', 'answer.setYourLimits'),
            <>
              {tx('sqm', 'answer.use')} <strong className="font-medium">{tx('sqm', 'answer.calculateLimits')}</strong>{' '}
              {tx('sqm', 'answer.belowThenChooseYourConnectionType')}
            </>,
          ],
          [
            tx('sqm', 'answer.turnOnAndSave'),
            <>
              {tx('sqm', 'answer.turnOnSmartQueueAboveAndSave')}{' '}
              <PageLink to="network-quality">{tx('sqm', 'answer.networkQuality')}</PageLink>{' '}
              {tx('sqm', 'answer.whileTheLineIsBusy')}
            </>,
          ],
        ].map(([title, hint], i) => (
          <li key={i} className="flex gap-3">
            <span
              aria-hidden
              className="flex size-6 shrink-0 items-center justify-center rounded-full bg-primary/10 text-xs font-semibold text-primary"
            >
              {i + 1}
            </span>
            <div>
              <h3 className="text-sm font-medium">{title}</h3>
              <p className="mt-1 text-sm text-muted-foreground">{hint}</p>
            </div>
          </li>
        ))}
      </ol>
    </CardContent>
  );
}

export function ShapingNow({
  live,
  problems,
  advanced,
  savedOn,
  enabled,
  varying = [],
}: {
  /** what milkflint-autorate says of the lines whose speed varies */
  varying?: readonly VaryingReading[];
  live: { data: SqmLive | undefined; error: unknown; queues: QueueRead };
  /** what's not running as saved, once it has lasted past a restart */
  problems: readonly string[];
  advanced: (() => void) | undefined;
  /** Smart Queue as saved */
  savedOn: boolean;
  enabled: boolean;
}): ReactElement {
  const directions = live.data?.directions ?? [];
  const state = live.queues.state;
  // late answers: the last readings stay up, and say so
  const stale = state === 'Updates paused' && directions.length > 0;
  const unavailable = !stale && (state === 'Unavailable' || state === 'Updates paused');
  const badge =
    problems.length > 0 ? (
      <Badge variant="destructive">{tx('sqm', 'now.badge.notAsSaved')}</Badge>
    ) : directions.length > 0 ? (
      <Badge variant="success">{tx('sqm', 'now.badge.shaping')}</Badge>
    ) : live.data === undefined || unavailable ? (
      <Badge variant="secondary">{unavailable ? tx('sqm', 'now.badge.unknown') : tx('sqm', 'now.badge.reading')}</Badge>
    ) : savedOn ? (
      <Badge variant="info">{tx('sqm', 'now.badge.starting')}</Badge>
    ) : (
      <Badge variant="outline">{tx('sqm', 'page.multiQueue.off')}</Badge>
    );
  const setup = !savedOn && directions.length === 0 && problems.length === 0;
  const description = unavailable
    ? tx('sqm', 'answer.unableToConfirmQueueStateWaitingFor')
    : stale || live.error !== undefined
      ? tx('sqm', 'answer.updatesPausedShowingTheLastReadings')
      : savedOn !== enabled
        ? enabled
          ? tx('sqm', 'answer.shapingWillStartWhenYouSave')
          : tx('sqm', 'answer.shapingWillStopWhenYouSave')
        : directions.length > 0
          ? tx('sqm', 'answer.voiceAndGamesShareAClassIn')
          : savedOn
            ? tx('sqm', 'answer.waitingForTheRouterToStartShaping')
            : undefined;
  return (
    <Card className={directions.length > 0 ? 'pb-0' : undefined}>
      <CardHeading
        title={setup ? tx('sqm', 'answer.setUpSmartQueue') : tx('sqm', 'now.title')}
        status={description}
        action={badge}
      />
      {problems.length > 0 && (
        <CardContent>
          <Note tone="destructive" icon={<TriangleAlertIcon />} title={tx('sqm', 'now.problems.title')}>
            <div className="flex flex-col gap-1">
              {problems.map((p) => (
                <span key={p}>{p}</span>
              ))}
              <span>
                {tx('sqm', 'answer.checkTheSavedLimitsAndQueueMode')}{' '}
                {advanced && (
                  <>
                    {tx('sqm', 'answer.in')}{' '}
                    <Button type="button" variant="link" onClick={advanced}>
                      {tx('sqm', 'page.advanced')}
                    </Button>
                  </>
                )}
                {tx('sqm', 'answer.see')} <PageLink to="logs">{tx('sqm', 'answer.logs')}</PageLink>{' '}
                {tx('sqm', 'answer.forStartupErrors')}
              </span>
            </div>
          </Note>
        </CardContent>
      )}
      {directions.length > 0 ? (
        <div className="grid divide-y border-t md:grid-cols-[repeat(auto-fit,minmax(18rem,1fr))] md:divide-x md:divide-y-0">
          {directions.map((d) => (
            <DirectionCell key={d.dev} d={d} varying={varying} />
          ))}
        </div>
      ) : (
        setup && <SetUp />
      )}
    </Card>
  );
}
