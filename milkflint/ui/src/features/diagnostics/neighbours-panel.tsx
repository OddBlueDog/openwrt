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
import type { HostHints, Lease, Lease6 } from '@/lib/api/network';
import { formatNumber } from '@/lib/format';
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

const ALL_DEVICES = 'all';

const neighbourColumns: readonly Column<NeighbourRow>[] = [
  {
    label: 'Address',
    cell: (r) => <span className="font-mono text-xs font-medium break-all">{r.ip}</span>,
    sort: (r) => r.ip,
    className: 'whitespace-nowrap',
  },
  {
    label: 'Device',
    cell: (r) =>
      r.hostname === undefined ? (
        <span className="text-muted-foreground">—</span>
      ) : (
        <span className="font-medium">{r.hostname}</span>
      ),
    sort: (r) => r.hostname,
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
    label: 'Interface',
    cell: (r) => <span className="font-mono text-xs text-muted-foreground">{r.dev}</span>,
    sort: (r) => r.dev,
    className: 'whitespace-nowrap',
  },
  {
    label: 'Protocol',
    cell: (r) => <span className="text-xs text-muted-foreground">{r.family === 'ipv6' ? 'IPv6' : 'IPv4'}</span>,
    sort: (r) => r.family,
    className: 'whitespace-nowrap',
  },
  {
    label: 'State',
    cell: (r) => <Badge variant={r.stateInfo.tone}>{r.stateInfo.label}</Badge>,
    sort: (r) => r.stateInfo.rank,
    className: 'text-right whitespace-nowrap',
  },
];

