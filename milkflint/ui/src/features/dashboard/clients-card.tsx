import { tx } from '@/i18n/core';
import { useMacVendor } from '@/lib/mac-vendor';
import { T } from '@/i18n/react';
// Busiest devices: all of them, those on the Wi-Fi or those on a cable,
// busiest first: what each is downloading and uploading now, and for the
// Wi-Fi ones their signal, link speeds and how long they've been connected.
// A table on a wide card, a list of cards on a narrow one, with the same
// figures. Which devices is a switch in its heading (busy.ts keeps it).
import { EthernetPortIcon, MonitorSmartphoneIcon } from 'lucide-react';
import { type ReactElement, useMemo } from 'react';
import { snrHint } from '@/lib/snr';
import { SignalBars } from '@/components/charts/signal-bars';
import { CopyButton } from '@/components/copy-button';
import { type Column, DataTable } from '@/components/data-table';
import { Segmented } from '@/components/ui/segmented';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';
import { formatBitrate, formatBytes, formatDuration, formatNumber } from '@/lib/format';
import { pageLink } from '@/lib/router';
import { cn } from '@/lib/utils';
import { deviceLabel } from '../clients/model';
import { busyFilter, useBusyDevices } from './busy';
import { type BusyDevice, type BusyFilter, displayBand } from './model';
import type { Client, Dashboard } from './use-dashboard';
import { useFit } from './fit';
import { OffNote, Way, Widget, WidgetLink } from './widget';

/** At most how many devices it lists at one row tall, and at two (fewer where they don’t fit). */
const SHOWN = { 1: 4, 2: 8 } as const;

/** Its name, or "Unnamed device" as on every page that lists devices (its address is under it). */
const label = (c: Client): string => deviceLabel(c.name);

function whereTheNameIsFrom(c: Client): string {
  switch (c.nameFrom) {
    case 'you':
      return tx('dashboard', 'clients.from.you');
    case 'device':
      return tx('dashboard', 'clients.from.device');
    case 'router':
      return tx('dashboard', 'clients.from.router');
    case undefined:
      return c.privateMac ? tx('dashboard', 'clients.from.nonePrivate') : tx('dashboard', 'clients.from.none');
  }
}

/** What the row doesn't already show. */
function Details({ c }: { c: Client }): ReactElement {
  const vendor = useMacVendor(c.mac);
  return (
    <TooltipContent side="bottom" align="start" className="max-w-sm text-pretty">
      <p className="font-medium">{label(c)}</p>
      <p className="mt-0.5 opacity-80">{whereTheNameIsFrom(c)}</p>
      <dl className="mt-2 grid grid-cols-[auto_1fr] gap-x-3 gap-y-1">
        <dt className="opacity-70">MAC</dt>
        <dd className="flex flex-wrap items-center gap-x-1">
          <span className="inline-flex items-center gap-1">
            <span className="font-mono">{c.mac}</span>
            <CopyButton value={c.mac} label={tx('dashboard', 'clientsCard.mACAddress')} tone="inverted" />
          </span>
          {c.privateMac && <span className="opacity-70">{tx('dashboard', 'clientsCard.private')}</span>}
        </dd>
        {vendor !== undefined && (
          <>
            <dt className="opacity-70">{tx('diagnostics', 'neighboursPanel.vendor')}</dt>
            <dd className="wrap-anywhere">{vendor}</dd>
          </>
        )}
        {c.generation !== undefined && c.generation > 0 && (
          <>
            <dt className="opacity-70">Wi-Fi</dt>
            <dd>Wi-Fi {String(c.generation)}</dd>
          </>
        )}
        {c.ssid !== undefined && (
          <>
            <dt className="opacity-70">{tx('dashboard', 'clients.network')}</dt>
            <dd>{c.ssid}</dd>
          </>
        )}
        {c.reservedIps.length === 1 && (
          <>
            <dt className="opacity-70">{tx('dashboard', 'clients.address')}</dt>
            <dd className="flex flex-wrap items-center gap-1">
              <span>
                <T ns="dashboard" k="clientsCard.reservedAlwaysGets" values={{ value: c.reservedIps[0] }} />
              </span>
              <CopyButton
                value={c.reservedIps[0] ?? ''}
                label={tx('dashboard', 'clientsCard.reservedIPAddress')}
                tone="inverted"
              />
            </dd>
          </>
        )}
        {c.reservedIps.length > 1 && (
          <>
            <dt className="opacity-70">{tx('dashboard', 'clientsCard.addresses')}</dt>
            <dd className="flex flex-col gap-0.5">
              <span>{tx('dashboard', 'clientsCard.reservedOneOnEachNetwork')}</span>
              {c.reservedIps.map((ip) => (
                <span key={ip} className="flex items-center gap-1">
                  <span className="font-mono">{ip}</span>
                  <CopyButton value={ip} label={tx('dashboard', 'clientsCard.reservedIPAddress2', { ip })} tone="inverted" />
                </span>
              ))}
            </dd>
          </>
        )}
        {c.ipv6.length > 0 && (
          <>
            <dt className="opacity-70">IPv6</dt>
            <dd className="flex flex-col gap-0.5 font-mono">
              {c.ipv6.map((a) => (
                <div key={a} className="flex items-start gap-1">
                  <span className="min-w-0 break-all">{a}</span>
                  <CopyButton value={a} label={tx('dashboard', 'clientsCard.iPv6Address')} tone="inverted" className="mt-0.5" />
                </div>
              ))}
            </dd>
          </>
        )}
        {c.txBytes !== undefined && c.rxBytes !== undefined && (
          <>
            <dt className="opacity-70">{tx('dashboard', 'clients.sinceJoining')}</dt>
            <dd className="tabular">
              <T
                ns="dashboard"
                k="clientsCard.downUp"
                values={{ value: formatBytes(c.txBytes), value2: formatBytes(c.rxBytes) }}
              />
            </dd>
          </>
        )}
      </dl>
    </TooltipContent>
  );
}

