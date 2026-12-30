import { tx } from '@/i18n/core';
import { carryOn } from '@/i18n/intl';
// Neighbours & ARP tab: live IPv4 (ARP) and IPv6 (NDP) kernel neighbour cache
// cross-referenced with known device names, plus LuCI's active ARP scan when
// the optional arp-scan package is installed.
import { useQuery } from '@tanstack/react-query';
import { InfoIcon, LoaderCircleIcon, PlayIcon, RefreshCwIcon, SearchIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, type SyntheticEvent, useId, useMemo, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { type Column, DataTable } from '@/components/data-table';
import { Note } from '@/components/note';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Segmented } from '@/components/ui/segmented';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Skeleton } from '@/components/ui/skeleton';
import { namesFromRouter } from '@/lib/api/names';
import { type HostHints, isPrivateMac, type Lease, type Lease6 } from '@/lib/api/network';
import { formatNumber } from '@/lib/format';
import { macVendor, useMacVendors } from '@/lib/mac-vendor';
import { cn, errorMessage } from '@/lib/utils';
import type { DiagnosticsCapabilities } from './api';
import { CommandOutput } from './command-output';
import {
  type ArpScanHost,
  enrichNeighbours,
  filterNeighbours,
  NEIGHBOUR_FAMILY_OPTIONS,
  type NeighbourFamilyFilter,
  type NeighbourRow,
  parseArpScanOutput,
  type SourceDevice,
} from './model';
import { diagnosticsQueries, useArpScan } from './queries';

const arpScanPackage = 'arp-scan';

const ALL_DEVICES = 'all';

const neighbourColumns: readonly Column<NeighbourRow>[] = [
  {
    get label(): string {
      return tx('diagnostics', 'neighboursPanel.address');
    },
    cell: (r) => <span className="font-mono text-xs font-medium break-all">{r.ip}</span>,
    sort: (r) => r.ip,
    className: 'whitespace-nowrap',
  },
  {
    get label(): string {
      return tx('diagnostics', 'neighboursPanel.device');
    },
    cell: (r) => (
      <div className="flex flex-col wrap-anywhere">
        {r.hostname !== undefined && <span className="font-medium">{r.hostname}</span>}
        {r.vendor !== undefined && <span className="text-xs text-muted-foreground">{r.vendor}</span>}
        {r.hostname === undefined && r.vendor === undefined && <span className="text-muted-foreground">—</span>}
      </div>
    ),
    sort: (r) => r.hostname ?? r.vendor,
  },
  {
    label: 'MAC',
    cell: (r) =>
      r.mac === undefined ? (
        <span className="text-muted-foreground">—</span>
      ) : (
        <span className="font-mono text-xs text-muted-foreground">{r.mac}</span>
      ),
    sort: (r) => r.mac,
    className: 'whitespace-nowrap',
  },
  {
    get label(): string {
      return tx('diagnostics', 'neighboursPanel.interface');
    },
    cell: (r) => <span className="font-mono text-xs text-muted-foreground">{r.dev}</span>,
    sort: (r) => r.dev,
    className: 'whitespace-nowrap',
  },
  {
    get label(): string {
      return tx('diagnostics', 'neighboursPanel.protocol');
    },
    cell: (r) => <span className="text-xs text-muted-foreground">{r.family === 'ipv6' ? 'IPv6' : 'IPv4'}</span>,
    sort: (r) => r.family,
    className: 'whitespace-nowrap',
  },
  {
    get label(): string {
      return tx('diagnostics', 'neighboursPanel.state');
    },
    cell: (r) => <Badge variant={r.stateInfo.tone}>{r.stateInfo.label}</Badge>,
    sort: (r) => r.stateInfo.rank,
    className: 'text-right whitespace-nowrap',
  },
];

type ScanRow = ArpScanHost & { hostname: string | undefined };