const arpScanColumns: readonly Column<ArpScanHost>[] = [
  {
    label: 'IP address',
    cell: (h) => <span className="font-mono text-xs font-medium">{h.ip}</span>,
    sort: (h) => h.ip,
    className: 'whitespace-nowrap',
  },
  {
    label: 'MAC address',
    cell: (h) => <span className="font-mono text-xs">{h.mac}</span>,
    sort: (h) => h.mac,
    className: 'whitespace-nowrap',
  },
  {
    label: 'Vendor',
    cell: (h) => h.vendor ?? <span className="text-muted-foreground">—</span>,
    sort: (h) => h.vendor,
    className: 'w-full',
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
  const scanResult = arpScan.data;

  const neighboursQuery = useQuery({
    ...diagnosticsQueries.neighbours(),
    enabled: active,
  });

  const enriched = useMemo(
    () => (neighboursQuery.data === undefined ? [] : enrichNeighbours(neighboursQuery.data, hints, leases)),
    [neighboursQuery.data, hints, leases],
  );

  const devicesInTable = useMemo(() => [...new Set(enriched.map((r) => r.dev))].sort(), [enriched]);
  const activeDeviceFilter = deviceFilter !== ALL_DEVICES && devicesInTable.includes(deviceFilter) ? deviceFilter : ALL_DEVICES;

  const filtered = useMemo(
    () => filterNeighbours(enriched, family, activeDeviceFilter === ALL_DEVICES ? '' : activeDeviceFilter, query),
    [enriched, family, activeDeviceFilter, query],
  );

  const reachableCount = useMemo(
    () => enriched.filter((r) => r.stateInfo.label === 'Reachable' || r.stateInfo.label === 'Permanent').length,
    [enriched],
  );

  const scannedHosts = useMemo(() => (scanResult === undefined ? [] : parseArpScanOutput(scanResult.stdout)), [scanResult]);

  const runScan = (e: SyntheticEvent<HTMLFormElement>): void => {
    e.preventDefault();
    if (activeScanDevice === '') return;
    arpScan.mutate({ device: activeScanDevice });
  };

  return (
    <div className="flex flex-col gap-4">
      <Card className="pb-0">
        <CardHeading
          title="Neighbour table (ARP & NDP)"
          description="IPv4 ARP and IPv6 neighbour entries currently known to the router’s kernel, refreshed every 10 s while open."
          status={
            neighboursQuery.data === undefined
              ? undefined
              : `${formatNumber(enriched.length)} ${enriched.length === 1 ? 'entry' : 'entries'} · ${formatNumber(reachableCount)} reachable`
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
              Refresh
            </Button>
          }
        />

        <div className="flex flex-wrap items-center gap-x-3 gap-y-2 border-b px-5 pb-4">
          <Segmented label="Neighbour protocol" value={family} options={NEIGHBOUR_FAMILY_OPTIONS} onChange={setFamily} />
          {devicesInTable.length > 1 && (
            <Select value={activeDeviceFilter} onValueChange={setDeviceFilter}>
              <SelectTrigger aria-label="Filter by interface" className="w-40">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value={ALL_DEVICES}>All interfaces</SelectItem>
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
              placeholder="Find by address, MAC, device or state"
              aria-label="Find a neighbour by address, MAC, device or state"
              className="pl-9"
              onChange={(e) => {
                setQuery(e.target.value);
              }}
            />
          </div>
        </div>

        {neighboursQuery.isPending ? (
          <div role="status" className="flex flex-col gap-3 px-5 py-4">
            <span className="sr-only">Reading the neighbour table…</span>
            {Array.from({ length: 5 }, (_, i) => (
              <Skeleton key={i} className="h-8" />
            ))}
          </div>
        ) : neighboursQuery.error !== null && neighboursQuery.data === undefined ? (
          <div className="px-5 py-4">
            <Note tone="destructive" icon={<TriangleAlertIcon />} title="Couldn’t read the neighbour table">
              {errorMessage(neighboursQuery.error)}
            </Note>
          </div>
        ) : (
          <DataTable
            label="Neighbour table"
            columns={neighbourColumns}
            rows={filtered}
            rowKey={(r) => r.key}
            empty={enriched.length === 0 ? 'No neighbour entries in the kernel cache.' : 'No neighbour matches that filter.'}
            framed={false}
            inset
            wide="md"
            card={(r) => (
              <div className="flex flex-col gap-1.5 px-5 py-3 text-sm">
                <div className="flex items-start justify-between gap-3">
                  <div className="flex min-w-0 flex-col">
                    <span className="font-mono text-xs font-medium break-all">{r.ip}</span>
                    {r.hostname !== undefined && <span className="text-xs text-muted-foreground">{r.hostname}</span>}
                  </div>
                  <Badge variant={r.stateInfo.tone}>{r.stateInfo.label}</Badge>
                </div>
                <div className="flex flex-wrap items-center gap-x-3 gap-y-0.5 text-xs text-muted-foreground">
                  <span className="font-mono">{r.mac ?? 'No MAC'}</span>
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
          title="ARP scan"
          description="Actively probe a local subnet with ARP requests to discover devices that have not recently sent traffic."
        />
        <CardContent className="flex flex-col gap-4">
          {capabilities.tools.arp_scan ? (
            <>
              <form onSubmit={runScan} className="flex flex-wrap items-end gap-3">
                <div className="flex min-w-52 flex-col gap-1.5">
                  <Label htmlFor={`${id}-scan-dev`}>Local interface</Label>
                  <Select value={activeScanDevice} onValueChange={setScanDevice}>
                    <SelectTrigger id={`${id}-scan-dev`} className="w-60">
                      <SelectValue placeholder="Choose an interface" />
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
                  {arpScan.isPending ? 'Scanning…' : 'Run ARP scan'}
                </Button>
              </form>

              {arpScan.error !== null && (
                <Note tone="destructive" icon={<TriangleAlertIcon />} title="ARP scan failed">
                  {errorMessage(arpScan.error)}
                </Note>
              )}

              {scanResult !== undefined && (
                <div className="flex flex-col gap-4">
                  {scannedHosts.length > 0 && (
                    <div className="border-t pt-4">
                      <DataTable
                        label="ARP scan results"
                        columns={arpScanColumns}
                        rows={scannedHosts}
                        rowKey={(h) => `${h.ip}|${h.mac}`}
                        empty="No hosts responded."
                        framed={false}
                        wide="sm"
                      />
                    </div>
                  )}
                  <CommandOutput result={scanResult} title="arp-scan output" />
                </div>
              )}
            </>
          ) : (
            <Note tone="info" icon={<InfoIcon />}>
              Active ARP scanning uses the optional <span className="font-mono text-xs">arp-scan</span> package (not installed by
              default). Install it via <span className="font-mono text-xs">apk add arp-scan</span> if you need active subnet
              sweeps; the live ARP and IPv6 NDP table above already shows every neighbour the router has heard.
            </Note>
          )}
        </CardContent>
      </Card>
    </div>
  );
}
