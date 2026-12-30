import { tx } from '@/i18n/core';
// Every widget Home can show, by id: what the catalogue says of it (title,
// one line, icon, group), the sizes it offers (columns by rows; the first is
// its default) and how it draws. WidgetId comes from this record's keys, so
// adding a widget is one entry here. A widget with nothing to show on this
// router (no temperature sensors) says so with `hidden`: Home leaves it out,
// and the catalogue says why.
import {
  ActivityIcon,
  ArrowDownUpIcon,
  ArrowLeftRightIcon,
  BatteryChargingIcon,
  CableIcon,
  CalendarClockIcon,
  ChartAreaIcon,
  ChartBarDecreasingIcon,
  ChartColumnIcon,
  CpuIcon,
  EthernetPortIcon,
  GaugeIcon,
  GlobeIcon,
  type LucideIcon,
  MemoryStickIcon,
  MilkIcon,
  MonitorSmartphoneIcon,
  NetworkIcon,
  RadioTowerIcon,
  RouteIcon,
  RouterIcon,
  ScanSearchIcon,
  ShieldBanIcon,
  ShieldUserIcon,
  ServerIcon,
  ShieldXIcon,
  SmartphoneIcon,
  SplineIcon,
  ThermometerIcon,
  UsersIcon,
  WaypointsIcon,
  WifiIcon,
} from 'lucide-react';
import { memo, type ReactElement } from 'react';
import type { Live as Polled } from '@/lib/query/use-live';
import type { Live } from '../network-quality/live';
import type { UpsStatus } from '../ups/api';
import { BusiestCard } from './clients-card';
import { ConnectionsCard } from './connections-card';
import { DeviceControlCard } from './device-control-card';
import { GuestCard } from './guest-card';
import { InternetDetailsCard } from './internet-details-card';
import { LeasesCard } from './leases-card';
import { type Catalog, type Height, type Layout, parseLayout, type Size, type Width } from './layout';
import { PathCard } from './path-card';
import { PortsCard } from './ports-card';
import { RadiosCard } from './radios-card';
import { CpuCard, MemoryCard } from './resources-cards';
import { ResponsivenessCard } from './responsiveness-card';
import { ScheduleCard } from './schedule-card';
import { AdGuardCard, AdGuardInsightsCard, BanipCard, DnsFilterCard, DnsFilterInsightsCard } from './security-cards';
import { SqmCard } from './sqm-card';
import { SystemCard } from './system-card';
import { TemperaturesCard } from './temperatures-card';
import { BusiestTile, CpuTile, DevicesTile, InternetTile, ResponsivenessTile, SqmTile, TemperatureTile, WifiTile } from './tiles';
import { TrafficCard } from './traffic-card';
import { TrafficMapCard } from './traffic-map/card';
import { UpsCard } from './ups-card';
import { UsageCard } from './usage-card';
import type { Dashboard } from './use-dashboard';
import { RemoteAccessCard, VpnCard } from './vpn-cards';

/** The ones that show nothing of Home's own reading: a new one leaves them as they are. */
const own = {
  ResponsivenessTile: memo(ResponsivenessTile),
  ResponsivenessCard: memo(ResponsivenessCard),
  DeviceControlCard: memo(DeviceControlCard),
  UsageCard: memo(UsageCard),
  LeasesCard: memo(LeasesCard),
  GuestCard: memo(GuestCard),
  BanipCard: memo(BanipCard),
  DnsFilterCard: memo(DnsFilterCard),
  DnsFilterInsightsCard: memo(DnsFilterInsightsCard),
  AdGuardCard: memo(AdGuardCard),
  AdGuardInsightsCard: memo(AdGuardInsightsCard),
  VpnCard: memo(VpnCard),
  RemoteAccessCard: memo(RemoteAccessCard),
};

/** What every widget is drawn from: Home's own poll, Network Quality's pings, and the router's mode. */
export interface HomeData {
  d: Dashboard;
  /** Network Quality's samples, shared by the widgets that show them. */
  live: Polled<Live>;
  /** Access point mode: the way out is the main router. */
  ap: boolean;
  /** The UPS; null when there's none, left out until it's known. */
  ups?: UpsStatus | null | undefined;
}

