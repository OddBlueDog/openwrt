import { tx } from '@/i18n/core';
// Nearby networks: the Wi-Fi around the router (who shares this router's
// channels, and which are quietest) and, on its second tab, the radar scan
// of the 5 GHz radar channels (which turns 5 GHz off while it listens). The
// tab is in the URL (#/wifi-scan/radar), so links and the back button land
// on it; the old #/radar-scan comes here too. Only the open tab is mounted,
// so each polls the router only while it's shown.
import { useNavigate } from '@tanstack/react-router';
import type { ReactElement } from 'react';
import { PageHeader } from '@/components/layout/page-header';
import { TabPanel, Tabs } from '@/components/ui/tabs';
import { tabFrom, tabLink, useSubPath } from '@/lib/router';
import { RadarScanPanel } from '../radar-scan/panel';
import { NearbyNetworks } from './networks';

type Tab = 'networks' | 'radar';

const tabs: readonly { id: Tab; label: string }[] = [
  {
    id: 'networks',
    get label(): string {
      return tx('wifi-scan', 'tab.networks');
    },
  },
  {
    id: 'radar',
    get label(): string {
      return tx('wifi-scan', 'tab.radar');
    },
  },
];

export function NearbyPage(): ReactElement {
  const tab = tabFrom(useSubPath(), tabs, 'networks');
  const navigate = useNavigate();
  return (
    <>
      <PageHeader title={tx('wifi-scan', 'page.title')} description={tx('wifi-scan', 'page.description')} />
      <div className="flex flex-col gap-4">
        <Tabs
          label={tx('wifi-scan', 'page.title')}
          prefix="nearby"
          items={tabs}
          value={tab}
          onChange={(t) => {
            void navigate(tabLink('wifi-scan', t, 'networks'));
          }}
        />
        <TabPanel prefix="nearby" id="networks" value={tab}>
          {tab === 'networks' && <NearbyNetworks />}
        </TabPanel>
        <TabPanel prefix="nearby" id="radar" value={tab}>
          {tab === 'radar' && <RadarScanPanel />}
        </TabPanel>
      </div>
    </>
  );
}
