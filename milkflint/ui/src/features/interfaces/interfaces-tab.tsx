import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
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
import { type InterfaceRow, interfaceRows, protocolLabel, servesPage, stopUplinkWarning } from './model';
import { type InterfaceAction, useInterfaceAction } from './queries';

function State({ row }: { row: InterfaceRow }): ReactElement {
  switch (row.state) {
    case undefined:
      return <span className="text-muted-foreground">—</span>;
    case 'up':
      return (
        <span className="flex flex-wrap items-center gap-x-2 gap-y-1">
          <Badge variant="success">{tx('interfaces', 'devicesTab.up')}</Badge>
          {row.uptime !== undefined && (
            <span className="text-xs text-muted-foreground tabular">{formatDuration(row.uptime)}</span>
          )}
        </span>
      );
    case 'starting':
      return <Badge variant="warning">{tx('interfaces', 'interfacesTab.starting')}</Badge>;
    case 'disabled':
      return <Badge variant="secondary">{tx('interfaces', 'interfacesTab.turnedOff')}</Badge>;
    case 'down':
      return (
        <span className="flex flex-col items-start gap-1">
          <Badge variant="outline">{tx('interfaces', 'devicesTab.down')}</Badge>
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
      title={tx('interfaces', 'interfacesTab.setUpInLuCIOrByA')}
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
        label: tx('interfaces', 'interfacesTab.interface'),
        cell: (r) => (
          <span className="flex min-w-0 flex-col">
            <span className="font-mono text-sm font-medium">{r.name}</span>
            {r.label !== undefined && <span className="truncate text-xs text-muted-foreground">{r.label}</span>}
          </span>
        ),
        sort: (r) => r.name,
      },
      { label: tx('interfaces', 'interfacesTab.state'), cell: (r) => <State row={r} /> },
      {
        label: tx('interfaces', 'interfacesTab.protocol'),
        cell: (r) => (
          <span className="flex flex-col">
            <span>{protocolLabel(r.proto)}</span>
            {r.device !== undefined && <span className="font-mono text-xs text-muted-foreground">{r.device}</span>}
          </span>
        ),
        sort: (r) => protocolLabel(r.proto),
      },
      {
        label: tx('interfaces', 'interfacesTab.addresses'),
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
      { label: tx('interfaces', 'interfacesTab.setUpOn'), cell: (r) => <SetUpOn row={r} /> },
      {
        label: tx('interfaces', 'interfacesTab.startStopAndRestart'),
        hidden: true,
        className: 'w-24 text-right',
        cell: (r) => (
          <span className="inline-flex items-center justify-end">
            {(r.state === 'up' || r.state === 'starting') && (
              <>
                <RowButton
                  label={tx('interfaces', 'interfacesTab.restart', { name: r.name })}
                  icon={RotateCwIcon}
                  disabled={busy}
                  onClick={() => {
                    run(r.name, 'restart');
                  }}
                />
                <RowButton
                  label={tx('interfaces', 'interfacesTab.stop', { name: r.name })}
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
                label={tx('interfaces', 'interfacesTab.start', { name: r.name })}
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
        title={tx('interfaces', 'interfacesTab.interfaces')}
        description={tx('interfaces', 'interfacesTab.eachIsSetUpOnThePage')}
        status={
          <span className="text-xs text-muted-foreground">
            <Freshness at={live.at} next={live.next} />
          </span>
        }
      />
      {error !== null && (
        <p role="alert" className="px-6 pb-3 text-sm text-destructive">
          <T
            ns="interfaces"
            k="interfacesTab.couldntAction"
            values={{ action: variables.action, name: variables.name, message: error.message }}
          />
        </p>
      )}
      <DataTable
        label={tx('interfaces', 'interfacesTab.interfaces')}
        columns={columns}
        rows={rows}
        rowKey={(r) => r.name}
        empty={<p className="py-6 text-center text-sm text-muted-foreground">{tx('interfaces', 'interfacesTab.noInterfaces')}</p>}
        framed={false}
        inset
        wide="lg"
      />
      {stopping !== undefined && (
        <ConfirmDialog
          title={tx('interfaces', 'interfacesTab.stop2', { name: stopping.name })}
          action={tx('interfaces', 'interfacesTab.actionStop')}
          onClose={() => {
            setStopping(undefined);
          }}
          onConfirm={() => {
            mutate({ name: stopping.name, action: 'stop' });
            setStopping(undefined);
          }}
        >
          <p>{tx('interfaces', 'interfacesTab.itStaysStoppedUntilYouStartIt')}</p>
          {(() => {
            const warning = stopUplinkWarning(stopping.name, rows, data.firewall, data.mwan3, live.data);
            if (warning === 'no-internet') return <p>{tx('interfaces', 'interfacesTab.yourDevicesHaveNoInternetWhileIts')}</p>;
            if (warning === 'failover-v4') return <p>{tx('interfaces', 'interfacesTab.otherInternetUp')}</p>;
            if (warning === 'no-ipv6') return <p>{tx('interfaces', 'interfacesTab.yourDevicesHaveNoIPv6InternetWhile')}</p>;
            if (warning === 'failover-v6') return <p>{tx('interfaces', 'interfacesTab.otherIPv6InternetUp')}</p>;
            return null;
          })()}
          {servesPage(stopping, host) === true && (
            <p className="font-medium text-foreground">{tx('interfaces', 'interfacesTab.thisPageReachesTheRouterThroughIt')}</p>
          )}
          {servesPage(stopping, host) === undefined && (
            <p className="font-medium text-foreground">{tx('interfaces', 'interfacesTab.ifThisPageReachesTheRouterThrough')}</p>
          )}
        </ConfirmDialog>
      )}
    </Card>
  );
}