const arpScanColumns: readonly Column<ScanRow>[] = [
  {
    get label(): string {
      return tx('diagnostics', 'neighboursPanel.iPAddress');
    },
    cell: (h) => (
      <div className="flex flex-col items-start gap-0.5">
        {h.hostname !== undefined && <span className="font-medium wrap-anywhere">{h.hostname}</span>}
        <span className="font-mono text-xs">{h.ip}</span>
        {h.vlan !== undefined && <span className="text-xs text-muted-foreground">VLAN {h.vlan}</span>}
        {h.sharedIp === true && <Badge variant="warning">{tx('diagnostics', 'neighboursPanel.sharedIp')}</Badge>}
      </div>
    ),
    sort: (h) => h.ip,
  },
  {
    get label(): string {
      return tx('diagnostics', 'neighboursPanel.mACAddress');
    },
    cell: (h) => (
      <div className="flex flex-col text-xs">
        <span className="font-mono">{h.mac}</span>
        {isPrivateMac(h.mac) && <span className="text-muted-foreground">{tx('device-control', 'device.privateMac')}</span>}
      </div>
    ),
    sort: (h) => h.mac,
    className: 'whitespace-nowrap',
  },
  {
    get label(): string {
      return tx('diagnostics', 'neighboursPanel.vendor');
    },
    cell: (h) => h.vendor ?? <span className="text-muted-foreground">—</span>,
    sort: (h) => h.vendor,
    className: 'wrap-anywhere',
  },
  {
    get label(): string {
      return tx('diagnostics', 'neighboursPanel.replyTime');
    },
    cell: (h) => (h.rttMs === undefined ? '—' : `${formatNumber(h.rttMs, 3)} ms`),
    sort: (h) => h.rttMs,
    className: 'text-right whitespace-nowrap tabular',
  },
  {
    get label(): string {
      return tx('diagnostics', 'neighboursPanel.replies');
    },
    cell: (h) => formatNumber(h.replies),
    sort: (h) => h.replies,
    className: 'text-right tabular',
  },
];

