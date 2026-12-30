// Every network the router runs beside the main one (LAN): the guest
// networks (Guest Wi-Fi page) and the subnets made on Subnets & VLANs. Each is an
// interface with a firewall zone of the same name, a bridge of its own and,
// when it has Wi-Fi, access points. The pages that treat them alike (the
// firewall's labels and rule warnings, the DNS intercept, the VPN's "who uses
// it", the Wi-Fi pages leaving their access points out) ask here, so a new
// kind of network is added in one place. Device control's rules match every
// zone already; its "Guest Wi-Fi's internet off" switch is for guest networks.
import { tx } from '@/i18n/core';
import { list, type Section, str } from '@/lib/api/uci';
import { defaultGuestLabel, GUEST_IDS, type GuestId, guestLabels, isGuestNetwork } from './wifi-guest/guest';
import { defaultVnetLabel, isVnet, VNET_IDS, VNET_META_TYPE, type VnetId } from './vlans/ids';

/** Every extra network's interface (and zone) name, guest networks first. */
export const EXTRA_IDS = [...GUEST_IDS, ...VNET_IDS] as const;
export type ExtraId = GuestId | VnetId;

export function isExtraNetwork(name: string | undefined): name is ExtraId {
  return isGuestNetwork(name) || isVnet(name);
}

/** br-guest, br-net1…: each extra network's own bridge. */
export function extraBridge(id: ExtraId): string {
  return `br-${id}`;
}

/** The page that sets a network up and keeps it. */
export function extraPage(id: ExtraId): { page: 'wifi-guest' | 'subnets'; title: string } {
  return isGuestNetwork(id)
    ? {
        page: 'wifi-guest',
        get title() {
          return tx('menu', 'page.wifi-guest.title');
        },
      }
    : {
        page: 'subnets',
        get title() {
          return tx('menu', 'page.subnets.title');
        },
      };
}

/** A network's name when it has none of its own: "Guests", "Network 2"… */
export function defaultExtraLabel(id: ExtraId): string {
  return isGuestNetwork(id) ? defaultGuestLabel(id) : defaultVnetLabel(id);
}

/** What the pages call each network: its label in /etc/config/milkflint, or its default. */
export function extraLabels(milkflint: readonly Section[]): Record<ExtraId, string> {
  const vnets = Object.fromEntries(
    VNET_IDS.map((id) => {
      const set = str(
        milkflint.find((s) => s['.type'] === VNET_META_TYPE && s['.name'] === id),
        'label',
      )?.trim();
      return [id, set === undefined || set === '' ? defaultVnetLabel(id) : set];
    }),
  ) as Record<VnetId, string>;
  return { ...guestLabels(milkflint), ...vnets };
}

/** What the pages call a network: the main one, a guest network or subnet by its label, else its interface's name. */
export function networkLabel(name: string, labels: Readonly<Record<string, string>>): string {
  if (name === 'lan') return tx('clients', 'api.mainNetwork');
  return isExtraNetwork(name) ? (labels[name] ?? name) : name;
}

/** The extra networks that have a firewall zone, in EXTRA_IDS order. */
export function extraZones(firewall: readonly Section[]): ExtraId[] {
  return EXTRA_IDS.filter((id) => firewall.some((s) => s['.type'] === 'zone' && str(s, 'name') === id));
}

/** A wifi-iface's networks (from UCI, or netifd's status) include an extra network. */
export function onExtraNetwork(networks: readonly string[] | undefined): boolean {
  return networks?.some(isExtraNetwork) === true;
}

/** An access point an extra network's page keeps: the Wi-Fi pages leave it out of their own settings. */
export function isExtraIface(s: Section): boolean {
  return s['.type'] === 'wifi-iface' && onExtraNetwork(list(s, 'network'));
}

/**
 * The firewall sections the subnet model makes and keeps up for a network,
 * by section name: its zone, its forwardings (to the internet, the home
 * network, from the home network, to each other extra network) and its
 * rules. A guest network's are named the same way (guest_wan, guest_dns).
 */
export function extraFirewallSections(id: ExtraId): string[] {
  return [
    id,
    `${id}_wan`,
    `${id}_lan`,
    `lan_${id}`,
    ...EXTRA_IDS.filter((o) => o !== id).map((o) => `${id}_to_${o}`),
    `${id}_dns`,
    `${id}_dhcp`,
    `${id}_dhcpv6`,
    `${id}_icmpv6`,
    `${id}_upstream`,
    `${id}_mdns`,
  ];
}
