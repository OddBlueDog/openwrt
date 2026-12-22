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
}

export interface WidgetProps extends HomeData {
  /** The size it's placed at: for what it shows, not how (its card adapts to its box by container queries). */
  size: Size;
}

/** The catalogue's groups, in its order. */
export const GROUPS = ['Internet', 'Wi-Fi', 'Devices', 'Blocking', 'VPN', 'Router'] as const;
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
    title: 'Traffic map',
    description: 'What’s flowing now, to and from each device: how full the line is, and how the router’s keeping up.',
    icon: SplineIcon,
    group: 'Internet',
    sizes: [size(4, 2), size(3, 2), size(2, 2)],
    render: ({ d, live, ap }) => <TrafficMapCard d={d} live={live} ap={ap} />,
  },
  responsiveness: {
    title: 'Responsiveness',
    description: 'How quickly the internet answers, at rest and under load, with the hour’s pings.',
    icon: ActivityIcon,
    group: 'Internet',
    sizes: [size(2, 2), size(3, 2), size(4, 2), size(1, 1)],
    render: ({ live, size: s }) => (s.w === 1 ? <own.ResponsivenessTile live={live} /> : <own.ResponsivenessCard live={live} />),
  },
  internet: {
    title: 'Internet',
    description: 'Online or not, the speed now, and the addresses your provider gave.',
    icon: GlobeIcon,
    group: 'Internet',
    sizes: [size(1, 1), size(2, 1)],
    render: ({ d, ap }) => <InternetTile d={d} ap={ap} />,
  },
  throughput: {
    title: 'Throughput',
    description: 'Download and upload over the last two minutes, on the internet or the Wi-Fi.',
    icon: ArrowDownUpIcon,
    group: 'Internet',
    sizes: [size(4, 1), size(2, 1), size(3, 1), size(2, 2)],
    render: ({ d }) => <TrafficCard d={d} />,
  },
  'internet-details': {
    title: 'Internet connection',
    description: 'How the router connects: its protocol, addresses, gateway and DNS servers.',
    icon: EthernetPortIcon,
    group: 'Internet',
    sizes: [size(1, 2), size(2, 1)],
    render: ({ d, ap }) => <InternetDetailsCard d={d} ap={ap} />,
  },
  'smart-queue': {
    title: 'Smart Queue',
    description: 'CAKE’s own figures: the limits it shapes to, its delay and what it dropped or marked.',
    icon: GaugeIcon,
    group: 'Internet',
    sizes: [size(2, 1), size(1, 2), size(1, 1), size(2, 2)],
    render: ({ d, ap, size: s }) => (s.w === 1 && s.h === 1 ? <SqmTile d={d} ap={ap} /> : <SqmCard d={d} ap={ap} />),
  },
  path: {
    title: 'Path',
    description: 'The way from the internet to your devices, and what the router measures at each step.',
    icon: WaypointsIcon,
    group: 'Internet',
    sizes: [size(4, 1), size(2, 2), size(4, 2)],
    render: ({ d, ap, live }) => <PathCard d={d} ap={ap} live={live} />,
  },
  wifi: {
    title: 'Wi-Fi',
    description: 'Whether each band is on, and how many devices use it.',
    icon: WifiIcon,
    group: 'Wi-Fi',
    sizes: [size(1, 1), size(2, 1)],
    render: ({ d }) => <WifiTile d={d} />,
  },
  radios: {
    title: 'Radios',
    description: 'Each band’s networks, channel, power and devices.',
    icon: RadioTowerIcon,
    group: 'Wi-Fi',
    sizes: [size(1, 1), size(2, 1)],
    render: ({ d }) => <RadiosCard d={d} />,
  },
  'busiest-devices': {
    title: 'Busiest devices',
    description: 'The devices moving the most data now, on the Wi-Fi (with their signal) and on Ethernet.',
    icon: ChartBarDecreasingIcon,
    group: 'Devices',
    sizes: [size(3, 2), size(2, 2), size(4, 1), size(4, 2), size(1, 1)],
    render: ({ d, size: s }) => (s.w === 1 ? <BusiestTile d={d} /> : <BusiestCard d={d} rows={s.h} />),
  },
  devices: {
    title: 'Devices',
    description: 'How many devices are online, on the Wi-Fi and wired.',
    icon: MonitorSmartphoneIcon,
    group: 'Devices',
    sizes: [size(1, 1), size(2, 1)],
    render: ({ d }) => <DevicesTile d={d} />,
  },
  'device-control': {
    title: 'Device control',
    description:
      'The internet now for each group of devices and single device (off until 07:00, paused, on), with Pause beside them.',
    icon: ShieldUserIcon,
    group: 'Devices',
    sizes: [size(2, 1), size(1, 1), size(1, 2), size(2, 2)],
    render: () => <own.DeviceControlCard />,
    hidden: ({ ap }) => ap,
  },
  usage: {
    title: 'Data usage',
    description: 'What was downloaded and uploaded this period, and by which devices.',
    icon: ChartColumnIcon,
    group: 'Devices',
    sizes: [size(2, 1), size(1, 1)],
    render: ({ ap }) => <own.UsageCard ap={ap} />,
  },
  'leases-v4': {
    title: 'IPv4 leases',
    description: 'The devices holding an IPv4 address from the router: their MAC, and how long each lease has left.',
    icon: NetworkIcon,
    group: 'Devices',
    sizes: [size(2, 1), size(1, 1), size(2, 2), size(3, 2), size(4, 1), size(4, 2)],
    render: ({ size: s }) => <own.LeasesCard family="v4" size={s} />,
    hidden: ({ ap }) => ap,
  },
  'leases-v6': {
    title: 'IPv6 leases',
    description: 'The devices holding an IPv6 address from the router’s DHCPv6 server: their MAC and DUID.',
    icon: ServerIcon,
    group: 'Devices',
    sizes: [size(2, 1), size(1, 1), size(2, 2), size(3, 2), size(4, 1), size(4, 2)],
    render: ({ size: s }) => <own.LeasesCard family="v6" size={s} />,
    hidden: ({ ap }) => ap,
  },
  connections: {
    title: 'Connections',
    description: 'How many connections the router is tracking, and which devices have the most.',
    icon: ArrowLeftRightIcon,
    group: 'Devices',
    sizes: [size(1, 1), size(2, 1), size(2, 2)],
    render: ({ d, size: s }) => <ConnectionsCard d={d} size={s} />,
    hidden: ({ ap }) => ap,
  },
  ports: {
    title: 'Ethernet ports',
    description: 'Which of the router’s ports have a cable in, at what speed, and their traffic now.',
    icon: CableIcon,
    group: 'Devices',
    sizes: [size(2, 1), size(4, 1), size(1, 1)],
    render: ({ d }) => <PortsCard d={d} />,
  },
  cpu: {
    title: 'CPU',
    description: 'The processor’s use now, each core, the load and the last two minutes.',
    icon: CpuIcon,
    group: 'Router',
    sizes: [size(2, 1), size(1, 2), size(4, 1), size(1, 1)],
    render: ({ d, size: s }) => (s.w === 1 && s.h === 1 ? <CpuTile d={d} /> : <CpuCard d={d} />),
  },
  memory: {
    title: 'Memory',
    description: 'Memory in use, with the buffers and cache Linux frees when they’re needed.',
    icon: MemoryStickIcon,
    group: 'Router',
    sizes: [size(1, 1), size(2, 1)],
    render: ({ d }) => <MemoryCard d={d} />,
  },
  system: {
    title: 'System',
    description: 'How long the router has been up, its firmware, storage and connections.',
    icon: RouterIcon,
    group: 'Router',
    sizes: [size(1, 1), size(2, 1)],
    render: ({ d }) => <SystemCard d={d} />,
  },
  temperatures: {
    title: 'Temperatures',
    description: 'Each sensor’s reading, with its low and high over the last minutes or hour.',
    icon: ThermometerIcon,
    group: 'Router',
    sizes: [size(4, 1), size(2, 1), size(1, 2), size(1, 1)],
    render: ({ d, size: s }) => (s.w === 1 && s.h === 1 ? <TemperatureTile d={d} /> : <TemperaturesCard d={d} />),
    // a router (or VM) without sensors
    hidden: ({ d }) => d.stats.temperatures.length === 0,
  },
  schedules: {
    title: 'Scheduled tasks',
    description: 'The next restart, Wi-Fi switch or other scheduled job, by the router’s clock.',
    icon: CalendarClockIcon,
    group: 'Router',
    sizes: [size(1, 1)],
    render: ({ d }) => <ScheduleCard d={d} />,
  },
  'guest-wifi': {
    title: 'Guest Wi-Fi',
    description: 'Your guest network, its devices, and its password and join code behind Show.',
    icon: UsersIcon,
    group: 'Wi-Fi',
    sizes: [size(2, 1), size(1, 1)],
    render: () => <own.GuestCard />,
    // a router-mode page: the main router has the guest network
    hidden: ({ ap }) => ap,
  },
  banip: {
    title: 'banIP',
    description: 'The addresses on its block lists, and what it blocked in the last hour.',
    icon: ShieldXIcon,
    group: 'Blocking',
    sizes: [size(1, 1), size(2, 1)],
    render: () => <own.BanipCard />,
    // the main router faces the internet
    hidden: ({ ap }) => ap,
  },
  dnsfilter: {
    title: 'Filtered Milk',
    description: 'The share of your devices’ lookups it blocked today.',
    icon: MilkIcon,
    group: 'Blocking',
    sizes: [size(1, 1)],
    render: () => <own.DnsFilterCard />,
    // the main router answers lookups
    hidden: ({ ap }) => ap,
  },
  'dnsfilter-insights': {
    title: 'Filtered Milk lookups',
    description: 'Lookups and blocks over the day, the names it blocked and let through most, and the devices asking most.',
    icon: ChartAreaIcon,
    group: 'Blocking',
    sizes: [size(4, 2), size(3, 2), size(2, 1)],
    render: ({ size: s }) => <own.DnsFilterInsightsCard size={s} />,
    hidden: ({ ap }) => ap,
  },
  adguardhome: {
    title: 'AdGuard Home',
    description: 'The share of your devices’ lookups it blocked, and how quickly it answers.',
    icon: ShieldBanIcon,
    group: 'Blocking',
    sizes: [size(1, 1)],
    render: () => <own.AdGuardCard />,
    // the main router answers lookups
    hidden: ({ ap }) => ap,
  },
  'adguardhome-insights': {
    title: 'AdGuard Home lookups',
    description: 'Lookups and blocks over the day, the names asked for and blocked most, and the devices asking most.',
    icon: ScanSearchIcon,
    group: 'Blocking',
    sizes: [size(4, 2), size(3, 2)],
    render: () => <own.AdGuardInsightsCard />,
    hidden: ({ ap }) => ap,
  },
  vpn: {
    title: 'VPN',
    description: 'Whether your devices’ traffic goes through a VPN, and how much has.',
    icon: RouteIcon,
    group: 'VPN',
    sizes: [size(1, 1)],
    render: () => <own.VpnCard />,
    // no internet port of its own to send traffic from
    hidden: ({ ap }) => ap,
  },
  'remote-access': {
    title: 'Remote access',
    description: 'Which of your phones and laptops are connected from away.',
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
