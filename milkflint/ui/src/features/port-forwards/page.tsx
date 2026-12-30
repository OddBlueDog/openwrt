import { tx } from '@/i18n/core';
import { carryOn } from '@/i18n/intl';
// The Port forwards page: what the internet can reach at home. It opens on
// the answer (which ports are open to which devices, and whether anything on
// the internet can reach the router at all), then the forwards themselves:
// from the internet, the redirects inside the network, and the ports devices
// opened through UPnP. Opening a port starts from the device, in a side
// sheet. Saves go through the firewall's apply with rollback, as on the
// Firewall page; the hit counts come from the running ruleset.
import { pageLink } from '@/lib/router';
import { useSuspenseQuery } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { DoorOpenIcon, MonitorIcon, RouterIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { PageHeader } from '@/components/layout/page-header';
import { PageBoundary } from '@/components/page-boundary';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import { useLive } from '@/lib/query/use-live';
import type { FirewallData, UpnpMapping } from '../firewall/api';
import { FirewallDialogs } from '../firewall/dialogs';
import type { Actions } from '../firewall/forms';
import { CheckWarnings } from '../firewall/warnings';
import { useFirewallActions } from '../firewall/use-actions';
import { firewallQueries } from '../firewall/queries';
import { ForwardsTable } from './forwards-table';
import { type ForwardsSummary, forwardsSummary, headline } from './summary';

/** Whether anything on the internet can reach the router, and what to do when it can't. */
function Reachable({ s }: { s: ForwardsSummary }): ReactElement {
  const address = s.address ?? '';
  const body =
    s.reach === 'public'
      ? {
          badge: <Badge variant="success">{tx('port-forwards', 'reach.public.badge')}</Badge>,
          text: (
            <>
              {tx('port-forwards', 'page.theRoutersInternetAddressIs')} <span className="font-mono">{address}</span>
              {tx('port-forwards', 'page.openPortsAnswerThere')}
            </>
          ),
        }
      : s.reach === 'none'
        ? {
            badge: <Badge variant="secondary">{tx('port-forwards', 'reach.none.badge')}</Badge>,
            text: (
              <>
                {tx('port-forwards', 'page.theRouterHasNoIPv4InternetAddress')}{' '}
                <Link {...pageLink('internet')} className="font-medium link underline-offset-4">
                  {tx('port-forwards', 'page.checkTheInternetConnection')}
                </Link>
              </>
            ),
          }
        : s.reach === 'cgnat'
          ? {
              badge: <Badge variant="warning">{tx('port-forwards', 'reach.cgnat.badge')}</Badge>,
              text: (
                <>
                  {tx('port-forwards', 'page.theRoutersInternetAddress')} <span className="font-mono">{address}</span>
                  {tx('port-forwards', 'page.isOneYourProviderSharesBetweenCustomers')}
                </>
              ),
            }
          : {
              badge: <Badge variant="warning">{tx('port-forwards', 'reach.cgnat.badge')}</Badge>,
              text: (
                <>
                  {tx('port-forwards', 'page.theRoutersInternetAddress')} <span className="font-mono">{address}</span>
                  {tx('port-forwards', 'page.isAPrivateOneItsBehindAnother')}
                </>
              ),
            };
  return (
    <div className="flex flex-col gap-2">
      <h3 className="text-sm font-medium text-muted-foreground">{tx('port-forwards', 'reach.title')}</h3>
      <div>{body.badge}</div>
      <p className="text-sm text-foreground">{body.text}</p>
    </div>
  );
}

/** The answer: how many ports are open to which devices, and whether the internet can get here at all. */
function Answer({
  data,
  mappings,
  actions,
}: {
  data: FirewallData;
  mappings: readonly UpnpMapping[] | undefined;
  actions: Actions;
}): ReactElement {
  const s = forwardsSummary(data.cfg, data.wanAddress, data.upnp, mappings);
  const name = (ip: string | undefined): string =>
    ip === undefined ? tx('port-forwards', 'answer.thisRouter') : (data.names.byIp.get(ip) ?? ip);
  const sub = [
    s.forwards > 0 || s.off > 0
      ? s.off > 0
        ? tx('port-forwards', 'answer.sub.forwardsOff', { on: s.forwards, off: s.off })
        : tx('port-forwards', 'answer.sub.forwards', { on: s.forwards })
      : undefined,
    s.upnp === undefined
      ? data.upnp === undefined
        ? undefined
        : tx('port-forwards', 'answer.sub.upnpOff')
      : tx('port-forwards', 'page.countPluralOneOtherOpenedByDevices', { count: s.upnp }),
  ].filter((x) => x !== undefined);
  return (
    <Card className="gap-0 py-0">
      <div className="grid lg:grid-cols-[minmax(0,1fr)_22rem]">
        <div className="flex min-w-0 flex-col gap-4 p-5">
          <div className="flex flex-wrap items-start justify-between gap-x-4 gap-y-3">
            <div className="flex min-w-0 flex-col gap-1">
              <h2 className="text-lg font-semibold tracking-tight">{headline(s)}</h2>
              {sub.length > 0 && <p className="text-sm text-muted-foreground">{sub.join(' · ')}</p>}
            </div>
            <Button
              disabled={actions.applying}
              onClick={() => {
                actions.editForward(undefined);
              }}
            >
              <DoorOpenIcon /> {tx('port-forwards', 'answer.openPort')}
            </Button>
          </div>
          {s.destinations.length === 0 ? (
            <p className="text-sm text-muted-foreground">{tx('port-forwards', 'answer.empty')}</p>
          ) : (
            <ul className="flex flex-col divide-y rounded-lg border">
              {s.destinations.map((d) => (
                <li key={d.ip ?? 'router'} className="flex flex-col gap-2 px-3 py-2.5 sm:flex-row sm:items-center sm:gap-4">
                  <span className="flex min-w-0 items-center gap-2 sm:w-56 sm:shrink-0">
                    {d.ip === undefined ? (
                      <RouterIcon className="size-4 shrink-0 text-muted-foreground" />
                    ) : (
                      <MonitorIcon className="size-4 shrink-0 text-muted-foreground" />
                    )}
                    <span className="truncate text-sm font-medium">{name(d.ip)}</span>
                    {d.ip !== undefined && name(d.ip) !== d.ip && (
                      <span className="truncate font-mono text-xs text-muted-foreground">{d.ip}</span>
                    )}
                  </span>
                  <span className="flex min-w-0 flex-wrap gap-1.5">
                    {d.ports.map((p, i) => (
                      <span
                        key={`${p.text}-${String(i)}`}
                        title={p.name}
                        className="inline-flex h-6 items-center gap-1.5 rounded-md border bg-muted/60 px-2 text-xs whitespace-nowrap tabular"
                      >
                        {p.text}
                        {p.upnp && <span className="text-muted-foreground">UPnP</span>}
                      </span>
                    ))}
                    {d.dmz && <Badge variant="warning">{tx('port-forwards', 'answer.dmz')}</Badge>}
                  </span>
                </li>
              ))}
            </ul>
          )}
        </div>
        <div className="border-t p-5 lg:border-t-0 lg:border-l">
          <Reachable s={s} />
        </div>
      </div>
    </Card>
  );
}

const noop = (): void => undefined;

export function PortForwardsPage(): ReactElement {
  return (
    <>
      <PageHeader title={tx('port-forwards', 'header.title')} description={tx('port-forwards', 'header.description')} />
      <PageBoundary>
        <PortForwards />
      </PageBoundary>
    </>
  );
}

function PortForwards(): ReactElement {
  const { data } = useSuspenseQuery(firewallQueries.config());
  const counters = useLive(firewallQueries.counters());
  const mappings = useLive(firewallQueries.upnpMappings());
  const warnings = useLive(firewallQueries.warnings());
  // a save refreshes every read (useApply): nothing more to do here
  const { state, actions, dialog, setDialog, save, submit } = useFirewallActions(noop);

  return (
    <div className="flex flex-col gap-4">
      <ApplyStatus state={state} />
      <CheckWarnings warnings={warnings.data} />
      <Answer data={data} mappings={mappings.data} actions={actions} />
      <ForwardsTable data={data} counters={counters.data} mappings={mappings.data} actions={actions} />
      <p className="text-sm text-muted-foreground">
        {tx('port-forwards', 'page.rulesForWhatMayReachTheRouter')}{' '}
        <Link {...pageLink('firewall')} className="font-medium link underline-offset-4">
          {tx('port-forwards', 'page.firewall')}
        </Link>
        {carryOn(tx('port-forwards', 'page.page'))}
      </p>
      <FirewallDialogs
        dialog={dialog}
        data={data}
        confirm={actions.confirm}
        onClose={() => {
          setDialog(undefined);
        }}
        onSave={save}
        onSubmit={submit}
      />
    </div>
  );
}
