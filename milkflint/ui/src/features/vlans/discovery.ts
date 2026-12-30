import { tx } from '@/i18n/core';
// Discovery between subnets: mDNS passed between the two networks of a pair,
// which by itself never leaves its subnet. A pair is a section in MilkFlint's
// config naming two logical networks (so a moved address keeps working) and
// which services cross; the router's mDNS reflector runs while there's one to
// serve. These pages make pairs of the main network and a subnet; a pair of
// any two networks written by hand is served and listed too. A subnet's zone
// also needs a rule that lets its mDNS in, as most refuse what isn't DNS or
// DHCP. Plain functions, so the tests check them.
import type { Wanted } from '@/lib/api/owned';
import { bool, list, type Section, str } from '@/lib/api/uci';
import { listText } from '@/lib/format';
import type { ExtraId } from '../networks';

export const SERVICE_FILTERS = ['common', 'all', 'custom'] as const;
export type ServiceFilter = (typeof SERVICE_FILTERS)[number];

/** The groups mDNS is sent to, IPv4's and IPv6's. */
const GROUPS = ['224.0.0.251', 'ff02::fb'];

/** A pair as the router has it. */
export interface DiscoveryLink {
  section: string;
  networks: string[];
  services: ServiceFilter;
  custom: string[];
}

export interface Discovery {
  /** turned on at all */
  on: boolean;
  links: DiscoveryLink[];
}

export function readDiscovery(milkflint: readonly Section[]): Discovery {
  const links = milkflint
    .filter((s) => s['.type'] === 'mdns_link')
    .map((s): DiscoveryLink => ({
      section: s['.name'],
      networks: list(s, 'network'),
      services: SERVICE_FILTERS.find((f) => f === str(s, 'services')) ?? 'common',
      custom: list(s, 'service'),
    }))
    .filter((l) => l.networks.length === 2);
  return {
    on: bool(
      milkflint.find((s) => s['.name'] === 'mdns'),
      'enabled',
      false,
    ),
    links,
  };
}

/** The pairs of the main network and `id`: one, unless more were written by hand. */
export function mainLinks(links: readonly DiscoveryLink[], id: ExtraId): DiscoveryLink[] {
  return links.filter((l) => l.networks.includes('lan') && l.networks.includes(id));
}

/** The custom list as typed: service types by commas or spaces. */
export function serviceList(text: string): string[] {
  return text.split(/[\s,]+/).filter((x) => x !== '');
}

/** As the reflector reads them: `_ipp._tcp`. */
export function serviceListError(text: string): string | undefined {
  const names = serviceList(text);
  if (names.length === 0) return tx('vlans', 'discovery.nameAtLeastOneService');
  const bad = names.find((n) => !/^_[A-Za-z0-9-]{1,62}\._(?:tcp|udp)$/i.test(n));
  return bad === undefined ? undefined : tx('vlans', 'discovery.isntAServiceType', { name: bad });
}

export function serviceFilterLabel(f: ServiceFilter): string {
  return f === 'all'
    ? tx('vlans', 'discovery.allServices')
    : f === 'custom'
      ? tx('vlans', 'discovery.customList')
      : tx('vlans', 'discovery.smartHomeAndMedia');
}

/** A pair's sections: the pair itself, and the rule that lets the subnet's mDNS reach the router. */
export function discoveryWanted(pair: {
  id: ExtraId;
  /** the section it has, or undefined for a new one */
  section: string | undefined;
  services: ServiceFilter;
  custom: string;
  zone: string;
  ruleName: string;
}): Wanted[] {
  return [
    {
      config: 'milkflint',
      type: 'mdns_link',
      name: pair.section ?? linkName(pair.id),
      values: {
        network: ['lan', pair.id],
        services: pair.services,
        service: pair.services === 'custom' ? serviceList(pair.custom) : undefined,
      },
    },
    {
      config: 'firewall',
      type: 'rule',
      name: `${pair.id}_mdns`,
      values: {
        name: pair.ruleName,
        src: pair.zone,
        proto: ['udp'],
        dest_port: '5353',
        dest_ip: GROUPS,
        target: 'ACCEPT',
      },
    },
  ];
}

export function linkName(id: ExtraId): string {
  return `mdns_${id}`;
}

/** The section that turns discovery on or off, for every pair. */
export function switchWanted(on: boolean): Wanted {
  return { config: 'milkflint', type: 'mdns', name: 'mdns', values: { enabled: on ? '1' : '0' } };
}

/** A pair as the card lists it. */
export interface PairRow {
  section: string;
  /** "Main network ↔ Smart home" */
  title: string;
  services: string;
  /** the subnet whose editor changes it; undefined for a pair written by hand */
  edit: ExtraId | undefined;
  /** the main network isn't let through to the subnet: its devices are found but can't be connected to */
  blocked: boolean;
  /** what that subnet is called */
  subnet: string;
}

/** Every pair whose two networks are there, the main network named first. */
export function pairRows(
  links: readonly DiscoveryLink[],
  /** each network the router has, by its logical name */
  names: ReadonlyMap<string, string>,
  subnets: readonly {
    id: ExtraId;
    /** the main network may connect to it; undefined when that isn't known (its zone was renamed in LuCI) */
    fromLan: boolean | undefined;
  }[],
  /** the firewall forwards everything, whatever the subnets' switches say */
  forwardAll: boolean,
): PairRow[] {
  return links.flatMap((l): PairRow[] => {
    const nets = [...l.networks].sort((a, b) => Number(b === 'lan') - Number(a === 'lan'));
    const [a, b] = nets.map((n) => names.get(n));
    if (a === undefined || b === undefined) return [];
    const subnet = nets[0] === 'lan' ? subnets.find((s) => s.id === nets[1]) : undefined;
    return [
      {
        section: l.section,
        title: `${a} ↔ ${b}`,
        services: l.services === 'custom' ? listText(l.custom) : serviceFilterLabel(l.services),
        edit: subnet?.id,
        blocked: subnet?.fromLan === false && !forwardAll,
        subnet: b,
      },
    ];
  });
}
