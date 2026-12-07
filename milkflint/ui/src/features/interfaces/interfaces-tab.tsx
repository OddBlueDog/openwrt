// The Interfaces tab: every interface but loopback with its state, protocol,
// device and addresses, the page it's set up on, and Start, Stop and Restart.
// Stopping asks first, and says so when the interface carries the internet
// or (maybe) this page.
import { ExternalLinkIcon, PlayIcon, RotateCwIcon, SquareIcon } from 'lucide-react';
import { type ReactElement, useMemo, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { type Column, DataTable } from '@/components/data-table';
import { Freshness } from '@/components/freshness';
import { Badge } from '@/components/ui/badge';
import { Card } from '@/components/ui/card';
import { formatDuration } from '@/lib/format';
import type { NetworkInterface } from '@/lib/api/network';
import type { Live } from '@/lib/query/use-live';
import { pageHost } from '@/lib/router-url';
import { ConfirmDialog } from '../firewall/parts';
import { OriginMark, RowButton } from '../firewall/table-parts';
import { LUCI_INTERFACES } from '../vlans/luci-sheet';
import type { NetworkConfig } from './api';
import { type InterfaceRow, interfaceRows, protocolLabel, servesPage } from './model';
import { type InterfaceAction, useInterfaceAction } from './queries';

function State({ row }: { row: InterfaceRow }): ReactElement {
  switch (row.state) {
    case undefined:
      return <span className="text-muted-foreground">—</span>;
    case 'up':
      return (
        <span className="flex flex-wrap items-center gap-x-2 gap-y-1">
          <Badge variant="success">Up</Badge>
          {row.uptime !== undefined && (
            <span className="text-xs text-muted-foreground tabular">{formatDuration(row.uptime)}</span>
          )}
        </span>
      );
    case 'starting':
      return <Badge variant="warning">Starting</Badge>;
    case 'disabled':
      return <Badge variant="secondary">Turned off</Badge>;
    case 'down':
      return (
        <span className="flex flex-col items-start gap-1">
          <Badge variant="outline">Down</Badge>
          {row.errors.length > 0 && <span className="text-xs text-destructive">{row.errors.join(' ')}</span>}
        </span>
      );
  }
}

/** The page that keeps it, or LuCI for one made there. */
function SetUpOn({ row }: { row: InterfaceRow }): ReactElement {
  if (row.keeper !== undefined) return <OriginMark origin={row.keeper} />;
  return (
    <a
      href={LUCI_INTERFACES}
      className="inline-flex h-5 items-center gap-1 rounded-full border px-2 text-xs whitespace-nowrap underline-offset-4 hover:underline"
      title="Set up in LuCI or by a package: edit it in LuCI"
    >
      LuCI <ExternalLinkIcon className="size-3" aria-hidden />
    </a>
  );
}

export function InterfacesTab({ data, live }: { data: NetworkConfig; live: Live<NetworkInterface[]> }): ReactElement {
  const { mutate, isPending: busy, error, variables } = useInterfaceAction();
  const [stopping, setStopping] = useState<InterfaceRow>();
  // loopback is the router's own: nothing to start or stop
  const rows = useMemo(
    () => interfaceRows(data.network, data.milkflint, live.data).filter((r) => r.name !== 'loopback'),
    [data, live.data],
  );
  const host = pageHost();

  const columns = useMemo((): Column<InterfaceRow>[] => {
    const run = (name: string, action: InterfaceAction): void => {
      mutate({ name, action });
    };
    return [
      {
        label: 'Interface',
        cell: (r) => (
          <span className="flex min-w-0 flex-col">
            <span className="font-mono text-sm font-medium">{r.name}</span>
            {r.label !== undefined && <span className="truncate text-xs text-muted-foreground">{r.label}</span>}
          </span>
        ),
        sort: (r) => r.name,
      },
      { label: 'State', cell: (r) => <State row={r} /> },
      {
        label: 'Protocol',
        cell: (r) => (
          <span className="flex flex-col">
            <span>{protocolLabel(r.proto)}</span>
            {r.device !== undefined && <span className="font-mono text-xs text-muted-foreground">{r.device}</span>}
          </span>
        ),
        sort: (r) => protocolLabel(r.proto),
      },
      {
        label: 'Addresses',
        cell: (r) =>
          r.addresses.length === 0 ? (
            <span className="text-muted-foreground">—</span>
          ) : (
            <span className="flex flex-col font-mono text-xs">
              {r.addresses.map((a) => (
                <span key={a} className="break-all">
                  {a}
                </span>
              ))}
            </span>
          ),
      },
      { label: 'Set up on', cell: (r) => <SetUpOn row={r} /> },
      {
        label: 'Start, stop and restart',
        hidden: true,
        className: 'w-24 text-right',
        cell: (r) => (
          <span className="inline-flex items-center justify-end">
            {(r.state === 'up' || r.state === 'starting') && (
              <>
                <RowButton
                  label={`Restart ${r.name}`}
                  icon={RotateCwIcon}
                  disabled={busy}
                  onClick={() => {
                    run(r.name, 'restart');
                  }}
                />
                <RowButton
                  label={`Stop ${r.name}`}
                  icon={SquareIcon}
                  disabled={busy}
                  onClick={() => {
                    setStopping(r);
                  }}
                />
              </>
            )}
            {r.state === 'down' && (
              <RowButton
                label={`Start ${r.name}`}
                icon={PlayIcon}
                disabled={busy}
                onClick={() => {
                  run(r.name, 'start');
                }}
              />
            )}
          </span>
        ),
      },
    ];
  }, [mutate, busy]);

  return (
    <Card className="pb-0">
      <CardHeading
        title="Interfaces"
        description="Each is set up on the page it names; one made in LuCI is edited in LuCI."
        status={
          <span className="text-xs text-muted-foreground">
            <Freshness at={live.at} next={live.next} />
          </span>
        }
      />
      {error !== null && (
        <p role="alert" className="px-6 pb-3 text-sm text-destructive">
          Couldn’t {variables.action} {variables.name}: {error.message}
        </p>
      )}
      <DataTable
        label="Interfaces"
        columns={columns}
        rows={rows}
        rowKey={(r) => r.name}
        empty={<p className="py-6 text-center text-sm text-muted-foreground">No interfaces.</p>}
        framed={false}
        inset
        wide="lg"
      />
      {stopping !== undefined && (
        <ConfirmDialog
          title={`Stop ${stopping.name}?`}
          action="Stop"
          onClose={() => {
            setStopping(undefined);
          }}
          onConfirm={() => {
            mutate({ name: stopping.name, action: 'stop' });
            setStopping(undefined);
          }}
        >
          <p>It stays stopped until you start it again or the router restarts.</p>
          {stopping.name === 'wan' && <p>Your devices have no internet while it’s stopped.</p>}
          {stopping.name === 'wan6' && <p>Your devices have no IPv6 internet while it’s stopped.</p>}
          {servesPage(stopping, host) === true && (
            <p className="font-medium text-foreground">
              This page reaches the router through it, so the page stops answering: start it again from another network, or
              restart the router.
            </p>
          )}
          {servesPage(stopping, host) === undefined && (
            <p className="font-medium text-foreground">
              If this page reaches the router through it, the page stops answering: start it again from another network, or
              restart the router.
            </p>
          )}
        </ConfirmDialog>
      )}
    </Card>
  );
}
