import { tx } from '@/i18n/core';
// Interfaces & devices: every interface netifd runs, with Start, Stop and
// Restart (#/interfaces), and the router's ports, bridges and VLANs, each
// of which can have a MAC address or MTU of its own (#/interfaces/devices).
// LuCI's Network → Interfaces, kept to what the other pages don't already
// set: an interface is edited on the page that keeps it.
import { useSuspenseQuery } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import type { ReactElement } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { PageHeader } from '@/components/layout/page-header';
import { PageBoundary } from '@/components/page-boundary';
import { TabPanel, Tabs } from '@/components/ui/tabs';
import { useApply } from '@/hooks/use-apply';
import { useLive } from '@/lib/query/use-live';
import { tabFrom, tabLink, useSubPath } from '@/lib/router';
import { internetQueries } from '../internet/queries';
import { DevicesTab } from './devices-tab';
import { InterfacesTab } from './interfaces-tab';
import { interfacesQueries } from './queries';

type Tab = 'interfaces' | 'devices';
const TABS: readonly { id: Tab; label: string }[] = [
  {
    id: 'interfaces',
    get label(): string {
      return tx('interfaces', 'interfacesTab.interfaces');
    },
  },
  {
    id: 'devices',
    get label(): string {
      return tx('interfaces', 'devicesTab.devices');
    },
  },
];

export function InterfacesPage(): ReactElement {
  return (
    <>
      <PageHeader
        title={tx('interfaces', 'page.interfacesDevices')}
        description={tx('interfaces', 'page.everyNetworkInterfaceAndWhatItRuns')}
      />
      <PageBoundary>
        <InterfacesBody />
      </PageBoundary>
    </>
  );
}

function InterfacesBody(): ReactElement {
  const tab = tabFrom(useSubPath(), TABS, 'interfaces');
  const navigate = useNavigate();
  const { data } = useSuspenseQuery(interfacesQueries.config());
  const live = useLive(internetQueries.interfaces());
  const devices = useLive(interfacesQueries.devices());
  const { state, apply } = useApply();
  return (
    <div className="flex flex-col gap-4">
      <ApplyStatus state={state} />
      <Tabs
        label={tx('interfaces', 'page.interfacesAndDevices')}
        prefix="interfaces"
        items={TABS}
        value={tab}
        onChange={(next) => {
          void navigate(tabLink('interfaces', next, 'interfaces'));
        }}
      />
      <TabPanel prefix="interfaces" id="interfaces" value={tab}>
        <InterfacesTab data={data} live={live} />
      </TabPanel>
      <TabPanel prefix="interfaces" id="devices" value={tab}>
        <DevicesTab data={data} live={devices.data} apply={apply} applying={state.phase === 'applying'} />
      </TabPanel>
    </div>
  );
}
