import { tx } from '@/i18n/core';
// The page's three tabs: Subnets first (#/subnets), for everyone; the map
// (#/subnets/map) of how they all join up; VLANs (#/subnets/vlans) for the
// ports' VLAN IDs, trunks and LuCI's table.
import type { TabItem } from '@/components/ui/tabs';

export type SubnetsTab = 'subnets' | 'map' | 'vlans';

export const subnetTabs: readonly TabItem<SubnetsTab>[] = [
  {
    id: 'subnets',
    get label(): string {
      return tx('vlans', 'subnetsTab.subnets');
    },
  },
  {
    id: 'map',
    get label(): string {
      return tx('vlans', 'tabs.map');
    },
  },
  {
    id: 'vlans',
    get label(): string {
      return tx('vlans', 'tabs.vLANs');
    },
  },
];
