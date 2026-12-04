// The VLANs tab, for finer control: every VLAN on the LAN ports' bridge (its
// ID, who it's for, the ports that carry it untagged and tagged), then the
// ports and what each carries, and LuCI's table for everything at once. A
// VLAN that only passes between ports (an IPTV feed, a camera VLAN between
// two switches) is added here; a subnet is added on the Subnets tab.
import { ChevronRightIcon, PlusIcon, TableIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { CardHeading } from '@/components/card-heading';
import { type Column, DataTable } from '@/components/data-table';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import { isGuestNetwork } from '../wifi-guest/guest';
import { rowClick } from '../firewall/forms';
import { RowButton } from '../firewall/table-parts';
import type { PortLink } from './api';
import type { L2Data, PortInfo, VlanEntry } from './bridge';
import { pluggedPorts, taggedPorts } from './model';
import { PortsCard } from './ports-card';
import { portsText } from './subnets';

/** What a VLAN is for, under its name. */
function roleOf(v: VlanEntry): string {
  switch (v.owner.kind) {
    case 'lan':
      return 'Your devices';
    case 'extra':
      return isGuestNetwork(v.owner.id) ? 'Guest Wi-Fi' : 'Subnet';
    case 'iface':
      return 'Set up in LuCI';
    case 'none':
      return v.local ? 'The router is on it' : 'Passes between ports';
  }
}

export function VlansTab({
  l2,
  vlans,
  filtering,
  name,
  links,
  elsewhere,
  onVlan,
  onAdd,
  onPort,
  onTable,
}: {
  l2: L2Data;
  vlans: readonly VlanEntry[];
  filtering: boolean;
  name: (key: string) => string;
  links: Readonly<Record<string, PortLink>> | undefined;
  /** ports another bridge has, by port: what has it */
  elsewhere: Readonly<Record<string, string>>;
  onVlan: (v: VlanEntry) => void;
  onAdd: () => void;
  onPort: (port: PortInfo) => void;
  onTable: () => void;
}): ReactElement {
  if (l2.bridge === undefined)
    return (
      <Card>
        <CardHeading
          title="No LAN bridge to put VLANs on"
          description="Your main network isn’t on a bridge of the router’s Ethernet ports (it was set up differently in LuCI), so its ports can’t carry VLANs from here. Subnets with Wi-Fi of their own still work."
        />
      </Card>
    );
  const order = l2.ports.map((p) => p.device);
  const labels = (devices: readonly string[]): string =>
    devices.length === 0 ? '–' : portsText(devices.map((d) => l2.ports.find((p) => p.device === d)?.label ?? d));
  const rows = [...vlans].sort((a, b) => Number(a.vid) - Number(b.vid));
  /** "Untagged on LAN 1–4 · tagged on LAN 5", for a phone's card */
  const onPorts = (v: VlanEntry): string => {
    const plugged = pluggedPorts(vlans, v.key, order);
    const tagged = taggedPorts(vlans, v.key, order);
    const parts = [
      ...(plugged.length > 0 ? [`Untagged on ${labels(plugged)}`] : []),
      ...(tagged.length > 0 ? [`tagged on ${labels(tagged)}`] : []),
    ];
    const text = parts.join(' · ');
    return text === '' ? 'On no port yet' : `${text.charAt(0).toUpperCase()}${text.slice(1)}`;
  };
  const columns: Column<VlanEntry>[] = [
    {
      label: 'VLAN',
      cell: (v) => <span className="font-medium tabular">{v.vid}</span>,
      className: 'w-20',
    },
    {
      label: 'Used by',
      cell: (v) => (
        <div className="flex min-w-0 flex-col">
          <span className="truncate">{name(v.key)}</span>
          <span className="truncate text-xs text-muted-foreground">{roleOf(v)}</span>
        </div>
      ),
    },
    { label: 'Untagged on', cell: (v) => labels(pluggedPorts(vlans, v.key, order)) },
    { label: 'Tagged on', cell: (v) => labels(taggedPorts(vlans, v.key, order)) },
    {
      label: 'Open',
      hidden: true,
      cell: (v) => (
        <RowButton
          label={`Open VLAN ${v.vid}`}
          icon={ChevronRightIcon}
          onClick={() => {
            onVlan(v);
          }}
        />
      ),
      className: 'w-10',
    },
  ];
  return (
    <div className="flex flex-col gap-6">
      <section aria-labelledby="vlans-heading" className="flex flex-col gap-3">
        <div className="flex flex-wrap items-end justify-between gap-x-4 gap-y-2">
          <div>
            <h2 id="vlans-heading" className="sr-only">
              VLANs
            </h2>
            <p className="text-sm text-muted-foreground">
              {filtering
                ? `Each VLAN ID on ${l2.bridge.name}, and the ports that carry it. Untagged for a device plugged in, tagged for a switch or access point.`
                : 'One network on every port for now: VLAN filtering turns on once a port carries another subnet.'}
            </p>
          </div>
          <div className="flex gap-2">
            <Button variant="outline" onClick={onTable}>
              <TableIcon /> Table
            </Button>
            <Button variant="outline" onClick={onAdd}>
              <PlusIcon /> Add a VLAN
            </Button>
          </div>
        </div>
        <DataTable
          label="VLANs"
          columns={columns}
          rows={rows}
          rowKey={(v) => v.key}
          empty={null}
          wide="md"
          card={(v) => (
            <button
              type="button"
              onClick={() => {
                onVlan(v);
              }}
              className="flex w-full cursor-pointer flex-col gap-1.5 p-4 text-left text-sm"
            >
              <span className="flex w-full items-start justify-between gap-3">
                <span className="flex min-w-0 flex-col">
                  <span className="truncate font-medium">
                    VLAN <span className="tabular">{v.vid}</span>
                    {name(v.key) === `VLAN ${v.vid}` ? '' : ` · ${name(v.key)}`}
                  </span>
                  <span className="truncate text-xs text-muted-foreground">{roleOf(v)}</span>
                </span>
                <ChevronRightIcon className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
              </span>
              <span className="text-xs text-muted-foreground">{onPorts(v)}</span>
            </button>
          )}
          rowProps={(v) => ({
            onClick: rowClick(() => {
              onVlan(v);
            }),
            className: 'cursor-pointer',
          })}
        />
      </section>
      <PortsCard
        ports={l2.ports}
        vlans={vlans}
        filtering={filtering}
        name={name}
        links={links}
        elsewhere={elsewhere}
        onPort={onPort}
      />
    </div>
  );
}
