import {
  BanIcon,
  GaugeIcon,
  GlobeLockIcon,
  MonitorSmartphoneIcon,
  NetworkIcon,
  SettingsIcon,
  ShieldIcon,
  SlidersHorizontalIcon,
  WifiIcon,
} from 'lucide-react';
import type { GroupDef } from './types';

// The menu, by task: what people do every day first, then what they set up
// once, then the router itself. Top-level pages (Home, Internet) share the
// order scale with the groups. Titles: menu.json's group.<id>.
export const groups: readonly GroupDef[] = [
  { id: 'devices', icon: MonitorSmartphoneIcon, order: 10, band: 'everyday' },
  { id: 'wifi', icon: WifiIcon, order: 20, band: 'everyday' },
  { id: 'speed', icon: GaugeIcon, order: 40, band: 'everyday' },
  { id: 'network', icon: NetworkIcon, order: 50, band: 'setup' },
  { id: 'security', icon: ShieldIcon, order: 60, band: 'setup' },
  // what blocks names (Filtered Milk, AdGuard Home) and addresses (banIP)
  { id: 'blocking', icon: BanIcon, order: 65, band: 'setup' },
  { id: 'vpn', icon: GlobeLockIcon, order: 70, band: 'setup' },
  { id: 'system', icon: SettingsIcon, order: 80, band: 'router' },
  { id: 'advanced', icon: SlidersHorizontalIcon, order: 90, band: 'router' },
];