/** A wired device's tooltip: where its figures come from. */
function WiredDetails({ d }: { d: BusyDevice }): ReactElement {
  const vendor = useMacVendor(d.key);
  return (
    <TooltipContent side="bottom" align="start" className="max-w-sm text-pretty">
      <p className="font-medium">{deviceLabel(d.name)}</p>
      <p className="mt-0.5 opacity-80">{tx('dashboard', 'clientsCard.onEthernetItsFiguresAreWhatPasses')}</p>
      {vendor !== undefined && <p className="mt-1 wrap-anywhere">{vendor}</p>}
      {d.key !== d.ip && (
        <p className="mt-2 flex items-center gap-1">
          <span className="opacity-70">MAC</span>
          <span className="font-mono">{d.key}</span>
          <CopyButton value={d.key} label={tx('dashboard', 'clientsCard.mACAddress')} tone="inverted" />
        </p>
      )}
    </TooltipContent>
  );
}

/** The device's name, with what the row leaves out behind it (hover or focus). */
function Name({ d }: { d: BusyDevice }): ReactElement {
  const c = d.wifi;
  const details = c === undefined ? <WiredDetails d={d} /> : <Details c={c} />;
  const Icon = c === undefined ? EthernetPortIcon : MonitorSmartphoneIcon;
  const label = deviceLabel(d.name);
  return (
    <div className="flex min-w-0 items-center gap-3">
      <Tooltip>
        <TooltipTrigger
          aria-label={tx('dashboard', 'clientsCard.about', { label })}
          className="flex size-8 shrink-0 cursor-default items-center justify-center rounded-full bg-secondary"
        >
          {/* the kind of device isn't known: a neutral one, not a phone for everything */}
          <Icon className="size-4 text-muted-foreground" />
        </TooltipTrigger>
        {details}
      </Tooltip>
      <div className="min-w-0">
        <Tooltip>
          <TooltipTrigger asChild>
            <span
              className={cn(
                'block cursor-default truncate underline decoration-muted-foreground/50 decoration-dotted underline-offset-4',
                d.name === undefined ? 'text-muted-foreground' : 'font-medium',
              )}
            >
              {label}
            </span>
          </TooltipTrigger>
          {details}
        </Tooltip>
        <div className="flex min-w-0 items-center gap-1 text-xs text-muted-foreground tabular">
          <span className="truncate">
            {c === undefined ? tx('dashboard', 'clientsCard.ethernet') : displayBand(c.band ?? 'Wi-Fi')} · {d.ip ?? d.key}
          </span>
          <CopyButton
            value={d.ip ?? d.key}
            label={
              d.ip !== undefined
                ? tx('dashboard', 'clientsCard.iPAddress', { label })
                : tx('dashboard', 'clientsCard.mACAddress2', { label })
            }
          />
        </div>
      </div>
    </div>
  );
}

/** Its download now as a bar against the busiest device's, with the figures. */
function Traffic({ c, most }: { c: BusyDevice; most: number }): ReactElement {
  return (
    <div className="flex min-w-0 flex-col gap-1">
      <div className="h-1.5 overflow-hidden rounded-full bg-muted" aria-hidden="true">
        <div className="h-full rounded-full bg-chart-2" style={{ width: `${String(((c.down ?? 0) / most) * 100)}%` }} />
      </div>
      <span className="flex flex-wrap gap-x-2 text-xs tabular">
        <span className="font-medium whitespace-nowrap">
          <Way dir="down" /> {c.down === undefined ? '—' : formatBitrate(c.down)}
        </span>
        <span className="whitespace-nowrap text-muted-foreground">
          <Way dir="up" /> {c.up === undefined ? '—' : formatBitrate(c.up)}
        </span>
      </span>
    </div>
  );
}

