// The Subnets tab: every network the router hands addresses out on, a row
// each (a card on a phone): its
// addresses, how a device gets on it, what it may reach, how many devices
// are on it now and its VLAN. A row opens its sheet. Under the list, what
// the ways in mean, in the same marks the rows use; with no subnet of your
// own yet, a start for the usual ones.
import { ChevronRightIcon, EthernetPortIcon, LockIcon, NetworkIcon, PlusIcon, TriangleAlertIcon, WifiIcon } from 'lucide-react';
import type { ReactElement, ReactNode } from 'react';
import { type Column, DataTable } from '@/components/data-table';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { cn } from '@/lib/utils';
import { rowClick } from '../firewall/forms';
import { RowButton } from '../firewall/table-parts';
import { kindIcons } from './kind-icons';
import { poolLabel, portsText, reachable, type SubnetRow } from './subnets';
import { type Kind, kinds } from './vnet';

function poolLine(r: SubnetRow): string {
  if (r.pool === undefined) return r.ipaddr === undefined ? '' : 'No DHCP: fixed addresses';
  return `Hands out ${poolLabel(r.pool)}`;
}

function WifiMark({ ssid }: { ssid: string }): ReactElement {
  return (
    <Badge variant="secondary" className="max-w-full">
      <WifiIcon aria-hidden="true" />
      <span className="sr-only">Wi-Fi </span>
      <span className="truncate">{ssid}</span>
    </Badge>
  );
}

function PortMark({ ports }: { ports: readonly string[] }): ReactElement {
  return (
    <Badge variant="outline">
      <EthernetPortIcon aria-hidden="true" />
      {portsText(ports)}
    </Badge>
  );
}

function TaggedMark({ ports }: { ports: readonly string[] }): ReactElement {
  return (
    <Badge variant="outline">
      <NetworkIcon aria-hidden="true" />
      {portsText(ports)}
      <span className="font-normal text-muted-foreground">tagged</span>
    </Badge>
  );
}

/** How a device gets on it: its Wi-Fi names, the ports devices plug into, the ports that carry it tagged. */
function JoinMarks({ r }: { r: SubnetRow }): ReactElement {
  if (!reachable(r))
    return (
      <span className="inline-flex items-center gap-1.5 text-xs font-medium text-warning">
        <TriangleAlertIcon className="size-3.5" aria-hidden="true" />
        Nothing leads to it yet
      </span>
    );
  return (
    <span className="flex min-w-0 flex-wrap gap-1.5">
      {r.wifi.map((s) => (
        <WifiMark key={s} ssid={s} />
      ))}
      {r.plugged.length > 0 && <PortMark ports={r.plugged} />}
      {r.tagged.length > 0 && <TaggedMark ports={r.tagged} />}
    </span>
  );
}

function Vid({ r }: { r: SubnetRow }): ReactElement {
  if (r.vid === undefined) return <span className="text-muted-foreground">–</span>;
  return (
    <span className="inline-flex flex-col">
      <span
        className="inline-flex items-center gap-1 tabular"
        title={r.vidLocked ? 'The main network’s VLAN: fixed here, the VLANs tab changes it.' : undefined}
      >
        {r.vid}
        {r.vidLocked && <LockIcon className="size-3 text-muted-foreground" aria-label="fixed" />}
      </span>
      {/* a Wi-Fi-only subnet's ID waits for a port */}
      {!r.vidInUse && !r.vidLocked && <span className="text-xs text-muted-foreground">no port yet</span>}
    </span>
  );
}

function NameCell({ r }: { r: SubnetRow }): ReactElement {
  return (
    <span className="flex min-w-0 flex-col">
      <span className="truncate font-medium">{r.title}</span>
      {(r.role !== undefined || r.unsaved) && (
        <span className="truncate text-xs text-muted-foreground">{r.unsaved ? 'Not saved yet' : r.role}</span>
      )}
    </span>
  );
}

function AddressCell({ r }: { r: SubnetRow }): ReactElement {
  if (r.ipaddr === undefined) return <span className="text-muted-foreground">No address</span>;
  return (
    <span className="flex flex-col">
      <span className="font-mono text-xs">
        {r.ipaddr}/{r.prefix}
      </span>
      <span className="text-xs text-muted-foreground">{poolLine(r)}</span>
    </span>
  );
}

function Devices({ n }: { n: number | undefined }): ReactElement {
  if (n === undefined) return <span className="text-muted-foreground">–</span>;
  return <span className={cn('tabular', n === 0 && 'text-muted-foreground')}>{n}</span>;
}

/** The phone's card for a row: name and VLAN, its addresses, how to join, what it reaches. */
function RowCard({ r, devices, onOpen }: { r: SubnetRow; devices: number | undefined; onOpen: () => void }): ReactElement {
  return (
    <button type="button" onClick={onOpen} className="flex w-full cursor-pointer flex-col gap-2.5 p-4 text-left">
      <span className="flex w-full items-start justify-between gap-3">
        <NameCell r={r} />
        <span className="flex shrink-0 items-center gap-2 text-xs text-muted-foreground">
          {r.vid !== undefined && (
            <span className="inline-flex items-center gap-1">
              VLAN <Vid r={r} />
            </span>
          )}
          <ChevronRightIcon className="size-4" aria-hidden="true" />
        </span>
      </span>
      <AddressCell r={r} />
      <JoinMarks r={r} />
      <span className="flex flex-wrap gap-x-3 text-xs text-muted-foreground">
        {r.reach !== undefined && <span>{r.reach}</span>}
        {devices !== undefined && (
          <span className="tabular">
            {devices} {devices === 1 ? 'device' : 'devices'} on it
          </span>
        )}
      </span>
    </button>
  );
}

