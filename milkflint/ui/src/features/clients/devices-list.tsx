import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// The devices as a table on a wide screen and a card each on a phone, with
// the same facts and the same action: a click on a row (or its edit button)
// opens the device's side sheet; on a phone, its edit button. A reserved
// address and a speed limit show as tags beside the name. They come
// online first, then by address; each column but the button sorts. A search
// that found a device by an IPv6 address or DUID shows it under the row's
// addresses.
import { CableIcon, GaugeIcon, MonitorSmartphoneIcon, PinIcon, SquarePenIcon, WifiIcon } from 'lucide-react';
import { type ReactElement, useCallback, useMemo } from 'react';
import { SignalReading } from '@/components/charts/signal-bars';
import { type Column, DataTable } from '@/components/data-table';
import { Badge } from '@/components/ui/badge';
import { formatBitrate, formatDuration } from '@/lib/format';
import { cn } from '@/lib/utils';
import { rowClick } from '../firewall/forms';
import { RowButton } from '../firewall/table-parts';
import { DeviceAddresses } from './addresses';
import type { Device } from './api';
import { type DeviceLimit, limitText } from './limits';
import { connectionText, deviceLabel, type HiddenMatch, linkRate, sharedPortText } from './model';

function KindIcon({ d }: { d: Device }): ReactElement {
  const Icon = d.wifi !== undefined ? WifiIcon : d.online && d.unknown !== true ? CableIcon : MonitorSmartphoneIcon;
  return <Icon className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />;
}

/** Its name (or that it has none), whether its address is reserved, and its speed limit (`off`: kept, not applied while WED is on). */
function Name({ d, limit, off }: { d: Device; limit: DeviceLimit | undefined; off: boolean }): ReactElement {
  return (
    <span className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
      <span className={cn('truncate font-medium', d.name === undefined && 'font-normal text-muted-foreground')}>
        {deviceLabel(d.name)}
      </span>
      {d.fixed.length > 0 && (
        <Badge
          variant="secondary"
          className="h-5 gap-1 px-2 font-normal"
          title={`${d.fixed.length === 1 ? tx('clients', 'addresses.fixedAddress') : tx('clients', 'devicesList.fixedAddresses')}: ${d.fixed.join(', ')}`}
        >
          <PinIcon /> {tx('clients', 'row.reserved')}
        </Badge>
      )}
      {limit !== undefined && (
        <Badge
          variant={off ? 'outline' : 'secondary'}
          className={cn('h-5 gap-1 px-2 font-normal tabular', off && 'text-muted-foreground')}
          title={
            off ? tx('clients', 'devicesList.speedLimitOffWhileHardwareOffloadingWED') : tx('clients', 'devicesList.speedLimit')
          }
        >
          <GaugeIcon /> <span className="sr-only">{tx('clients', 'devicesList.speedLimit')}</span>
          {limitText(limit)}
          {off && tx('clients', 'devicesList.offWED')}
        </Badge>
      )}
    </span>
  );
}

/** Online on Wi-Fi or a cable, or offline, in words with a dot. */
function Connection({ d }: { d: Device }): ReactElement {
  return (
    <span className={cn('flex min-w-0 items-center gap-2', !d.online && 'text-muted-foreground')}>
      <span
        aria-hidden="true"
        className={cn('size-2 shrink-0 rounded-full', d.online ? 'bg-success' : 'border border-muted-foreground')}
      />
      <span className="truncate">{connectionText(d)}</span>
    </span>
  );
}

/** "1 Gbit/s", and that it's the port's when others share it; nothing known: `none`. */
function LinkSpeed({ d, none }: { d: Device; none?: string }): ReactElement {
  const rate = linkRate(d);
  return (
    <>
      {rate === undefined ? none : formatBitrate(rate)}
      {d.wired?.shared === true && (
        <span className="text-xs text-muted-foreground" title={sharedPortText()}>
          {' '}
          {tx('clients', 'devicesList.sharedPort')}
        </span>
      )}
    </>
  );
}

function Address({ d, found }: { d: Device; found: HiddenMatch | undefined }): ReactElement {
  return <DeviceAddresses name={d.name} ip={d.ip} mac={d.mac} noIp={tx('clients', 'row.noAddress')} found={found} />;
}