function Signal({ c }: { c: Client }): ReactElement {
  return (
    <span className="flex items-center gap-2 tabular">
      <SignalBars dbm={c.signal} />
      <span className="flex flex-col text-xs leading-tight whitespace-nowrap">
        <span>{c.signal === undefined ? '—' : `${String(c.signal)} dBm`}</span>
        {c.snr !== undefined && (
          <span className="cursor-help text-muted-foreground" title={snrHint()}>
            <T ns="dashboard" k="clients.snr" values={{ snr: String(c.snr) }} />
          </span>
        )}
      </span>
    </span>
  );
}

function Link({ c, stacked = false }: { c: Client; stacked?: boolean }): ReactElement {
  const down = c.txRate === undefined ? '—' : formatBitrate(c.txRate);
  const up = c.rxRate === undefined ? '—' : formatBitrate(c.rxRate);
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span className="cursor-default text-xs whitespace-nowrap tabular underline decoration-muted-foreground/50 decoration-dotted underline-offset-4">
          {stacked ? (
            <>
              <Way dir="down" /> {down}
              <br />
              <Way dir="up" /> {up}
            </>
          ) : (
            `${down} / ${up}`
          )}
        </span>
      </TooltipTrigger>
      <TooltipContent>
        <div>
          {tx('dashboard', 'clientsCard.toDevice')} {c.txDescription ?? tx('dashboard', 'clients.link.unknown')}
        </div>
        <div>
          {tx('dashboard', 'clientsCard.fromDevice')} {c.rxDescription ?? tx('dashboard', 'clients.link.unknown')}
        </div>
      </TooltipContent>
    </Tooltip>
  );
}

const connected = (c: Client): string => (c.connectedSeconds === undefined ? '—' : formatDuration(c.connectedSeconds));

/** A Wi-Fi figure, or a dash for a device on a cable. */
const onWifi = (d: BusyDevice, show: (c: Client) => ReactElement | string): ReactElement | string =>
  d.wifi === undefined ? <span className="text-xs text-muted-foreground">—</span> : show(d.wifi);

/**
 * The table's columns, each bar against the busiest device's download
 * (`most`); the device column takes what the figures leave (and truncates).
 * On a cable there's no signal, link or connection time: LAN alone leaves them out.
 */
function columnsFor(most: number, filter: BusyFilter): Column<BusyDevice>[] {
  const all: Column<BusyDevice>[] = [
    { label: tx('dashboard', 'clients.col.device'), cell: (d) => <Name d={d} />, className: 'w-full max-w-0' },
    { label: tx('dashboard', 'chart.now'), cell: (d) => <Traffic c={d} most={most} />, className: 'w-32 min-w-32' },
  ];
  if (filter === 'lan') return all;
  return [
    ...all,
    { label: tx('dashboard', 'clients.col.signal'), cell: (d) => onWifi(d, (c) => <Signal c={c} />) },
    {
      label: tx('dashboard', 'clients.col.link'),
      header: (
        <>
          {tx('dashboard', 'clients.col.link')} <Way dir="down" /> / <Way dir="up" />
        </>
      ),
      title: tx('dashboard', 'clients.col.linkHint'),
      cell: (d) => onWifi(d, (c) => <Link c={c} />),
    },
    {
      label: tx('dashboard', 'state.connected'),
      cell: (d) => onWifi(d, connected),
      className: 'text-right text-xs whitespace-nowrap text-muted-foreground tabular',
    },
  ];
}

/** The foot of the card: how many are online, on the Wi-Fi (by band) and on a cable, for the filter. */
function Totals({ d, filter }: { d: Dashboard; filter: BusyFilter }): ReactElement {
  const wifi = d.clients.length;
  const wired = d.wired;
  const lead =
    filter === 'wifi'
      ? tx('dashboard', 'clients.onWifi', { count: wifi })
      : filter === 'lan'
        ? wired === undefined
          ? tx('dashboard', 'clientsCard.wiredDevices')
          : tx('dashboard', 'clients.onEthernet', { count: wired })
        : wired === undefined
          ? tx('dashboard', 'clients.onWifi', { count: wifi })
          : tx('dashboard', 'clients.online', { count: wifi + wired });
  return (
    <p className="flex flex-wrap gap-x-3 gap-y-1 border-t px-5 pt-4 text-sm text-muted-foreground">
      <span className="font-medium text-foreground">{lead}</span>
      {filter !== 'lan' &&
        perBand(d.clients).map(([band, n]) => (
          <span key={band}>
            {displayBand(band)} · {formatNumber(n)}
          </span>
        ))}
      {filter === 'all' && wired !== undefined && (
        <span>
          <T ns="dashboard" k="clientsCard.ethernet2" values={{ value: formatNumber(wired) }} />
        </span>
      )}
    </p>
  );
}

