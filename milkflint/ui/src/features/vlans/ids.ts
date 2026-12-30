import { tx } from '@/i18n/core';
// The VLAN networks' names. Each one Subnets & VLANs sets up is its own
// network as OpenWrt's guide makes one, so LuCI shows every part in its
// usual place: an interface (net1, net2…) on a bridge of its own (br-net1),
// a DHCP pool, a firewall zone, and access points when it has Wi-Fi. A VLAN
// joins it to the router's ports: the switch bridge's VLAN device (br-lan.20)
// is a port of the network's bridge. What the page calls it ("Cameras") is
// MilkFlint's own setting (milkflint.<id>.label), as OpenWrt has nowhere for it.
// No imports, so every page can know these names without cycles.

/** The VLAN networks' interface names, in the order new ones take them. */
export const VNET_IDS = ['net1', 'net2', 'net3', 'net4', 'net5', 'net6', 'net7', 'net8'] as const;
export type VnetId = (typeof VNET_IDS)[number];

export function isVnet(name: string | undefined): name is VnetId {
  return VNET_IDS.some((id) => id === name);
}

/** br-net1, br-net2…: each VLAN network's own bridge. */
export function vnetBridge(id: VnetId): string {
  return `br-${id}`;
}

/** "Network 1"…: a VLAN network's name when it has none of its own. */
export function defaultVnetLabel(id: VnetId): string {
  return tx('vlans', 'ids.network', { value: String(VNET_IDS.indexOf(id) + 1) });
}

/** milkflint.<id>: the section with a VLAN network's label, what it's for and its VLAN ID. */
export const VNET_META_TYPE = 'vlan_network';

/** milkflint.vlan<vid>: a pass-through VLAN's label. */
export const VLAN_META_TYPE = 'vlan';