/** The columns, with the edit button's action; a missing figure (a wired device's signal) sorts last. */
function deviceColumns(
  edit: (d: Device) => ReactElement,
  found: ReadonlyMap<string, HiddenMatch>,
  limits: ReadonlyMap<string, DeviceLimit> | undefined,
  limitsOff: boolean,
): Column<Device>[] {
  return [
    {
      label: tx('clients', 'table.device'),
      cell: (d) => (
        <span className="flex min-w-0 items-center gap-3">
          <KindIcon d={d} />
          <span className="flex min-w-0 flex-col gap-0.5">
            <Name d={d} limit={limits?.get(d.mac)} off={limitsOff} />
            <Address d={d} found={found.get(d.mac)} />
          </span>
        </span>
      ),
      sort: (d) => d.name,
      sortLabel: tx('clients', 'devicesList.byName'),
      className: 'w-2/5 max-w-0',
    },
    // offline ones last either way
    {
      label: tx('clients', 'table.connection'),
      cell: (d) => <Connection d={d} />,
      sort: (d) => (d.online ? connectionText(d) : undefined),
    },
    {
      label: tx('clients', 'table.signal'),
      cell: (d) =>
        d.wifi === undefined ? (
          <span className="text-muted-foreground">—</span>
        ) : (
          <SignalReading dbm={d.wifi.signal} snr={d.wifi.snr} />
        ),
      sort: (d) => d.wifi?.signal,
      sortDescFirst: true,
      sortLabel: tx('clients', 'devicesList.strongestSignalFirst'),
    },
    {
      label: tx('clients', 'table.linkSpeed'),
      cell: (d) => <LinkSpeed d={d} none="—" />,
      sort: linkRate,
      sortDescFirst: true,
      sortLabel: tx('clients', 'devicesList.fastestLinkFirst'),
      className: 'text-right whitespace-nowrap tabular',
    },
    {
      label: tx('clients', 'table.connected'),
      cell: (d) => (d.wifi?.connected === undefined ? '—' : formatDuration(d.wifi.connected)),
      sort: (d) => d.wifi?.connected,
      sortDescFirst: true,
      sortLabel: tx('clients', 'devicesList.longestConnectedFirst'),
      className: 'text-right whitespace-nowrap text-muted-foreground tabular',
    },
    { label: tx('clients', 'table.edit'), hidden: true, cell: edit, className: 'w-14 py-1.5 pr-4 pl-2 text-right' },
  ];
}

const NONE: ReadonlyMap<string, HiddenMatch> = new Map();

export function DevicesList({
  devices,
  busy,
  found = NONE,
  limits,
  limitsOff = false,
  onEdit,
}: {
  devices: readonly Device[];
  busy: boolean;
  /** what the search found a device by that its row doesn't show, by MAC */
  found?: ReadonlyMap<string, HiddenMatch>;
  /** the devices' speed limits by MAC (router mode) */
  limits?: ReadonlyMap<string, DeviceLimit> | undefined;
  /** hardware offloading (WED) is on: the limits are kept but not applied */
  limitsOff?: boolean;
  onEdit: (mac: string) => void;
}): ReactElement {
  const edit = useCallback(
    (d: Device): ReactElement => (
      <RowButton
        label={tx('clients', 'devicesList.edit', { value: d.name ?? d.mac })}
        icon={SquarePenIcon}
        disabled={busy}
        onClick={() => {
          onEdit(d.mac);
        }}
      />
    ),
    [busy, onEdit],
  );
  const columns = useMemo(() => deviceColumns(edit, found, limits, limitsOff), [edit, found, limits, limitsOff]);
  return (
    <DataTable
      label={tx('clients', 'list.title')}
      columns={columns}
      rows={devices}
      rowKey={(d) => d.mac}
      // the page says why there are none
      empty={null}
      defaultOrder={tx('clients', 'defaultOrder.OnlineFirst')}
      wide="md"
      rowProps={(d) => ({
        onClick: rowClick(() => {
          if (!busy) onEdit(d.mac);
        }),
        className: 'cursor-pointer',
      })}
      card={(d) => (
        <div className="flex flex-col gap-2 px-4 py-3">
          <span className="flex items-start justify-between gap-3">
            <span className="flex min-w-0 items-start gap-2.5 pt-1">
              <KindIcon d={d} />
              <span className="flex min-w-0 flex-col gap-0.5">
                <Name d={d} limit={limits?.get(d.mac)} off={limitsOff} />
                <Address d={d} found={found.get(d.mac)} />
              </span>
            </span>
            <span className="-mr-1 shrink-0">{edit(d)}</span>
          </span>
          <span className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1 pl-6.5 text-sm">
            <Connection d={d} />
            {d.wifi !== undefined && <SignalReading dbm={d.wifi.signal} snr={d.wifi.snr} />}
          </span>
          {(linkRate(d) !== undefined || d.wifi?.connected !== undefined) && (
            <span className="flex flex-wrap gap-x-4 pl-6.5 text-xs text-muted-foreground tabular">
              {linkRate(d) !== undefined && (
                <span>
                  {tx('clients', 'devicesList.link')} <LinkSpeed d={d} />
                </span>
              )}
              {d.wifi?.connected !== undefined && (
                <span>
                  <T ns="clients" k="devicesList.connected" values={{ value: formatDuration(d.wifi.connected) }} />
                </span>
              )}
            </span>
          )}
        </div>
      )}
    />
  );
}
