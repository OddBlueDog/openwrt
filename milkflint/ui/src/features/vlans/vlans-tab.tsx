import { tx } from '@/i18n/core';
// The VLANs tab, for finer control: every port and every VLAN on the LAN
// ports' bridge in one table, and LuCI's table to edit it all at once. A
// VLAN that only passes between ports (an IPTV feed, a camera VLAN between
// two switches) is added here; a subnet is added on the Subnets tab.
import { PlusIcon, TableIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { CardHeading } from '@/components/card-heading';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import type { PortLink } from './api';
import type { L2Data, PortInfo, VlanEntry } from './bridge';
import { PortTable } from './port-table';
import type { Tint } from './views';

export function VlansTab({
  l2,
  vlans,
  tints,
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
  /** each VLAN's colour, by its key */
  tints: Readonly<Record<string, Tint>>;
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
          title={tx('vlans', 'vlansTab.noLANBridgeToPutVLANsOn')}
          description={tx('vlans', 'vlansTab.yourMainNetworkIsntOnABridge')}
        />
      </Card>
    );
  const rows = [...vlans].sort((a, b) => Number(a.vid) - Number(b.vid));
  return (
    <PortTable
      ports={l2.ports}
      vlans={rows}
      tints={tints}
      name={name}
      status={filtering ? undefined : tx('vlans', 'vlansTab.oneNetworkOnEveryPortForNow')}
      actions={
        <>
          <Button variant="outline" onClick={onTable}>
            <TableIcon /> {tx('vlans', 'vlansTab.table')}
          </Button>
          <Button variant="outline" onClick={onAdd}>
            <PlusIcon /> {tx('vlans', 'tableSheet.addAVLAN')}
          </Button>
        </>
      }
      links={links}
      elsewhere={elsewhere}
      onPort={onPort}
      onVlan={onVlan}
    />
  );
}