export interface WidgetProps extends HomeData {
  /** The size it's placed at: for what it shows, not how (its card adapts to its box by container queries). */
  size: Size;
}

/** The catalogue's groups, in its order. */
export const GROUPS = ['Internet', 'Wi-Fi', 'Devices', 'Blocking', 'VPN', 'Router'] as const;
export function groupTitle(group: Group): string {
  switch (group) {
    case 'Internet':
      return tx('dashboard', 'glance.internet');
    case 'Devices':
      return tx('dashboard', 'glance.devices');
    case 'Blocking':
      return tx('dashboard', 'widgets.blocking');
    case 'Router':
      return tx('dashboard', 'path.router.name');
    case 'VPN':
    case 'Wi-Fi':
      return group;
  }
}
export type Group = (typeof GROUPS)[number];

export interface WidgetDef {
  readonly title: string;
  /** One line for the catalogue: what it shows. */
  readonly description: string;
  /** Lucide, and no other widget's (DESIGN.md, "Signature: Home's widgets"). */
  readonly icon: LucideIcon;
  readonly group: Group;
  /** The sizes it looks right at, its default first. */
  readonly sizes: readonly [Size, ...Size[]];
  readonly render: (props: WidgetProps) => ReactElement;
  /** Nothing to show on this router (not a feature that's off: the widget says so itself). */
  readonly hidden?: (data: HomeData) => boolean;
}

const size = (w: Width, h: Height): Size => ({ w, h });

