// The page's two tabs: Subnets first (#/subnets), for everyone; VLANs
// (#/subnets/vlans) for the ports' VLAN IDs, trunks and LuCI's table.
import type { TabItem } from '@/components/ui/tabs';

export type SubnetsTab = 'subnets' | 'vlans';

export const subnetTabs: readonly TabItem<SubnetsTab>[] = [
  { id: 'subnets', label: 'Subnets' },
  { id: 'vlans', label: 'VLANs' },
];
