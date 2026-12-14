import type { ReactElement } from 'react';
import { Progress } from '@/components/ui/progress';
import { formatBitrate, formatNumber, formatPercent } from '@/lib/format';
import { pageLink } from '@/lib/router';
import { cn } from '@/lib/utils';
import { delayMs, othersText } from '../sqm/cake';
import { SHAPING_BUSY, shapingShare } from './model';
import type { CakeDirection, Dashboard } from './use-dashboard';
import { Figure, OffNote, StateBadge, Widget, WidgetLink } from './widget';
import { useWidgetInfo } from './widget-info';

/** One direction: its rate against its limit, then CAKE's figures (not at one row tall: the delays share a line). */
function Direction({ c, short, all }: { c: CakeDirection; short: boolean; all: boolean }): ReactElement {
  const use = Math.min(1, shapingShare(c));
  const name = c.download ? 'Download' : 'Upload';
  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-wrap items-baseline justify-between gap-x-3 text-sm">
        <span className="flex items-center gap-1.5 font-medium">
          <span className={`size-2 rounded-full ${c.download ? 'bg-chart-2' : 'bg-chart-1'}`} aria-hidden="true" />
          {name}
        </span>
        <span className="text-xs text-muted-foreground tabular">
          {c.rate === undefined ? '—' : formatBitrate(c.rate)} of{' '}
          {c.bandwidth === undefined ? 'no limit' : formatBitrate(c.bandwidth)}
          {c.bandwidth !== undefined && ` · ${formatPercent(use)}`}
        </span>
      </div>
      <Progress
        value={use * 100}
        aria-label={`${name}, share of its limit`}
        indicatorClassName={use >= SHAPING_BUSY ? 'bg-warning' : c.download ? 'bg-chart-2' : 'bg-chart-1'}
      />
      {!short && (
        <dl className="grid grid-cols-2 gap-x-4 gap-y-2 @md:grid-cols-4">
          <Figure fit={1} label="Average delay" value={delayMs(c.avgDelayUs)} />
          <Figure fit={1} label="Peak delay" value={delayMs(c.peakDelayUs)} />
          {/* two columns wide: drops and flows too (in one, both directions' delays fit, and the same for each) */}
          {all && (
            <>
              <Figure fit={2} label="Drops / ECN marks" value={`${formatNumber(c.drops)} / ${formatNumber(c.ecnMarks)}`} />
              <Figure fit={2} label="Flows" value={formatNumber(c.flows)} />
            </>
          )}
        </dl>
      )}
    </div>
  );
}

/**
 * CAKE's live figures for the internet line's download and upload while
 * Smart Queue shapes it, and in a line what else CAKE shapes (devices' and
 * networks' speed limits); what it does and the way to it while it doesn't.
 */
export function SqmCard({ d, ap }: { d: Dashboard; ap: boolean }): ReactElement {
  const { size } = useWidgetInfo();
  const short = size.h === 1;
  const all = size.w >= 2;
  const others = othersText(d.shapers);
  if (ap) {
    return (
      <Widget>
        <OffNote action={<WidgetLink to={pageLink('mode')}>Operating mode</WidgetLink>}>
          In access point mode your main router shapes the internet connection.
        </OffNote>
      </Widget>
    );
  }
  if (!d.queuesOk) {
    return (
      <Widget>
        <OffNote action={<WidgetLink to={pageLink('sqm')}>Details</WidgetLink>}>Unable to confirm queue state.</OffNote>
      </Widget>
    );
  }
  if (d.cake.length === 0) {
    return (
      <Widget
        aside={
          <>
            <StateBadge tone="off">Off</StateBadge>
            <WidgetLink to={pageLink('sqm')}>Set up</WidgetLink>
          </>
        }
      >
        {/* what it does and the three steps to it, in the middle of the height it has */}
        <div className="flex flex-1 flex-col justify-center gap-2 px-5 text-sm">
          <p className="text-muted-foreground">
            Keeps latency low when the line is busy, by shaping traffic just below your line’s speed.
          </p>
          {/* the steps go whole, when there isn't room for all three */}
          <ol data-fit className="flex list-decimal flex-col gap-1 pl-5 marker:text-muted-foreground">
            <li>Measure your line’s download and upload speeds with Smart Queue off.</li>
            <li>Enter about 90% of each on the Smart Queue page.</li>
            <li>Turn it on and save.</li>
          </ol>
        </div>
      </Widget>
    );
  }
  return (
    <Widget
      description="CAKE’s own figures, live"
      aside={
        <>
          <StateBadge tone="success">On</StateBadge>
          <WidgetLink to={pageLink('sqm')}>Details</WidgetLink>
        </>
      }
    >
      {/* download at the top, upload at the foot, however tall its cell */}
      <div className={cn('flex flex-1 flex-col justify-between px-5', short ? 'gap-3' : 'gap-5')}>
        {d.cake.map((c) => (
          <Direction key={c.dev} c={c} short={short} all={all} />
        ))}
        {short && (
          <p data-fit className="truncate text-xs text-muted-foreground tabular">
            Average delay {d.cake.map((c) => `${delayMs(c.avgDelayUs)} ${c.download ? 'down' : 'up'}`).join(' · ')}
          </p>
        )}
      </div>
      {/* under them, and the first to go when there isn't room */}
      {others !== undefined && (
        <p data-fit="2" className="truncate px-5 text-xs text-muted-foreground" title={others}>
          {others}
        </p>
      )}
    </Widget>
  );
}
