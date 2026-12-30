import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import type { ReactElement } from 'react';
import { dashboardQueries } from './queries';
import { useLive } from '@/lib/query/use-live';
import { formatBytes } from '@/lib/format';
import { pageLink } from '@/lib/router';
import { cn } from '@/lib/utils';
import { deviceLabel } from '../clients/model';
import { periodStart } from '../data-statistics/api';
import { EMPTY_GOES } from './fit';
import { OffNote, StateBadge, Widget, WidgetLink } from './widget';

// download and upload keep the colours they have on every page
function Total({ swatch, label, bytes, fit }: { swatch: string; label: string; bytes: number; fit?: 1 }): ReactElement {
  return (
    <div data-fit={fit} className="flex flex-col gap-0.5">
      <dt className="flex items-center gap-1.5 text-xs text-muted-foreground">
        <span className={`size-2 rounded-full ${swatch}`} aria-hidden="true" />
        {label}
      </dt>
      <dd className="text-lg font-semibold tracking-tight tabular @xs:text-xl">{formatBytes(bytes)}</dd>
    </div>
  );
}

/** Data usage's current period: totals and the busiest devices. */
export function UsageCard({ ap }: { ap: boolean }): ReactElement {
  const { data, error } = useLive(dashboardQueries.usage());
  const link = <WidgetLink to={pageLink('data-statistics')}>{tx('dashboard', 'sqm.details')}</WidgetLink>;

  if (ap) {
    return (
      <Widget>
        <OffNote action={<WidgetLink to={pageLink('mode')}>{tx('dashboard', 'details.mode')}</WidgetLink>}>
          {tx('dashboard', 'usage.ap')}
        </OffNote>
      </Widget>
    );
  }
  if (data === undefined) {
    return (
      <Widget>
        {error === undefined ? (
          <p className="px-5 text-sm text-muted-foreground">{tx('dashboard', 'usage.loading')}</p>
        ) : (
          <OffNote action={link}>{tx('dashboard', 'usage.error')}</OffNote>
        )}
      </Widget>
    );
  }
  if (data === 'off' || data === 'missing') {
    return (
      <Widget aside={<StateBadge tone="off">{tx('dashboard', 'state.off')}</StateBadge>}>
        <OffNote
          action={
            <WidgetLink to={pageLink('data-statistics')}>
              {data === 'off' ? tx('dashboard', 'usage.turnOn') : tx('dashboard', 'widget.usage.title')}
            </WidgetLink>
          }
        >
          {data === 'off' ? tx('dashboard', 'usage.off') : tx('dashboard', 'usage.missing')}
        </OffNote>
      </Widget>
    );
  }

  const most = Math.max(1, ...data.top.map((r) => r.rx + r.tx));
  return (
    <Widget
      status={
        data.start === undefined
          ? tx('dashboard', 'usage.period')
          : tx('dashboard', 'usage.periodSince', { start: periodStart(data.start) })
      }
      aside={link}
    >
      <div className="flex flex-1 flex-col gap-4 px-5">
        <dl className="flex flex-wrap gap-x-5 gap-y-2 @xs:gap-x-8">
          <Total swatch="bg-chart-2" label={tx('dashboard', 'usage.downloaded')} bytes={data.rx} />
          {/* the devices go first, then this, when the widget is short of room */}
          <Total swatch="bg-chart-1" label={tx('dashboard', 'usage.uploaded')} bytes={data.tx} fit={1} />
        </dl>
        {data.top.length === 0 ? (
          <p data-fit className="text-sm text-muted-foreground">
            {tx('dashboard', 'usage.empty')}
          </p>
        ) : (
          <ul className={cn('flex flex-col gap-2.5', EMPTY_GOES)} aria-label={tx('dashboard', 'usage.list')}>
            {data.top.map((r) => (
              <li key={r.key} data-fit className="flex flex-col gap-1">
                <div className="flex items-baseline justify-between gap-3 text-sm">
                  {/* an unnamed device as on Data usage and All devices: so called, its address under it */}
                  <span className="flex min-w-0 flex-col">
                    <span className={cn('truncate', r.name === undefined && 'text-muted-foreground')}>{deviceLabel(r.name)}</span>
                    {r.name === undefined && (
                      <span className="font-mono text-xs break-all text-muted-foreground">{r.address}</span>
                    )}
                  </span>
                  <span className="shrink-0 text-xs text-muted-foreground tabular">
                    <T ns="dashboard" k="clientsCard.downUp" values={{ value: formatBytes(r.rx), value2: formatBytes(r.tx) }} />
                  </span>
                </div>
                <div className="flex h-1.5 gap-0.5 overflow-hidden rounded-full bg-muted" aria-hidden="true">
                  <div className="rounded-full bg-chart-2" style={{ width: `${String((r.rx / most) * 100)}%` }} />
                  <div className="rounded-full bg-chart-1" style={{ width: `${String((r.tx / most) * 100)}%` }} />
                </div>
              </li>
            ))}
          </ul>
        )}
      </div>
    </Widget>
  );
}
