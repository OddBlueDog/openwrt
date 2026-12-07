// Static routes: the routes in /etc/config/network, IPv4 then IPv6, each with
// whether it's in use now (netifd adds a route while its interface is up). A
// row opens its side sheet; Add a route opens an empty one. A VPN tunnel's
// own routes are shown, and left to Send through a VPN.
import { useSuspenseQuery } from '@tanstack/react-query';
import { PlusIcon, SquarePenIcon } from 'lucide-react';
import { type ReactElement, useMemo, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { type Column, DataTable } from '@/components/data-table';
import { PageHeader } from '@/components/layout/page-header';
import { PageBoundary } from '@/components/page-boundary';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import { useApply } from '@/hooks/use-apply';
import type { Change } from '@/lib/api/uci';
import { useLive } from '@/lib/query/use-live';
import { cn } from '@/lib/utils';
import { ConfirmDialog } from '../firewall/parts';
import { OnSwitch, OriginMark, RowButton } from '../firewall/table-parts';
import { internetQueries } from '../internet/queries';
import { type InterfaceRow, interfaceRows, keeperOf } from '../interfaces/model';
import { interfacesQueries } from '../interfaces/queries';
import { RouteSheet } from './route-sheet';
import { deleteChanges, enabledChanges, type Route, routesOf } from './model';

function InUse({ r, iface }: { r: Route; iface: InterfaceRow | undefined }): ReactElement {
  const vpn = r.vpn ? keeperOf(r.interface ?? '') : undefined;
  if (vpn !== undefined) return <OriginMark origin={vpn} />;
  if (!r.enabled) return <Badge variant="secondary">Off</Badge>;
  if (iface?.state === undefined) return <span className="text-muted-foreground">—</span>;
  if (iface.state === 'up') return <Badge variant="success">In use</Badge>;
  if (iface.state === 'disabled') return <Badge variant="outline">{iface.name} is turned off</Badge>;
  return (
    <Badge variant="outline" title={`netifd adds it once ${iface.name} is up`}>
      Waiting for {iface.name}
    </Badge>
  );
}

export function StaticRoutesPage(): ReactElement {
  return (
    <>
      <PageHeader
        title="Static routes"
        description="Reach a network through another router at home, or straight out of an interface."
      />
      <PageBoundary>
        <StaticRoutes />
      </PageBoundary>
    </>
  );
}

/** The sheet: a route's section, or a new route. */
type Open = { route: Route } | { route: undefined };

function StaticRoutes(): ReactElement {
  const { data } = useSuspenseQuery(interfacesQueries.config());
  const live = useLive(internetQueries.interfaces());
  const { state, apply } = useApply();
  const [open, setOpen] = useState<Open>();
  const [deleting, setDeleting] = useState<Route>();
  const routes = useMemo(() => routesOf(data.network), [data.network]);
  const interfaces = useMemo(() => interfaceRows(data.network, data.milkflint, live.data), [data, live.data]);
  const applying = state.phase === 'applying';

  const submit = async (changes: Change[]): Promise<string | undefined> => {
    const end = await apply(changes);
    if (end.phase === 'failed') return end.message;
    setOpen(undefined);
    return undefined;
  };

  const columns = useMemo((): Column<Route>[] => {
    const ifaceOf = (r: Route): InterfaceRow | undefined => interfaces.find((i) => i.name === r.interface);
    return [
      {
        label: 'Network',
        cell: (r) => (
          <span className="flex min-w-0 flex-col">
            <span className={cn('font-mono text-sm font-medium break-all', !r.enabled && 'text-muted-foreground')}>
              {r.target}
            </span>
            {(r.table !== undefined || r.others.length > 0) && (
              <span className="font-mono text-xs text-muted-foreground">
                {[r.table === undefined ? undefined : `table ${r.table}`, ...r.others].filter((x) => x !== undefined).join(', ')}
              </span>
            )}
          </span>
        ),
        sort: (r) => r.target,
      },
      {
        label: 'Gateway',
        cell: (r) =>
          r.gateway === undefined ? (
            <span className="text-muted-foreground">None: on the interface</span>
          ) : (
            <span className="font-mono text-xs break-all">{r.gateway}</span>
          ),
        sort: (r) => r.gateway,
      },
      {
        label: 'Interface',
        cell: (r) => (
          <span className="flex flex-col">
            <span className="font-mono text-xs">{r.interface ?? '—'}</span>
            {ifaceOf(r)?.label !== undefined && <span className="text-xs text-muted-foreground">{ifaceOf(r)?.label}</span>}
          </span>
        ),
        sort: (r) => r.interface,
      },
      { label: 'Metric', cell: (r) => <span className="tabular">{r.metric ?? '—'}</span>, sort: (r) => Number(r.metric ?? 0) },
      { label: 'In use', cell: (r) => <InUse r={r} iface={ifaceOf(r)} /> },
      {
        label: 'On',
        hidden: true,
        className: 'w-24 text-right',
        cell: (r) =>
          r.vpn ? null : (
            <span className="inline-flex items-center justify-end gap-1">
              <OnSwitch
                on={r.enabled}
                name={r.target}
                disabled={applying}
                onToggle={() => {
                  void apply(enabledChanges(r, !r.enabled, data.network));
                }}
              />
              <RowButton
                label={`Edit ${r.target}`}
                icon={SquarePenIcon}
                onClick={() => {
                  setOpen({ route: r });
                }}
              />
            </span>
          ),
      },
    ];
  }, [interfaces, applying, apply, data.network]);

  return (
    <div className="flex flex-col gap-4">
      <ApplyStatus state={state} />
      <Card className="pb-0">
        <CardHeading
          title="Routes"
          description="Kept in /etc/config/network, where LuCI’s Routing page shows them too."
          action={
            <Button
              size="sm"
              disabled={applying}
              onClick={() => {
                setOpen({ route: undefined });
              }}
            >
              <PlusIcon /> Add a route
            </Button>
          }
        />
        <DataTable
          label="Static routes"
          columns={columns}
          rows={routes}
          rowKey={(r) => r.section}
          empty={
            <p className="mx-auto max-w-md py-6 text-center text-sm text-muted-foreground">
              No static routes. The router reaches the internet and its own networks without one: add one for a network behind
              another router at home.
            </p>
          }
          framed={false}
          inset
          wide="lg"
          rowProps={(r) => ({
            className: r.vpn ? undefined : 'cursor-pointer',
            onClick: (e) => {
              if (r.vpn || (e.target as HTMLElement).closest('button, a, [role="switch"]') !== null) return;
              setOpen({ route: r });
            },
          })}
        />
      </Card>
      {open !== undefined && (
        <RouteSheet
          key={open.route?.section ?? 'new'}
          route={open.route}
          interfaces={interfaces}
          network={data.network}
          applying={applying}
          onClose={() => {
            setOpen(undefined);
          }}
          onSubmit={submit}
          onDelete={() => {
            setDeleting(open.route);
          }}
        />
      )}
      {deleting !== undefined && (
        <ConfirmDialog
          title={`Delete the route to ${deleting.target}?`}
          action="Delete"
          onClose={() => {
            setDeleting(undefined);
          }}
          onConfirm={() => {
            setDeleting(undefined);
            setOpen(undefined);
            void apply(deleteChanges(deleting));
          }}
        >
          <p>It’s gone for good; turning it off keeps it for later.</p>
        </ConfirmDialog>
      )}
    </div>
  );
}
