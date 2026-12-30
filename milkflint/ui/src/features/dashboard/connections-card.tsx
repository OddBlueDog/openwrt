import { tx } from '@/i18n/core';
// The router's tracked connections as a widget: the total as a tile, or the busiest devices in a table drawn
// from the same model as the LAN & DHCP page's Connections tab.
import { dashboardQueries } from './queries';
import { useLive } from '@/lib/query/use-live';
import { Link } from '@tanstack/react-router';
import type { ReactElement } from 'react';
import { DataTable } from '@/components/data-table';
import { formatNumber } from '@/lib/format';
import { pageLink, tabLink } from '@/lib/router';
import { cutText, deviceColumns, pollDelay } from '../lan/connections';
import type { LanTab } from '../lan/leases';
import type { Size } from './layout';
import { headroom } from './model';
import { OffNote, Widget, WidgetLink } from './widget';
import { Tile } from './tiles';
import type { Dashboard } from './use-dashboard';

/** At most how many devices it lists at one row tall, and at two (fewer where they don't fit). */
const SHOWN = { 1: 4, 2: 8 } as const;

const CONNECTIONS = tabLink<LanTab>('lan', 'connections', 'settings');

export function ConnectionsCard({ d, size }: { d: Dashboard; size: Size }): ReactElement {
  const { data, error } = useLive(dashboardQueries.connections((last) => pollDelay(10_000, last?.c.cost_ms)));
  const link = <WidgetLink to={CONNECTIONS}>{tx('dashboard', 'sqm.details')}</WidgetLink>;

  if (size.w === 1 && size.h === 1) {
    const counts = d.history.map((s) => s.conntrack);
    const hasHistory = counts.some((v) => v !== undefined);
    const total = data?.c.total ?? d.stats.conntrack.count ?? undefined;
    return (
      <Tile
        route="lan"
        to={CONNECTIONS}
        tone={undefined}
        value={total === undefined ? (error === undefined ? '…' : '–') : formatNumber(total)}
        lines={
          data === undefined
            ? []
            : [
                tx('dashboard', 'connectionsCard.iPv4IPv6', {
                  value: formatNumber(data.c.family.ipv4),
                  value2: formatNumber(data.c.family.ipv6),
                }),
              ]
        }
        spark={
          hasHistory
            ? {
                values: counts,
                max: headroom(counts),
                color: 'var(--chart-1)',
                label: tx('dashboard', 'system.connections'),
                format: (n) => tx('dashboard', 'connections.tracked', { count: Math.round(n) }),
              }
            : undefined
        }
        times={d.history.map((s) => s.t)}
      />
    );
  }
  if (data === undefined) {
    return (
      <Widget>
        {error === undefined ? (
          <p className="px-5 text-sm text-muted-foreground">{tx('dashboard', 'usage.loading')}</p>
        ) : (
          <OffNote action={link}>{tx('dashboard', 'connectionsCard.theRouterDidntSayWhatItsTracking')}</OffNote>
        )}
      </Widget>
    );
  }
  const limit = SHOWN[size.h];
  const shown = Math.min(limit, data.devices.length);
  const cut = cutText(shown, data.devices.length - shown);
  return (
    <Widget status={tx('dashboard', 'connections.tracked', { count: data.c.total })} aside={link}>
      <div className="px-5">
        <DataTable
          label={tx('dashboard', 'tile.busiest.title')}
          columns={deviceColumns}
          rows={data.devices}
          rowKey={(d) => d.key}
          empty={
            <>
              {tx('dashboard', 'connectionsCard.noConnectionsAreTracked')}{' '}
              <Link className="link" {...pageLink('lan')}>
                {tx('dashboard', 'connectionsCard.lANDHCP')}
              </Link>
            </>
          }
          compact
          fit
          limit={limit}
        />
      </div>
      {cut !== '' && (
        <p data-fit className="px-5 text-sm text-muted-foreground">
          {cut}
        </p>
      )}
    </Widget>
  );
}