export const widgets = {
  'traffic-map': {
    get title(): string {
      return tx('dashboard', 'widgets.trafficMap');
    },
    get description(): string {
      return tx('dashboard', 'widgets.whatsFlowingNowToAndFromEach');
    },
    icon: SplineIcon,
    group: 'Internet',
    sizes: [size(4, 2), size(3, 2), size(2, 2)],
    render: ({ d, live, ap }) => <TrafficMapCard d={d} live={live} ap={ap} />,
  },
  responsiveness: {
    get title(): string {
      return tx('dashboard', 'glance.responsiveness');
    },
    get description(): string {
      return tx('dashboard', 'widget.responsiveness.description');
    },
    icon: ActivityIcon,
    group: 'Internet',
    sizes: [size(2, 2), size(3, 2), size(4, 2), size(1, 1)],
    render: ({ live, size: s }) => (s.w === 1 ? <own.ResponsivenessTile live={live} /> : <own.ResponsivenessCard live={live} />),
  },
  internet: {
    get title(): string {
      return tx('dashboard', 'glance.internet');
    },
    get description(): string {
      return tx('dashboard', 'widget.internet.description');
    },
    icon: GlobeIcon,
    group: 'Internet',
    sizes: [size(1, 1), size(2, 1)],
    render: ({ d, ap }) => <InternetTile d={d} ap={ap} />,
  },
  throughput: {
    get title(): string {
      return tx('dashboard', 'widget.throughput.title');
    },
    get description(): string {
      return tx('dashboard', 'widget.throughput.description');
    },
    icon: ArrowDownUpIcon,
    group: 'Internet',
    sizes: [size(4, 1), size(2, 1), size(3, 1), size(2, 2)],
    render: ({ d }) => <TrafficCard d={d} />,
  },
  'internet-details': {
    get title(): string {
      return tx('dashboard', 'widget.internet-details.title');
    },
    get description(): string {
      return tx('dashboard', 'widget.internet-details.description');
    },
    icon: EthernetPortIcon,
    group: 'Internet',
    sizes: [size(1, 2), size(2, 1)],
    render: ({ d, ap }) => <InternetDetailsCard d={d} ap={ap} />,
  },
  'smart-queue': {
    get title(): string {
      return tx('dashboard', 'path.sqm.name');
    },
    get description(): string {
      return tx('dashboard', 'widget.smart-queue.description');
    },
    icon: GaugeIcon,
    group: 'Internet',
    sizes: [size(2, 1), size(1, 2), size(1, 1), size(2, 2)],
    render: ({ d, ap, size: s }) => (s.w === 1 && s.h === 1 ? <SqmTile d={d} ap={ap} /> : <SqmCard d={d} ap={ap} />),
  },
  path: {
    get title(): string {
      return tx('dashboard', 'widget.path.title');
    },
    get description(): string {
      return tx('dashboard', 'widget.path.description');
    },
    icon: WaypointsIcon,
    group: 'Internet',
    sizes: [size(4, 1), size(2, 2), size(4, 2)],
    render: ({ d, ap, live }) => <PathCard d={d} ap={ap} live={live} />,
  },
  wifi: {
    title: 'Wi-Fi',
    get description(): string {
      return tx('dashboard', 'widget.wifi.description');
    },
    icon: WifiIcon,
    group: 'Wi-Fi',
    sizes: [size(1, 1), size(2, 1)],
    render: ({ d }) => <WifiTile d={d} />,
  },
  radios: {
    get title(): string {
      return tx('dashboard', 'widget.radios.title');
    },
    get description(): string {
      return tx('dashboard', 'widget.radios.description');
    },
    icon: RadioTowerIcon,
    group: 'Wi-Fi',
    sizes: [size(1, 1), size(2, 1)],
    render: ({ d }) => <RadiosCard d={d} />,
  },
  'busiest-devices': {
    get title(): string {
      return tx('dashboard', 'tile.busiest.title');
    },
    get description(): string {
      return tx('dashboard', 'widgets.theDevicesMovingTheMostDataNow');
    },
    icon: ChartBarDecreasingIcon,
    group: 'Devices',
    sizes: [size(3, 2), size(2, 2), size(4, 1), size(4, 2), size(1, 1)],
    render: ({ d, size: s }) => (s.w === 1 ? <BusiestTile d={d} /> : <BusiestCard d={d} rows={s.h} />),
  },
  devices: {
    get title(): string {
      return tx('dashboard', 'glance.devices');
    },
    get description(): string {
      return tx('dashboard', 'widget.devices.description');
    },
    icon: MonitorSmartphoneIcon,
    group: 'Devices',
    sizes: [size(1, 1), size(2, 1)],
    render: ({ d }) => <DevicesTile d={d} />,
  },
  'device-control': {
    get title(): string {
      return tx('dashboard', 'widget.device-control.title');
    },
    get description(): string {
      return tx('dashboard', 'widget.device-control.description');
    },
    icon: ShieldUserIcon,
    group: 'Devices',
    sizes: [size(2, 1), size(1, 1), size(1, 2), size(2, 2)],
    render: () => <own.DeviceControlCard />,
    hidden: ({ ap }) => ap,
  },
  usage: {
    get title(): string {
      return tx('dashboard', 'widget.usage.title');
    },
    get description(): string {
      return tx('dashboard', 'widget.usage.description');
    },
    icon: ChartColumnIcon,
    group: 'Devices',
    sizes: [size(2, 1), size(1, 1)],
    render: ({ ap }) => <own.UsageCard ap={ap} />,
  },
  'leases-v4': {
    get title(): string {
      return tx('dashboard', 'leasesCard.iPv4Leases');
    },
    get description(): string {
      return tx('dashboard', 'widgets.theDevicesHoldingAnIPv4AddressFrom');
    },
    icon: NetworkIcon,
    group: 'Devices',
    sizes: [size(2, 1), size(1, 1), size(2, 2), size(3, 2), size(4, 1), size(4, 2)],
    render: ({ size: s }) => <own.LeasesCard family="v4" size={s} />,
    hidden: ({ ap }) => ap,
  },
  'leases-v6': {
    get title(): string {
      return tx('dashboard', 'leasesCard.iPv6Leases');
    },
    get description(): string {
      return tx('dashboard', 'widgets.theDevicesHoldingAnIPv6AddressFrom');
    },
    icon: ServerIcon,
    group: 'Devices',
    sizes: [size(2, 1), size(1, 1), size(2, 2), size(3, 2), size(4, 1), size(4, 2)],
    render: ({ size: s }) => <own.LeasesCard family="v6" size={s} />,
    hidden: ({ ap }) => ap,
  },
  connections: {
    get title(): string {
      return tx('dashboard', 'system.connections');
    },
    get description(): string {
      return tx('dashboard', 'widgets.howManyConnectionsTheRouterIsTracking');
    },
    icon: ArrowLeftRightIcon,
    group: 'Devices',
    sizes: [size(1, 1), size(2, 1), size(2, 2)],
    render: ({ d, size: s }) => <ConnectionsCard d={d} size={s} />,
    hidden: ({ ap }) => ap,
  },
  ports: {
    get title(): string {
      return tx('dashboard', 'widget.ports.title');
    },
    get description(): string {
      return tx('dashboard', 'widget.ports.description');
    },
    icon: CableIcon,
    group: 'Devices',
    sizes: [size(2, 1), size(4, 1), size(1, 1)],
    render: ({ d }) => <PortsCard d={d} />,
  },
  cpu: {
    title: 'CPU',
    get description(): string {
      return tx('dashboard', 'widget.cpu.description');
    },
    icon: CpuIcon,
    group: 'Router',
    sizes: [size(2, 1), size(1, 2), size(4, 1), size(1, 1)],
    render: ({ d, size: s }) => (s.w === 1 && s.h === 1 ? <CpuTile d={d} /> : <CpuCard d={d} />),
  },
  memory: {
    get title(): string {
      return tx('dashboard', 'widget.memory.title');
    },
    get description(): string {
      return tx('dashboard', 'widget.memory.description');
    },
    icon: MemoryStickIcon,
    group: 'Router',
    sizes: [size(1, 1), size(2, 1)],
    render: ({ d }) => <MemoryCard d={d} />,
  },
  system: {
    get title(): string {
      return tx('dashboard', 'widget.system.title');
    },
    get description(): string {
      return tx('dashboard', 'widget.system.description');
    },
    icon: RouterIcon,
    group: 'Router',
    sizes: [size(1, 1), size(2, 1)],
    render: ({ d }) => <SystemCard d={d} />,
  },
  temperatures: {
    get title(): string {
      return tx('dashboard', 'widget.temperatures.title');
    },
    get description(): string {
      return tx('dashboard', 'widget.temperatures.description');
    },
    icon: ThermometerIcon,
    group: 'Router',
    sizes: [size(4, 1), size(2, 1), size(1, 2), size(1, 1)],
    render: ({ d, size: s }) => (s.w === 1 && s.h === 1 ? <TemperatureTile d={d} /> : <TemperaturesCard d={d} />),
    // a router (or VM) without sensors
    hidden: ({ d }) => d.stats.temperatures.length === 0,
  },
  ups: {
    get title(): string {
      return tx('ups', 'title');
    },
    get description(): string {
      return tx('ups', 'widget.description');
    },
    icon: BatteryChargingIcon,
    group: 'Router',
    sizes: [size(1, 1), size(2, 1)],
    render: ({ ups }) => (ups === undefined || ups === null ? <></> : <UpsCard status={ups} />),
    // a router without one
    hidden: ({ ups }) => ups === undefined || ups === null,
  },
  schedules: {
    get title(): string {
      return tx('dashboard', 'widget.schedules.title');
    },
    get description(): string {
      return tx('dashboard', 'widget.schedules.description');
    },
    icon: CalendarClockIcon,
    group: 'Router',
    sizes: [size(1, 1)],
    render: ({ d }) => <ScheduleCard d={d} />,
  },
  'guest-wifi': {
    get title(): string {
      return tx('dashboard', 'widget.guest-wifi.title');
    },
    get description(): string {
      return tx('dashboard', 'widget.guest-wifi.description');
    },
    icon: UsersIcon,
    group: 'Wi-Fi',
    sizes: [size(2, 1), size(1, 1)],
    render: () => <own.GuestCard />,
    // a router-mode page: the main router has the guest network
    hidden: ({ ap }) => ap,
  },
  banip: {
    title: 'banIP',
    get description(): string {
      return tx('dashboard', 'widget.banip.description');
    },
    icon: ShieldXIcon,
    group: 'Blocking',
    sizes: [size(1, 1), size(2, 1)],
    render: () => <own.BanipCard />,
    // the main router faces the internet
    hidden: ({ ap }) => ap,
  },
  dnsfilter: {
    get title(): string {
      return tx('dashboard', 'securityCards.filteredMilk');
    },
    get description(): string {
      return tx('dashboard', 'widgets.theShareOfYourDevicesLookupsIt');
    },
    icon: MilkIcon,
    group: 'Blocking',
    sizes: [size(1, 1)],
    render: () => <own.DnsFilterCard />,
    // the main router answers lookups
    hidden: ({ ap }) => ap,
  },
  'dnsfilter-insights': {
    get title(): string {
      return tx('dashboard', 'widgets.filteredMilkLookups');
    },
    get description(): string {
      return tx('dashboard', 'widgets.lookupsAndBlocksOverTheDayThe');
    },
    icon: ChartAreaIcon,
    group: 'Blocking',
    sizes: [size(4, 2), size(3, 2), size(2, 1)],
    render: ({ size: s }) => <own.DnsFilterInsightsCard size={s} />,
    hidden: ({ ap }) => ap,
  },
  adguardhome: {
    title: 'AdGuard Home',
    get description(): string {
      return tx('dashboard', 'widget.adguardhome.description');
    },
    icon: ShieldBanIcon,
    group: 'Blocking',
    sizes: [size(1, 1)],
    render: () => <own.AdGuardCard />,
    // the main router answers lookups
    hidden: ({ ap }) => ap,
  },
  'adguardhome-insights': {
    get title(): string {
      return tx('dashboard', 'widgets.adGuardHomeLookups');
    },
    get description(): string {
      return tx('dashboard', 'widgets.lookupsAndBlocksOverTheDayThe2');
    },
    icon: ScanSearchIcon,
    group: 'Blocking',
    sizes: [size(4, 2), size(3, 2)],
    render: () => <own.AdGuardInsightsCard />,
    hidden: ({ ap }) => ap,
  },
  vpn: {
    title: 'VPN',
    get description(): string {
      return tx('dashboard', 'widget.vpn.description');
    },
    icon: RouteIcon,
    group: 'VPN',
    sizes: [size(1, 1)],
    render: () => <own.VpnCard />,
    // no internet port of its own to send traffic from
    hidden: ({ ap }) => ap,
  },
  'remote-access': {
    get title(): string {
      return tx('dashboard', 'widget.remote-access.title');
    },
    get description(): string {
      return tx('dashboard', 'widget.remote-access.description');
    },
    icon: SmartphoneIcon,
    group: 'VPN',
    sizes: [size(1, 1)],
    render: () => <own.RemoteAccessCard />,
    // a router-mode page: the main router faces the internet
    hidden: ({ ap }) => ap,
  },
} as const satisfies Record<string, WidgetDef>;

export type WidgetId = keyof typeof widgets;

/** The widgets as the layout functions need them. */
export const catalog: Catalog<WidgetId> = widgets;

/** A layout from anywhere (the router, a theme), as Home can show it. */
export function parseHome(raw: unknown): Layout<WidgetId> {
  return parseLayout(raw, catalog);
}

/** A widget's entry, as every entry's common shape. */
export function definition(id: WidgetId): WidgetDef {
  return widgets[id];
}

export function isWidgetId(id: string): id is WidgetId {
  return Object.hasOwn(widgets, id);
}

/** Every widget's id, in the registry's order. */
export const WIDGET_IDS: readonly WidgetId[] = Object.keys(widgets).filter(isWidgetId);
