import { Clock3Icon } from 'lucide-react';
import type { ReactElement } from 'react';
import { tx } from '@/i18n/core';
import { cn } from '@/lib/utils';
import { parseTime } from '../device-control/model';
import { type Policy, ruleHours, type Schedule, scheduleText } from './model';

/** A packet passes, gets a reply, or stops with no reply. The choice's
 * written explanation stays available independently of the illustration. */
export function ActionDiagram({ target }: { target: Policy }): ReactElement {
  return (
    <svg
      viewBox="0 0 84 32"
      aria-hidden="true"
      className={cn('h-8 w-[5.25rem] max-w-full shrink-0', target === 'ACCEPT' ? 'text-success' : 'text-destructive')}
      fill="none"
      stroke="currentColor"
      strokeWidth={2}
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <circle cx="6" cy="16" r="4" fill="currentColor" stroke="none" />
      {target === 'ACCEPT' ? (
        <>
          <path d="M43 3v6m0 14v6" strokeWidth={4} />
          <path d="M15 16h64m-6-6 6 6-6 6" />
        </>
      ) : (
        <>
          <path d="M15 16h29m-5-5 5 5-5 5" />
          <path d="M51 4v24" strokeWidth={4} />
          {target === 'REJECT' ? <path d="M51 20q0 8-9 8H16m4-4-4 4 4 3" /> : <path d="m64 12 8 8m0-8-8 8" />}
        </>
      )}
    </svg>
  );
}

/** Show the hours on one selected day. A wrapping range highlights both
 * ends of this same day. A blank or invalid window never looks active. */
export function RuleHours({ schedule, invalid }: { schedule: Schedule | undefined; invalid: boolean }): ReactElement {
  const spans = invalid ? [] : ruleHours(parseTime(schedule?.start), parseTime(schedule?.stop));
  const label = invalid
    ? tx('firewall', 'sheet.when.times')
    : (scheduleText(schedule) ??
      tx('firewall', 'schedule.text', {
        time: tx('firewall', 'schedule.time.allDay'),
        days: tx('firewall', 'schedule.days.every'),
      }));
  const pct = (seconds: number) => `${String((seconds / 86400) * 100)}%`;
  return (
    <figure className="grid gap-2 rounded-xl border bg-card p-4" aria-label={label}>
      <figcaption className="flex items-center gap-2 text-sm font-medium tabular">
        <Clock3Icon className="size-4 shrink-0 text-muted-foreground" aria-hidden />
        <span className="first-letter:uppercase">{label}</span>
      </figcaption>
      <div aria-hidden="true" className="relative mt-1 h-5 overflow-hidden rounded-md bg-muted ring-1 ring-border ring-inset">
        {spans.map(({ from, to }) => (
          <span key={from} className="absolute inset-y-0 bg-primary" style={{ left: pct(from), width: pct(to - from) }} />
        ))}
        <div className="absolute inset-0 grid grid-cols-24 divide-x divide-card/60">
          {Array.from({ length: 24 }, (_, hour) => (
            <span key={hour} />
          ))}
        </div>
      </div>
      <div aria-hidden="true" className="relative h-4 text-xs text-muted-foreground tabular">
        {[0, 6, 12, 18, 24].map((h) => (
          <span
            key={h}
            className={cn('absolute', h === 0 ? '' : h === 24 ? '-translate-x-full' : '-translate-x-1/2')}
            style={{ left: pct(h * 3600) }}
          >
            {String(h).padStart(2, '0')}:00
          </span>
        ))}
      </div>
    </figure>
  );
}
