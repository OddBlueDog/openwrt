import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// The internet connection in detail: what it carries now (against Smart
// Queue's limits while it shapes), the router's addresses on it, how long
// it's been connected and how. In access point mode, the link to the main
// router instead.
import { Link } from '@tanstack/react-router';
import type { ReactElement, ReactNode } from 'react';
import { CopyButton } from '@/components/copy-button';
import { Progress } from '@/components/ui/progress';
import { ipv4, wanIpv6 } from '@/lib/api/network';
import { formatBitrate, formatDuration } from '@/lib/format';
import { pageLink } from '@/lib/router';
import { cn } from '@/lib/utils';
import { wanBehindNat } from '../firewall/api';
import { useUsbLine } from '../usb-internet/use-usb-line';
import type { Dashboard } from './use-dashboard';
import { StateBadge, Way, Widget, WidgetLink } from './widget';
import { useWidgetInfo } from './widget-info';

function Row({ label, children }: { label: string; children: ReactNode }): ReactElement {
  return (
    // a value with no room beside its label goes under it, whole (an IPv6 address may still break, being long)
    // one narrow column: the value under its label, from the left
    <div
      data-fit
      className="flex flex-wrap items-baseline justify-between gap-x-4 py-1.5 text-sm narrow:flex-col narrow:items-start"
    >
      <dt className="shrink-0 text-muted-foreground">{label}</dt>
      <dd className="ml-auto min-w-0 text-right font-medium break-words tabular narrow:ml-0 narrow:text-left">{children}</dd>
    </div>
  );
}

function Rate({ dir, rate, limit }: { dir: 'down' | 'up'; rate: number | undefined; limit: number | undefined }): ReactElement {
  return (
    <div className="flex flex-col gap-1.5">
      {/* in one column the figures go under the label, each whole */}
      <div className="flex flex-wrap items-baseline justify-between gap-x-3 text-sm">
        <span className="whitespace-nowrap text-muted-foreground">
          <Way dir={dir} /> {dir === 'down' ? tx('dashboard', 'tile.internet.spark') : tx('dashboard', 'sqm.upload')}{' '}
          {tx('dashboard', 'internetDetailsCard.now')}
        </span>
        <span className="ml-auto font-medium whitespace-nowrap tabular narrow:ml-0">
          {rate === undefined ? '—' : formatBitrate(rate)}
          {limit !== undefined && (
            <span className="font-normal text-muted-foreground">
              <T ns="dashboard" k="internetDetailsCard.of" values={{ value: formatBitrate(limit) }} />
            </span>
          )}
        </span>
      </div>
      {limit !== undefined && (
        <Progress
          value={rate === undefined ? 0 : (rate / limit) * 100}
          aria-label={tx('dashboard', 'internetDetailsCard.shareOfSmartQueuesLimit', {
            value: dir === 'down' ? tx('dashboard', 'tile.internet.spark') : tx('dashboard', 'sqm.upload'),
          })}
          indicatorClassName={dir === 'down' ? 'bg-chart-2' : 'bg-chart-1'}
        />
      )}
    </div>
  );
}

/** A line between the rows that show (a row that doesn't fit is hidden, and takes no line with it). */
const ROWS = 'flex flex-col [&>*:not(:first-child)]:border-t';

const protoName: Record<string, string> = {
  get dhcp(): string {
    return tx('dashboard', 'details.proto.dhcp');
  },
  get dhcpv6(): string {
    return tx('dashboard', 'details.proto.dhcp');
  },
  pppoe: 'PPPoE',
  get static(): string {
    return tx('dashboard', 'details.proto.static');
  },
  get qmi(): string {
    return tx('usb-internet', 'kind.modem');
  },
  get mbim(): string {
    return tx('usb-internet', 'kind.modem');
  },
};

