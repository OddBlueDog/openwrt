import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// Scheduled tasks on Home: the next one to run, by the router's own clock
// (Home's poll brings it), and how many there are. Root's crontab is read
// once; jobs that run every few minutes are never "next", only counted.
import { dashboardQueries } from './queries';
import { useRead } from '@/lib/query/use-read';
import type { ReactElement } from 'react';
import { pageLink } from '@/lib/router';
import { label, nextRun, sentence, whenText } from '../schedules/model';
import type { Dashboard } from './use-dashboard';
import { cn } from '@/lib/utils';
import { EMPTY_GOES } from './fit';
import { OffNote, Widget, WidgetLink } from './widget';

export function ScheduleCard({ d }: { d: Dashboard }): ReactElement {
  const { data: tasks, error } = useRead(dashboardQueries.tasks());
  const link = <WidgetLink to={pageLink('schedules')}>{tx('dashboard', 'widget.schedules.title')}</WidgetLink>;
  if (tasks === undefined) {
    return (
      <Widget aside={error === undefined ? undefined : link}>
        <OffNote action={null}>
          {error === undefined ? tx('dashboard', 'schedule.loading') : tx('dashboard', 'schedule.error')}
        </OffNote>
      </Widget>
    );
  }
  const on = tasks.filter((t) => t.job.enabled);
  const next = nextRun(tasks, d.info.localtime);
  if (on.length === 0) {
    return (
      <Widget>
        <OffNote action={<WidgetLink to={pageLink('schedules')}>{tx('dashboard', 'schedule.add')}</WidgetLink>}>
          {tx('dashboard', 'schedule.intro')}
        </OffNote>
      </Widget>
    );
  }
  // only jobs that run every few minutes or hourly: no "next", just what they are
  const others = next === undefined ? on : on.filter((t) => t !== next.task);
  return (
    <Widget status={tx('dashboard', 'schedule.enabled', { count: on.length })} aside={link}>
      {next !== undefined && (
        <div className="flex flex-col px-5">
          <span className="text-xs text-muted-foreground">{tx('dashboard', 'schedule.next')}</span>
          <span className="truncate text-xl font-semibold tracking-tight" title={label(next.task)}>
            {label(next.task)}
          </span>
          <span className="text-sm text-muted-foreground tabular">{whenText(next)}</span>
        </div>
      )}
      {others.length > 0 && (
        // the rest, in words, at the widget's foot
        <ul
          className={cn(
            'mt-auto flex flex-col gap-1 px-5 text-sm text-muted-foreground',
            next !== undefined && 'border-t pt-3',
            EMPTY_GOES,
          )}
          aria-label={next === undefined ? tx('dashboard', 'schedule.scheduled') : tx('dashboard', 'schedule.others')}
        >
          {others.slice(0, 2).map((t) => (
            <li key={t.line} data-fit className="truncate" title={sentence(t)}>
              {sentence(t)}
            </li>
          ))}
          {others.length > 2 && (
            <li data-fit>
              <T ns="dashboard" k="scheduleCard.andMore" values={{ value: String(others.length - 2) }} />
            </li>
          )}
        </ul>
      )}
    </Widget>
  );
}
