import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { formatLocale } from '@/i18n/intl';
// The Firewall page's opening answer, in plain words from the live config:
// whether the internet can start connections to the router and to your
// devices, and whose rules there are.
import { Link } from '@tanstack/react-router';
import { ChevronRightIcon, GlobeIcon, type LucideIcon, MonitorSmartphoneIcon, RouterIcon } from 'lucide-react';
import type { ReactElement, ReactNode } from 'react';
import { Badge } from '@/components/ui/badge';
import { Card } from '@/components/ui/card';
import { pageLink } from '@/lib/router';
import type { FirewallData } from './api';
import { zoneTitle } from './model';
import { firewallSummary, type Inbound, namesText, type Reach } from './summary';

function Destination({
  icon: Icon,
  title,
  status,
  children,
  actions,
}: {
  icon: LucideIcon;
  title: string;
  status: ReactNode;
  children: ReactNode;
  actions: ReactNode;
}): ReactElement {
  return (
    <div className="relative grid min-w-0 grid-cols-[auto_minmax(0,1fr)] items-center gap-x-3 gap-y-1 py-3 @2xl:after:hidden @3xl:grid-cols-[auto_minmax(0,1fr)_auto] [&:not(:last-child)]:after:absolute [&:not(:last-child)]:after:-left-5 [&:not(:last-child)]:after:h-full [&:not(:last-child)]:after:border-l [&:not(:last-child)]:after:border-rule">
      <span aria-hidden className="absolute top-0 -left-5 h-1/2 w-4 rounded-bl-lg border-b border-l border-rule @2xl:hidden" />
      <Icon className="size-5 text-muted-foreground @2xl:size-6" />
      <div className="min-w-0">
        <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
          <h2 className="text-sm font-semibold">{title}</h2>
          {status}
        </div>
        <p className="mt-1 text-sm wrap-anywhere text-muted-foreground">{children}</p>
      </div>
      <div className="col-start-2 flex flex-wrap items-center gap-x-3 text-sm font-medium @3xl:col-start-3">{actions}</div>
    </div>
  );
}

const reachBadge: Record<Reach, ReactElement> = {
  get closed() {
    return <Badge variant="success">{tx('firewall', 'answer.reach.closed')}</Badge>;
  },
  get some() {
    return <Badge variant="info">{tx('firewall', 'answer.reach.some')}</Badge>;
  },
  get open() {
    return <Badge variant="destructive">{tx('firewall', 'answer.reach.open')}</Badge>;
  },
};

const openwrtTail = (n: number): string =>
  n === 0 ? '.' : tx('firewall', 'answer.apartFromCountPluralOneOtherFrom', { count: n });

