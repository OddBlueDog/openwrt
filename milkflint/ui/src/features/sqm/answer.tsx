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
import type { PriorityReadings } from './priority-readings';
import { utilisation } from './priority-figures';

/** A link to another page inside a sentence. */
function PageLink({ to, children }: { to: Route; children: ReactNode }): ReactElement {
  return (
    <Link {...pageLink(to)} className="font-medium text-primary underline underline-offset-4 hover:decoration-2">
      {children}
    </Link>
  );
}

function DirectionCell({ d }: { d: LiveDirection }): ReactElement {
  const s = d.summary;
  const name = d.download ? 'Download' : 'Upload';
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
        {share !== undefined && <span className="text-xs text-muted-foreground tabular">{utilisation(share)} in use</span>}
      </div>
      <div className="flex flex-col gap-2">
        <div className="flex flex-wrap items-baseline gap-x-2 text-sm tabular">
          <span className="text-2xl font-semibold tracking-tight">{d.rate === undefined ? '—' : formatBitrate(d.rate)}</span>
          <span className="text-muted-foreground">
            {d.history.limit !== undefined
              ? 'of ' + formatBitrate(d.history.limit)
              : d.root.options?.bandwidth === 'unlimited' || s.bandwidth === 0
                ? 'No limit'
                : 'Limit unknown'}
          </span>
        </div>
        {share !== undefined && (
          <Progress
            value={Math.min(share, 1) * 100}
            aria-label={`${name}, share of its shaped speed in use`}
            indicatorClassName={share >= SHAPING_BUSY ? 'bg-warning' : d.download ? 'bg-chart-2' : 'bg-chart-1'}
          />
        )}
      </div>
      {d.history.mode === 'diffserv4' ? (
        <div className="flex flex-wrap justify-between gap-1 text-xs text-muted-foreground tabular">
          <span>Voice &amp; games · average wait</span>
          <strong className="font-medium text-foreground">
            {voice?.waiting === true ? 'Traffic waiting, delay may be old' : delayMs(voice?.avg)}
          </strong>
        </div>
      ) : (
        <div className="flex flex-wrap justify-between gap-1 text-xs text-muted-foreground tabular">
          <span>Last average delay {delayMs(s.avgDelayUs)}</span>
          <span>Peak estimate {delayMs(s.peakDelayUs)}</span>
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
            'Measure your speed',
            <>
              With Smart Queue off, run a wired speed test or use the <PageLink to="test-bench">Test Bench</PageLink>. Note both
              speeds.
            </>,
          ],
          [
            'Set your limits',
            <>
              Use <strong className="font-medium">Calculate limits</strong> below, then choose your connection type.
            </>,
          ],
          [
            'Turn on and save',
            <>
              Turn on Smart Queue above and save. Check <PageLink to="network-quality">Network quality</PageLink> while the line
              is busy.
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
}: {
  live: { data: SqmLive | undefined; error: unknown; readings: PriorityReadings };
  /** what's not running as saved, once it has lasted past a restart */
  problems: readonly string[];
  advanced: (() => void) | undefined;
  /** Smart Queue as saved */
  savedOn: boolean;
  enabled: boolean;
}): ReactElement {
  const directions = live.data?.directions ?? [];
  const state = live.readings.queues.state;
  // late answers: the last readings stay up, and say so
  const stale = state === 'Updates paused' && directions.length > 0;
  const unavailable = !stale && (state === 'Unavailable' || state === 'Updates paused');
  const badge =
    problems.length > 0 ? (
      <Badge variant="destructive">Not as saved</Badge>
    ) : directions.length > 0 ? (
      <Badge variant="success">Shaping</Badge>
    ) : live.data === undefined || unavailable ? (
      <Badge variant="secondary">{unavailable ? 'Unknown' : 'Reading…'}</Badge>
    ) : savedOn ? (
      <Badge variant="info">Starting</Badge>
    ) : (
      <Badge variant="outline">Off</Badge>
    );
  const setup = !savedOn && directions.length === 0 && problems.length === 0;
  const description = unavailable
    ? 'Unable to confirm queue state. Waiting for a fresh reading.'
    : stale || live.error !== undefined
      ? 'Updates paused. Showing the last readings.'
      : savedOn !== enabled
        ? enabled
          ? 'Shaping will start when you save.'
          : 'Shaping will stop when you save.'
        : directions.length > 0
          ? 'Voice and games share a class in Diffserv4. Wait is the highest active queue average. Other modes show retained estimates.'
          : savedOn
            ? 'Waiting for the router to start shaping.'
            : undefined;
  return (
    <Card className={directions.length > 0 ? 'pb-0' : undefined}>
      <CardHeading title={setup ? 'Set up Smart Queue' : 'Shaping now'} status={description} action={badge} />
      {problems.length > 0 && (
        <CardContent>
          <Note tone="destructive" icon={<TriangleAlertIcon />} title="Smart Queue isn’t running as saved">
            <div className="flex flex-col gap-1">
              {problems.map((p) => (
                <span key={p}>{p}</span>
              ))}
              <span>
                Check the saved limits and queue mode{' '}
                {advanced && (
                  <>
                    in{' '}
                    <Button type="button" variant="link" onClick={advanced}>
                      Advanced
                    </Button>
                  </>
                )}
                . See <PageLink to="logs">Logs</PageLink> for startup errors.
              </span>
            </div>
          </Note>
        </CardContent>
      )}
      {directions.length > 0 ? (
        <div className="grid divide-y border-t md:grid-cols-[repeat(auto-fit,minmax(18rem,1fr))] md:divide-x md:divide-y-0">
          {directions.map((d) => (
            <DirectionCell key={d.dev} d={d} />
          ))}
        </div>
      ) : (
        setup && <SetUp />
      )}
    </Card>
  );
}