/** Devices per band, in band order. */
function perBand(clients: Dashboard['clients']): [string, number][] {
  const bands = new Map<string, number>();
  for (const c of clients)
    bands.set(
      c.band ?? tx('dashboard', 'clients.otherBand'),
      (bands.get(c.band ?? tx('dashboard', 'clients.otherBand')) ?? 0) + 1,
    );
  return [...bands].sort(([a], [b]) => a.localeCompare(b, undefined, { numeric: true }));
}

const FILTERS: readonly { value: BusyFilter; label: string }[] = [
  {
    value: 'all',
    get label(): string {
      return tx('dashboard', 'clientsCard.all');
    },
  },
  { value: 'wifi', label: 'Wi-Fi' },
  { value: 'lan', label: 'LAN' },
];

const EMPTY: Readonly<Record<BusyFilter, string>> = {
  get all(): string {
    return tx('dashboard', 'clientsCard.noDevicesAreOnlineRightNow');
  },
  get wifi(): string {
    return tx('dashboard', 'clients.none');
  },
  get lan(): string {
    return tx('dashboard', 'clientsCard.noWiredDeviceHasTrafficThroughThe');
  },
};

export function BusiestCard({ d, rows }: { d: Dashboard; rows: 1 | 2 }): ReactElement {
  const busy = useBusyDevices(d);
  const shown = busy.rows.slice(0, SHOWN[rows]);
  const most = Math.max(1, ...shown.map((c) => c.down ?? 0));
  const columns = useMemo(() => columnsFor(most, busy.filter), [most, busy.filter]);
  // the list is as long as the widget has room for, above the total
  const list = useFit<HTMLDivElement>();
  return (
    <Widget
      description={tx('dashboard', 'clientsCard.wiFiFiguresComeFromTheRadios')}
      aside={
        <>
          <Segmented
            size="xs"
            label={tx('dashboard', 'clientsCard.whichDevices')}
            value={busy.filter}
            options={FILTERS}
            onChange={(f) => {
              busyFilter.save(f);
            }}
          />
          <WidgetLink to={pageLink('clients')}>{tx('dashboard', 'clients.allDevices')}</WidgetLink>
        </>
      }
    >
      {shown.length === 0 ? (
        <OffNote
          action={
            busy.filter === 'wifi' ? (
              <WidgetLink to={pageLink('wifi')}>{tx('dashboard', 'clients.wifiSettings')}</WidgetLink>
            ) : null
          }
        >
          {busy.waiting ? tx('dashboard', 'clientsCard.readingTheWiredDevicesConnections') : EMPTY[busy.filter]}
        </OffNote>
      ) : (
        <>
          <div {...list} className="flex min-h-0 flex-1 flex-col">
            {/* a table on a wide card; on a narrow one (a phone), a card per device, every figure kept */}
            <DataTable
              label={tx('dashboard', 'tile.busiest.title')}
              columns={columns}
              rows={shown}
              rowKey={(c) => c.key}
              // the widget says when there are none
              empty={null}
              fit
              framed={false}
              className="border-t"
              card={(c) => (
                <div className="flex flex-col gap-3 px-5 py-3">
                  <Name d={c} />
                  <Traffic c={c} most={most} />
                  {c.wifi !== undefined && (
                    <dl className="grid grid-cols-3 gap-x-3 gap-y-1">
                      <div className="flex min-w-0 flex-col gap-0.5">
                        <dt className="text-xs text-muted-foreground">{tx('dashboard', 'clients.col.signal')}</dt>
                        <dd>
                          <Signal c={c.wifi} />
                        </dd>
                      </div>
                      <div className="flex min-w-0 flex-col gap-0.5">
                        <dt className="text-xs text-muted-foreground">{tx('dashboard', 'clients.col.link')}</dt>
                        <dd className="leading-tight">
                          <Link c={c.wifi} stacked />
                        </dd>
                      </div>
                      <div className="flex min-w-0 flex-col gap-0.5">
                        <dt className="text-xs text-muted-foreground">{tx('dashboard', 'state.connected')}</dt>
                        <dd className="text-xs tabular">{connected(c.wifi)}</dd>
                      </div>
                    </dl>
                  )}
                </div>
              )}
            />
          </div>
          <Totals d={d} filter={busy.filter} />
        </>
      )}
    </Widget>
  );
}