export function InternetDetailsCard({ d, ap }: { d: Dashboard; ap: boolean }): ReactElement {
  const latest = d.history[d.history.length - 1];
  const tall = useWidgetInfo().size.h === 2;
  const usb = useUsbLine(d.wan, d.wanUsb);

  if (ap) {
    const gateway = d.lan?.route?.find((r) => r.target === '0.0.0.0' && r.mask === 0)?.nexthop;
    const lanIp = ipv4(d.lan)?.split('/')[0];
    const online = d.lan?.up === true && gateway !== undefined;
    return (
      <Widget
        title={tx('dashboard', 'glance.mainRouter')}
        aside={
          <>
            <StateBadge tone={online ? 'success' : 'destructive'}>
              {online ? tx('dashboard', 'state.connected') : tx('dashboard', 'state.notConnected')}
            </StateBadge>
            <WidgetLink to={pageLink('mode')}>{tx('dashboard', 'details.mode')}</WidgetLink>
          </>
        }
      >
        <dl className={cn(ROWS, 'px-5')}>
          <Row label={tx('dashboard', 'glance.mainRouter')}>
            {gateway === undefined ? (
              '—'
            ) : (
              <span className="inline-flex max-w-full items-center justify-end gap-1 narrow:justify-start">
                <span>{gateway}</span>
                <CopyButton value={gateway} label={tx('dashboard', 'internetDetailsCard.mainRouterAddress')} />
              </span>
            )}
          </Row>
          <Row label={tx('dashboard', 'details.thisRouter')}>
            {lanIp === undefined ? (
              tx('dashboard', 'details.noIpv4')
            ) : (
              <span className="inline-flex max-w-full items-center justify-end gap-1 narrow:justify-start">
                <span>{lanIp}</span>
                <CopyButton value={lanIp} label={tx('dashboard', 'internetDetailsCard.thisRouterAddress')} />
              </span>
            )}
          </Row>
          {d.lan?.uptime !== undefined && (
            <Row label={tx('dashboard', 'details.connectedFor')}>{formatDuration(d.lan.uptime)}</Row>
          )}
        </dl>
      </Widget>
    );
  }

  const wan = d.wan;
  const online = wan?.up === true;
  const v4 = ipv4(wan)?.split('/')[0];
  const behind = wanBehindNat(v4);
  // many providers give the router no IPv6 address of its own, only a range for the devices
  const v6 = wanIpv6([d.wan6, wan]);
  const v6Addr = v6.address?.split('/')[0];
  const gateway = wan?.route?.find((r) => r.target === '0.0.0.0' && r.mask === 0)?.nexthop;
  const down = d.cake.find((c) => c.download);
  const up = d.cake.find((c) => !c.download);
  // one row tall: the details only (the Internet widget has the rates)
  const rates = online && tall;

  return (
    <Widget
      aside={
        <>
          <StateBadge tone={wan === undefined ? 'off' : online ? 'success' : 'destructive'}>
            {wan === undefined
              ? tx('dashboard', 'state.notSetUp')
              : online
                ? tx('dashboard', 'state.online')
                : tx('dashboard', 'state.offline')}
          </StateBadge>
          <WidgetLink to={pageLink('internet')}>{tx('dashboard', 'glance.internet')}</WidgetLink>
        </>
      }
    >
      <div className="flex flex-1 flex-col gap-4 px-5">
        {rates && (
          <div className="flex flex-col gap-3">
            <Rate dir="down" rate={latest?.wanDown} limit={down?.bandwidth} />
            <Rate dir="up" rate={latest?.wanUp} limit={up?.bandwidth} />
          </div>
        )}
        {/* the details at the foot, under the rates, however tall its cell */}
        <dl className={cn(ROWS, rates && 'mt-auto')}>
          <Row label={behind === undefined ? tx('dashboard', 'details.publicAddress') : tx('dashboard', 'details.wanAddress')}>
            {v4 === undefined ? (
              tx('dashboard', 'details.noIpv4')
            ) : (
              <span className="inline-flex max-w-full items-center justify-end gap-1 narrow:justify-start">
                <span>{v4}</span>
                <CopyButton
                  value={v4}
                  label={
                    behind === undefined
                      ? tx('dashboard', 'internetDetailsCard.publicAddress')
                      : tx('dashboard', 'details.wanAddress')
                  }
                />
              </span>
            )}
            {behind !== undefined && (
              <span className="block text-xs font-normal text-muted-foreground">
                {behind === 'cgnat' ? tx('dashboard', 'details.cgnat') : tx('dashboard', 'details.private')}
              </span>
            )}
          </Row>
          {/* an IPv6 address may break anywhere rather than overflow */}
          {(v6Addr !== undefined || v6.range === undefined) && (
            <Row label="IPv6">
              {v6Addr === undefined ? (
                tx('dashboard', 'tile.temperature.none')
              ) : (
                <span className="inline-flex max-w-full items-start justify-end gap-1 narrow:justify-start">
                  <span className="min-w-0 break-all">{v6Addr}</span>
                  <CopyButton value={v6Addr} label={tx('dashboard', 'clientsCard.iPv6Address')} className="mt-0.5" />
                </span>
              )}
            </Row>
          )}
          {v6.range !== undefined && (
            <Row label={tx('dashboard', 'details.ipv6Range')}>
              <span className="inline-flex max-w-full items-start justify-end gap-1 narrow:justify-start">
                <span className="min-w-0 break-all">{v6.range}</span>
                <CopyButton value={v6.range} label={tx('dashboard', 'details.ipv6Range')} className="mt-0.5" />
              </span>
            </Row>
          )}
          {online && wan.uptime !== undefined && (
            <Row label={tx('dashboard', 'details.connectedFor')}>{formatDuration(wan.uptime)}</Row>
          )}
          {wan !== undefined && <Row label={tx('dashboard', 'details.connection')}>{protoName[wan.proto] ?? wan.proto}</Row>}
          {usb !== undefined && <Row label={tx('usb-internet', 'home.mobile')}>{usb}</Row>}
          {gateway !== undefined && (
            <Row label={tx('dashboard', 'details.gateway')}>
              <span className="inline-flex max-w-full items-center justify-end gap-1 narrow:justify-start">
                <span>{gateway}</span>
                <CopyButton value={gateway} label={tx('dashboard', 'internetDetailsCard.gatewayAddress')} />
              </span>
            </Row>
          )}
          <Row label={tx('dashboard', 'path.sqm.name')}>
            {d.cake.length === 0 ? (
              <Link {...pageLink('sqm')} className="link">
                {d.queuesOk
                  ? tx('dashboard', 'details.sqmOff')
                  : tx('dashboard', 'internetDetailsCard.unableToConfirmQueueState')}
              </Link>
            ) : (
              <>
                <T
                  ns="dashboard"
                  k="internetDetailsCard.downUp"
                  values={{
                    value: down?.bandwidth === undefined ? tx('dashboard', 'path.sqm.noLimit') : formatBitrate(down.bandwidth),
                    value2: up?.bandwidth === undefined ? tx('dashboard', 'path.sqm.noLimit') : formatBitrate(up.bandwidth),
                  }}
                />
              </>
            )}
          </Row>
        </dl>
      </div>
    </Widget>
  );
}