export function NeighboursPanel({
  active,
  capabilities,
  scanDevices,
  hints,
  leases,
}: {
  active: boolean;
  capabilities: DiagnosticsCapabilities;
  scanDevices: readonly SourceDevice[];
  hints: HostHints;
  leases: { v4: readonly Lease[]; v6: readonly Lease6[] };
}): ReactElement {
  const [family, setFamily] = useState<NeighbourFamilyFilter>('all');
  const [deviceFilter, setDeviceFilter] = useState(ALL_DEVICES);
  const [query, setQuery] = useState('');
  const [scanDevice, setScanDevice] = useState(scanDevices[0]?.device ?? '');
  const activeScanDevice = scanDevices.some((d) => d.device === scanDevice) ? scanDevice : (scanDevices[0]?.device ?? '');
  const arpScan = useArpScan();
  const id = useId();
  const sameInterface = arpScan.variables?.device === activeScanDevice;
  const scanResult = sameInterface ? arpScan.data : undefined;
  const vendors = useMacVendors(active);

  const neighboursQuery = useQuery({
    ...diagnosticsQueries.neighbours(),
    enabled: active,
  });

  const enriched = useMemo(
    () =>
      enrichNeighbours(neighboursQuery.data ?? [], hints, leases).map((r) => ({
        ...r,
        vendor: macVendor(r.mac, vendors),
      })),
    [neighboursQuery.data, hints, leases, vendors],
  );

  const devicesInTable = useMemo(() => [...new Set(enriched.map((r) => r.dev))].sort(), [enriched]);
  const activeDeviceFilter = deviceFilter !== ALL_DEVICES && devicesInTable.includes(deviceFilter) ? deviceFilter : ALL_DEVICES;

  const filtered = useMemo(
    () => filterNeighbours(enriched, family, activeDeviceFilter === ALL_DEVICES ? '' : activeDeviceFilter, query),
    [enriched, family, activeDeviceFilter, query],
  );

  const reachableCount = useMemo(() => enriched.filter((r) => r.stateInfo.tone === 'success').length, [enriched]);

  const scannedHosts = useMemo(() => {
    if (scanResult === undefined) return [];
    // Match by MAC only. Two replies for one IP may belong to different hosts.
    const names = namesFromRouter(leases, hints, []);
    return parseArpScanOutput(scanResult.stdout).map((h) => ({
      ...h,
      hostname: names.get(h.mac),
      vendor: h.vendor ?? macVendor(h.mac, vendors),
    }));
  }, [scanResult, hints, leases, vendors]);

  const runScan = (e: SyntheticEvent<HTMLFormElement>): void => {
    e.preventDefault();
    if (activeScanDevice === '') return;
    arpScan.mutate({ device: activeScanDevice });
  };

  return (
    <div className="flex flex-col gap-4">
      <Card className="pb-0">
        <CardHeading
          title={tx('diagnostics', 'neighboursPanel.neighbourTableARPNDP')}
          description={tx('diagnostics', 'neighboursPanel.iPv4ARPAndIPv6NeighbourEntriesCurrently')}
          status={
            neighboursQuery.data === undefined
              ? undefined
              : tx('diagnostics', 'neighboursPanel.reachableCount', {
                  count: enriched.length,
                  reachable: formatNumber(reachableCount),
                })
          }
          action={
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={neighboursQuery.isFetching}
              onClick={() => {
                void neighboursQuery.refetch();
              }}
            >
              <RefreshCwIcon className={cn(neighboursQuery.isFetching && 'animate-spin')} aria-hidden />
              {tx('diagnostics', 'neighboursPanel.refresh')}
            </Button>
          }
        />

        <div className="flex flex-wrap items-center gap-x-3 gap-y-2 border-b px-5 pb-4">
          <Segmented
            label={tx('diagnostics', 'neighboursPanel.neighbourProtocol')}
            value={family}
            options={NEIGHBOUR_FAMILY_OPTIONS}
            onChange={setFamily}
          />
          {devicesInTable.length > 1 && (
            <Select value={activeDeviceFilter} onValueChange={setDeviceFilter}>
              <SelectTrigger aria-label={tx('diagnostics', 'neighboursPanel.filterByInterface')} className="w-40">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value={ALL_DEVICES}>{tx('diagnostics', 'neighboursPanel.allInterfaces')}</SelectItem>
                {devicesInTable.map((dev) => (
                  <SelectItem key={dev} value={dev}>
                    {dev}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          )}
          <div className="relative w-full sm:w-auto sm:min-w-48 sm:flex-1">
            <SearchIcon
              className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-muted-foreground"
              aria-hidden
            />
            <Input
              type="search"
              value={query}
              placeholder={tx('diagnostics', 'neighboursPanel.findByAddressMACDeviceOrState')}
              aria-label={tx('diagnostics', 'neighboursPanel.findANeighbourByAddressMACDevice')}
              className="pl-9"
              onChange={(e) => {
                setQuery(e.target.value);
              }}
            />
          </div>
        </div>

        {neighboursQuery.isPending ? (
          <div role="status" className="flex flex-col gap-3 px-5 py-4">
            <span className="sr-only">{tx('diagnostics', 'neighboursPanel.readingTheNeighbourTable')}</span>
            {Array.from({ length: 5 }, (_, i) => (
              <Skeleton key={i} className="h-8" />
            ))}
          </div>
        ) : neighboursQuery.error !== null && neighboursQuery.data === undefined ? (
          <div className="px-5 py-4">
            <Note
              tone="destructive"
              icon={<TriangleAlertIcon />}
              title={tx('diagnostics', 'neighboursPanel.couldntReadTheNeighbourTable')}
            >
              {errorMessage(neighboursQuery.error)}
            </Note>
          </div>
        ) : (
          <DataTable
            label={tx('diagnostics', 'neighboursPanel.neighbourTable')}
            columns={neighbourColumns}
            rows={filtered}
            rowKey={(r) => r.key}
            empty={
              enriched.length === 0
                ? tx('diagnostics', 'neighboursPanel.noNeighbourEntriesInTheKernelCache')
                : tx('diagnostics', 'neighboursPanel.noNeighbourMatchesThatFilter')
            }
            framed={false}
            inset
            wide="md"
            card={(r) => (
              <div className="flex flex-col gap-1.5 px-5 py-3 text-sm">
                <div className="flex items-start justify-between gap-3">
                  <div className="flex min-w-0 flex-col">
                    <span className="font-mono text-xs font-medium break-all">{r.ip}</span>
                    {r.hostname !== undefined && <span className="text-xs text-muted-foreground">{r.hostname}</span>}
                    {r.vendor !== undefined && <span className="text-xs wrap-anywhere text-muted-foreground">{r.vendor}</span>}
                  </div>
                  <Badge variant={r.stateInfo.tone}>{r.stateInfo.label}</Badge>
                </div>
                <div className="flex flex-wrap items-center gap-x-3 gap-y-0.5 text-xs text-muted-foreground">
                  <span className="font-mono">{r.mac ?? tx('diagnostics', 'neighboursPanel.noMAC')}</span>
                  <span className="font-mono">{r.dev}</span>
                  <span>{r.family === 'ipv6' ? 'IPv6' : 'IPv4'}</span>
                </div>
              </div>
            )}
          />
        )}
      </Card>

      <Card>
        <CardHeading
          title={tx('diagnostics', 'neighboursPanel.aRPScan')}
          description={tx('diagnostics', 'neighboursPanel.activelyProbeALocalSubnetWithARP')}
        />
        <CardContent className="flex flex-col gap-4">
          {capabilities.tools.arp_scan ? (
            <>
              <form onSubmit={runScan} className="flex flex-wrap items-end gap-3">
                <div className="flex min-w-52 flex-col gap-1.5">
                  <Label htmlFor={`${id}-scan-dev`}>{tx('diagnostics', 'neighboursPanel.localInterface')}</Label>
                  <Select value={activeScanDevice} onValueChange={setScanDevice} disabled={arpScan.isPending}>
                    <SelectTrigger id={`${id}-scan-dev`} className="w-60">
                      <SelectValue placeholder={tx('diagnostics', 'neighboursPanel.chooseAnInterface')} />
                    </SelectTrigger>
                    <SelectContent>
                      {scanDevices.map((d) => (
                        <SelectItem key={d.device} value={d.device}>
                          {d.label}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </div>
                <Button type="submit" disabled={arpScan.isPending || activeScanDevice === ''}>
                  {arpScan.isPending ? <LoaderCircleIcon className="animate-spin" aria-hidden /> : <PlayIcon aria-hidden />}
                  {arpScan.isPending
                    ? tx('diagnostics', 'neighboursPanel.scanning')
                    : tx('diagnostics', 'neighboursPanel.runARPScan')}
                </Button>
              </form>

              {sameInterface && arpScan.error !== null && (
                <Note tone="destructive" icon={<TriangleAlertIcon />} title={tx('diagnostics', 'neighboursPanel.aRPScanFailed')}>
                  {errorMessage(arpScan.error)}
                </Note>
              )}

              {scanResult !== undefined && (
                <div className="flex flex-col gap-4">
                  {scannedHosts.length > 0 && (
                    <div className="border-t pt-4">
                      <DataTable
                        label={tx('diagnostics', 'neighboursPanel.aRPScanResults')}
                        columns={arpScanColumns}
                        rows={scannedHosts}
                        rowKey={(h) => `${h.ip}|${h.mac}`}
                        empty={tx('diagnostics', 'neighboursPanel.emptyNoHostsResponded')}
                        framed={false}
                        wide="md"
                      />
                    </div>
                  )}
                  <CommandOutput result={scanResult} title={tx('diagnostics', 'neighboursPanel.arpScanOutput')} />
                </div>
              )}
            </>
          ) : (
            <Note tone="info" icon={<InfoIcon />}>
              {tx('diagnostics', 'neighboursPanel.activeARPScanningUsesTheOptional')}{' '}
              <span className="font-mono text-xs">{arpScanPackage}</span>{' '}
              {tx('diagnostics', 'neighboursPanel.packageNotInstalledByDefaultInstallIt')}{' '}
              <span className="font-mono text-xs">apk add arp-scan</span>
              {carryOn(tx('diagnostics', 'neighboursPanel.ifYouNeedActiveSubnetSweepsThe'))}
            </Note>
          )}
        </CardContent>
      </Card>
    </div>
  );
}
