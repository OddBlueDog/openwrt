import { tx } from '@/i18n/core';
// The Devices tab: the router's ports, bridges and VLANs with their link,
// MAC address and MTU now. A row opens its side sheet, which gives it a MAC
// address or MTU of its own, and a port the one speed it offers.
import { SquarePenIcon } from 'lucide-react';
import { type ReactElement, useMemo, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { type Column, DataTable } from '@/components/data-table';
import { Badge } from '@/components/ui/badge';
import { Card } from '@/components/ui/card';
import type { ApplyState } from '@/hooks/use-apply';
import type { Change } from '@/lib/api/uci';
import type { NetworkDevice } from '@/lib/api/network';
import { linkSpeed, speedText } from '../dashboard/ports';
import { RowButton } from '../firewall/table-parts';
import type { NetworkConfig } from './api';
import { DeviceSheet } from './device-sheet';
import { type DeviceRow, deviceRows } from './model';

function LinkState({ d }: { d: DeviceRow }): ReactElement {
  if (d.live === undefined) return <Badge variant="secondary">{tx('interfaces', 'devicesTab.notThere')}</Badge>;
  if (d.live.up !== true) return <Badge variant="outline">{tx('interfaces', 'devicesTab.down')}</Badge>;
  if (d.live.carrier !== true) return <Badge variant="outline">{tx('interfaces', 'devicesTab.noLink')}</Badge>;
  const s = linkSpeed(d.live.speed);
  return (
    <Badge variant="success">
      {s === undefined
        ? tx('interfaces', 'devicesTab.up')
        : `${speedText(s.mbit)}${s.half ? tx('interfaces', 'devicesTab.halfDuplex') : ''}`}
    </Badge>
  );
}

/** A value now, marked when it's set here rather than the device's own. */
function Own({ set, now, mono = false }: { set: string | undefined; now: string | undefined; mono?: boolean }): ReactElement {
  return (
    <span className="flex flex-wrap items-center gap-x-2 gap-y-1">
      <span className={mono ? 'font-mono text-xs' : 'tabular'}>{set ?? now ?? '—'}</span>
      {set !== undefined && (
        <Badge variant="outline" className="h-5 px-2 font-normal">
          {tx('interfaces', 'devicesTab.setHere')}
        </Badge>
      )}
    </span>
  );
}

export function DevicesTab({
  data,
  live,
  apply,
  applying,
}: {
  data: NetworkConfig;
  /** the devices netifd has now; undefined until they've come */
  live: Readonly<Record<string, NetworkDevice>> | undefined;
  apply: (changes: readonly Change[]) => Promise<ApplyState>;
  applying: boolean;
}): ReactElement {
  const rows = useMemo(() => deviceRows(data.network, data.ports, live, data.firewall), [data, live]);
  const [open, setOpen] = useState<string>();
  const editing = rows.find((r) => r.name === open);

  const columns = useMemo(
    (): Column<DeviceRow>[] => [
      {
        label: tx('interfaces', 'devicesTab.device'),
        cell: (d) => (
          <span className="flex min-w-0 flex-col">
            <span className="font-mono text-sm font-medium">{d.name}</span>
            <span className="truncate text-xs text-muted-foreground">
              {d.kind}
              {d.ports.length > 0 && `: ${d.ports.join(', ')}`}
            </span>
          </span>
        ),
        sort: (d) => d.name,
      },
      {
        label: tx('interfaces', 'devicesTab.link'),
        cell: (d) => (
          <span className="flex flex-wrap items-center gap-x-2 gap-y-1">
            <LinkState d={d} />
            {Number(d.speed) > 0 && (
              <Badge variant="outline" className="h-5 px-2 font-normal">
                {tx('interfaces', 'devicesTab.only', { speed: speedText(Number(d.speed)) })}
              </Badge>
            )}
          </span>
        ),
      },
      { label: tx('interfaces', 'deviceSheet.mACAddress'), cell: (d) => <Own set={d.macaddr} now={d.live?.macaddr} mono /> },
      {
        label: 'MTU',
        cell: (d) => <Own set={d.mtu} now={d.live?.mtu === undefined ? undefined : String(d.live.mtu)} />,
        sort: (d) => Number(d.mtu ?? d.live?.mtu ?? 0),
      },
      {
        label: tx('interfaces', 'devicesTab.edit'),
        hidden: true,
        className: 'w-12 text-right',
        cell: (d) => (
          <RowButton
            label={tx('interfaces', 'devicesTab.edit2', { name: d.name })}
            icon={SquarePenIcon}
            onClick={() => {
              setOpen(d.name);
            }}
          />
        ),
      },
    ],
    [],
  );

  return (
    <Card className="pb-0">
      <CardHeading
        title={tx('interfaces', 'devicesTab.devices')}
        description={tx('interfaces', 'devicesTab.theRoutersPortsBridgesAndVLANsGive')}
      />
      <DataTable
        label={tx('interfaces', 'devicesTab.devices')}
        columns={columns}
        rows={rows}
        rowKey={(d) => d.name}
        empty={
          <p className="py-6 text-center text-sm text-muted-foreground">{tx('interfaces', 'devicesTab.noPortsBridgesOrVLANs')}</p>
        }
        framed={false}
        inset
        wide="md"
        rowProps={(d) => ({
          className: 'cursor-pointer',
          onClick: (e) => {
            if ((e.target as HTMLElement).closest('button, a') !== null) return;
            setOpen(d.name);
          },
        })}
      />
      {editing !== undefined && (
        <DeviceSheet
          key={editing.name}
          row={editing}
          network={data.network}
          applying={applying}
          onClose={() => {
            setOpen(undefined);
          }}
          onSubmit={async (changes) => {
            const end = await apply(changes);
            if (end.phase === 'failed') return end.message;
            setOpen(undefined);
            return undefined;
          }}
        />
      )}
    </Card>
  );
}