function columns(devices: Readonly<Record<string, number>> | undefined, onOpen: (r: SubnetRow) => void): Column<SubnetRow>[] {
  return [
    { label: 'Subnet', cell: (r) => <NameCell r={r} />, className: 'min-w-40' },
    { label: 'Addresses', cell: (r) => <AddressCell r={r} /> },
    { label: 'How devices join', cell: (r) => <JoinMarks r={r} />, className: 'min-w-48' },
    {
      label: 'Can reach',
      cell: (r) => r.reach ?? <span className="text-muted-foreground">Set in LuCI</span>,
    },
    {
      label: 'Devices',
      title: 'Devices holding an address from it now',
      cell: (r) => <Devices n={devices?.[r.key]} />,
    },
    { label: 'VLAN', cell: (r) => <Vid r={r} /> },
    {
      label: 'Open',
      hidden: true,
      cell: (r) => (
        <RowButton
          label={`Open ${r.title}`}
          icon={ChevronRightIcon}
          onClick={() => {
            onOpen(r);
          }}
        />
      ),
      className: 'w-10',
    },
  ];
}

/** What the marks in "How devices join" mean, as a line under the list. */
function JoinLegend(): ReactElement {
  const item = (mark: ReactNode, text: string): ReactElement => (
    <li className="flex items-center gap-2">
      {mark}
      <span>{text}</span>
    </li>
  );
  return (
    <section aria-labelledby="join-legend" className="flex flex-col gap-2 text-sm text-muted-foreground">
      <h3 id="join-legend" className="font-medium text-foreground">
        How a device joins a subnet
      </h3>
      <ul className="flex flex-col gap-2 sm:flex-row sm:flex-wrap sm:gap-x-6">
        {item(<WifiMark ssid="Its Wi-Fi" />, 'joins that Wi-Fi name')}
        {item(<PortMark ports={['LAN 3']} />, 'is plugged into that port')}
        {item(<TaggedMark ports={['LAN 5']} />, 'is behind a VLAN switch or access point there')}
      </ul>
      <p className="max-w-prose">
        A device is on the subnet it connects to, and gets an address there by itself: nothing is set on the device. To move one,
        connect it the other way.
      </p>
    </section>
  );
}

export function SubnetsTab({
  rows,
  devices,
  canAdd,
  showStarts,
  onOpen,
  onAdd,
}: {
  rows: readonly SubnetRow[];
  /** devices on each now, by row key; undefined until read */
  devices: Readonly<Record<string, number>> | undefined;
  /** a free place for another subnet: eight is the most */
  canAdd: boolean;
  /** no subnet of your own yet: offer the usual ones */
  showStarts: boolean;
  onOpen: (r: SubnetRow) => void;
  onAdd: (kind: Kind) => void;
}): ReactElement {
  return (
    <div className="flex flex-col gap-6">
      <section aria-labelledby="subnets-heading" className="flex flex-col gap-3">
        <div className="flex flex-wrap items-end justify-between gap-x-4 gap-y-2">
          <div>
            <h2 id="subnets-heading" className="sr-only">
              Subnets
            </h2>
            <p className="text-sm text-muted-foreground">
              Each is a network of its own, with its own addresses, and reaches only what you let it.
            </p>
          </div>
          <div className="flex flex-col items-end gap-1">
            <Button
              disabled={!canAdd}
              onClick={() => {
                onAdd('devices');
              }}
            >
              <PlusIcon />
              Add a subnet
            </Button>
            {!canAdd && <span className="text-xs text-muted-foreground">Eight is the most: remove one to add another.</span>}
          </div>
        </div>
        <DataTable
          label="Subnets"
          columns={columns(devices, onOpen)}
          rows={rows}
          rowKey={(r) => r.key}
          empty={null}
          wide="lg"
          card={(r) => (
            <RowCard
              r={r}
              devices={devices?.[r.key]}
              onOpen={() => {
                onOpen(r);
              }}
            />
          )}
          rowProps={(r) => ({
            onClick: rowClick(() => {
              onOpen(r);
            }),
            className: 'cursor-pointer',
          })}
        />
        {showStarts && canAdd && (
          <div className="flex flex-col gap-2 sm:flex-row sm:flex-wrap sm:items-center">
            <span className="text-sm text-muted-foreground">Keep some devices apart from your own:</span>
            <div className="flex flex-wrap gap-2">
              {(['devices', 'cameras', 'work'] as const).map((k) => {
                const Icon = kindIcons[k];
                return (
                  <Button
                    key={k}
                    variant="outline"
                    size="sm"
                    onClick={() => {
                      onAdd(k);
                    }}
                  >
                    <Icon />
                    {kinds[k].title}
                  </Button>
                );
              })}
            </div>
          </div>
        )}
      </section>
      <JoinLegend />
    </div>
  );
}