export function FirewallAnswer({
  data,
  upnp,
  onReview,
}: {
  data: FirewallData;
  upnp: number;
  onReview: (target: Inbound) => void;
}): ReactElement {
  const s = firewallSummary(data.cfg, data.upnp === true ? upnp : 0);
  const review = (target: Inbound): ReactElement => (
    <button
      type="button"
      className="inline-flex min-h-8 cursor-pointer items-center gap-1 link"
      aria-label={
        tx('firewall', 'rules.review') +
        ' · ' +
        tx('firewall', target === 'router' ? 'answer.router.title' : 'answer.devices.title')
      }
      onClick={() => {
        onReview(target);
      }}
    >
      {tx('firewall', 'rules.review')} <ChevronRightIcon className="size-4" />
    </button>
  );
  const zones = (
    <Link {...pageLink('firewall', 'zones')} className="inline-flex min-h-8 items-center gap-1 link">
      {tx('firewall', 'tabs.zones')} <ChevronRightIcon className="size-4" />
    </Link>
  );
  const forwards = (
    <Link {...pageLink('port-forwards')} className="inline-flex min-h-8 items-center gap-1 link">
      {tx('firewall', 'page.portForwards')} <ChevronRightIcon className="size-4" />
    </Link>
  );
  const { router, devices, rules } = s;

  const routerText =
    router.reach === 'open'
      ? tx('firewall', 'answer.router.open')
      : router.reach === 'some'
        ? tx('firewall', 'answer.openThrough', {
            value: new Intl.ListFormat(formatLocale()).format(
              [
                router.opened.length > 0 ? namesText(router.opened) : undefined,
                router.forwards > 0 ? tx('firewall', 'answer.item.forwards', { count: router.forwards }) : undefined,
              ].filter((x) => x !== undefined),
            ),
            value2: openwrtTail(router.openwrt),
          })
        : tx('firewall', 'answer.nothingOnTheInternetCanStartA', { value: openwrtTail(router.openwrt) });

  const opened = [
    devices.forwards > 0 ? tx('firewall', 'answer.item.forwards', { count: devices.forwards }) : undefined,
    devices.upnp > 0 ? tx('firewall', 'answer.countPluralOneOtherOpenedByDevices', { count: devices.upnp }) : undefined,
    devices.opened.length > 0
      ? `${tx('firewall', 'rules.chain.size', { count: devices.opened.length })} (${namesText(devices.opened)})`
      : undefined,
  ].filter((x) => x !== undefined);
  const devicesText =
    devices.reach === 'open'
      ? tx('firewall', 'answer.anyConnectionFromTheInternetMayGo', {
          value: new Intl.ListFormat(formatLocale()).format(devices.zones.map((z) => zoneTitle(z, data.cfg))),
        })
      : devices.reach === 'some'
        ? tx('firewall', 'answer.openThrough2', {
            value: new Intl.ListFormat(formatLocale()).format(opened),
            value2: devices.dmz ? tx('firewall', 'answer.oneOfThemEveryPortDMZ') : '',
          })
        : tx('firewall', 'answer.onlyRepliesToWhatTheyStartedGet', { value: openwrtTail(devices.openwrt) });

  const extra = [
    rules.page > 0 ? tx('firewall', 'answer.madeByOtherMilkFlintPages', { page: String(rules.page) }) : undefined,
    rules.off > 0 ? tx('firewall', 'answer.turnedOff', { off: String(rules.off) }) : undefined,
    rules.blocks > 0 ? tx('firewall', 'answer.countPluralOneOtherBlockedFromThe', { count: rules.blocks }) : undefined,
  ].filter((x) => x !== undefined);

  return (
    <Card className="@container gap-0 py-0">
      <div className="grid items-center px-4 pt-4 @2xl:grid-cols-[auto_5rem_minmax(0,1fr)] @2xl:px-5 @2xl:py-1">
        <div className="flex items-center gap-3">
          <GlobeIcon className="size-6 text-primary @2xl:size-8" strokeWidth={1.5} />
          <div className="flex flex-wrap items-baseline gap-x-2 @2xl:block">
            <h2 className="font-semibold">{tx('firewall', 'zone.title.wan')}</h2>
            <p className="text-xs text-muted-foreground">{tx('firewall', 'answer.connections')}</p>
          </div>
        </div>
        <div aria-hidden className="relative mx-3 hidden h-1/2 items-center @2xl:flex">
          <div className="w-2/5 border-t border-rule" />
          <div className="h-full grow rounded-l-xl border-y border-l border-rule" />
          <span className="absolute left-2/5 size-1.5 -translate-x-1/2 rounded-full bg-primary" />
        </div>
        <div className="relative ml-8 min-w-0 @2xl:ml-0 [&>div+div]:border-t">
          <Destination
            icon={RouterIcon}
            title={tx('firewall', 'answer.router.title')}
            status={reachBadge[router.reach]}
            actions={
              router.reach === 'open' ? (
                zones
              ) : (
                <>
                  {review('router')}
                  {router.forwards > 0 && forwards}
                </>
              )
            }
          >
            {routerText}
          </Destination>
          <Destination
            icon={MonitorSmartphoneIcon}
            title={tx('firewall', 'answer.devices.title')}
            status={
              devices.dmz && devices.reach !== 'open' ? (
                <Badge variant="warning">{tx('firewall', 'answer.devices.dmzBadge')}</Badge>
              ) : (
                reachBadge[devices.reach]
              )
            }
            actions={
              <>
                {devices.reach === 'open' ? zones : devices.opened.length > 0 && review('devices')}
                {forwards}
              </>
            }
          >
            {devicesText}
          </Destination>
        </div>
      </div>
      <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1 border-t px-4 py-2.5 text-xs text-muted-foreground @2xl:px-5">
        <span className="font-medium text-foreground">{tx('firewall', 'tabs.rules')}</span>
        <span className="tabular">
          <T
            ns="firewall"
            k="answer.fromOpenWrt"
            values={{
              value:
                rules.own === 0
                  ? tx('firewall', 'answer.noneOfYours')
                  : tx('firewall', 'answer.ofYours', { own: String(rules.own) }),
              openwrt: String(rules.openwrt),
            }}
          />
        </span>
        {extra.length > 0 && <span>{extra.join(' · ')}</span>}
      </div>
    </Card>
  );
}
