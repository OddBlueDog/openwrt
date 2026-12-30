// The feature registry: every page of the interface. Keyed by id, so the
// compiler checks each id in ids.ts has exactly one feature.
import { feature as adguardhome } from './adguardhome/feature';
import { feature as adminPassword } from './admin-password/feature';
import { feature as backupReset } from './backup-reset/feature';
import { feature as banip } from './banip/feature';
import { feature as clients } from './clients/feature';
import { feature as dashboard } from './dashboard/feature';
import { feature as dataStatistics } from './data-statistics/feature';
import { feature as dnsfilter } from './dnsfilter/feature';
import { feature as ddns } from './ddns/feature';
import { feature as deviceControl } from './device-control/feature';
import { feature as diagnostics } from './diagnostics/feature';
import { feature as dns } from './dns/feature';
import { feature as firewall } from './firewall/feature';
import { groups as groupDefs } from './groups';
import { feature as https } from './https/feature';
import type { FeatureId } from './ids';
import { feature as interfaces } from './interfaces/feature';
import { feature as internet } from './internet/feature';
import { feature as ipv6 } from './ipv6/feature';
import { feature as language } from './language/feature';
import { feature as lan } from './lan/feature';
import { feature as logs } from './logs/feature';
import { feature as mesh } from './mesh/feature';
import { feature as multiWan } from './multi-wan/feature';
import { feature as mode } from './mode/feature';
import { feature as networkQuality } from './network-quality/feature';
import { feature as packages } from './packages/feature';
import { feature as radarScan } from './radar-scan/feature';
import { feature as portForwards } from './port-forwards/feature';
import { feature as processes } from './processes/feature';
import { feature as remoteAccess } from './remote-access/feature';
import { feature as tailscale } from './tailscale/feature';
import { feature as schedules } from './schedules/feature';
import { feature as priorities } from './priorities/feature';
import { feature as sqm } from './sqm/feature';
import { feature as staticRoutes } from './static-routes/feature';
import { feature as startup } from './startup/feature';
import { feature as storage } from './storage/feature';
import { feature as systemOverview } from './system-overview/feature';
import { feature as testBench } from './test-bench/feature';
import { feature as themes } from './themes/feature';
import { feature as time } from './time/feature';
import { feature as tuning } from './tuning/feature';
import { hasText, type Key, searchWords, tx } from '@/i18n';
import type { RouterMode } from '@/lib/router-mode';
import type { Band, Feature, FeatureDef, Group } from './types';
import { feature as upgrade } from './upgrade/feature';
import { feature as upnp } from './upnp/feature';
import { feature as subnets } from './vlans/feature';
import { feature as vpnClient } from './vpn-client/feature';
import { feature as wifiDriver } from './wifi-driver/feature';
import { feature as wifiGuest } from './wifi-guest/feature';
import { feature as wifiRoaming } from './wifi-roaming/feature';
import { feature as wifiScan } from './wifi-scan/feature';
import { feature as wifi } from './wifi/feature';

const defs: { readonly [K in FeatureId]: FeatureDef & { id: K } } = {
  dashboard,
  internet,
  dns,
  ddns,
  mode,
  'multi-wan': multiWan,
  interfaces,
  'static-routes': staticRoutes,
  storage,
  diagnostics,
  wifi,
  'wifi-guest': wifiGuest,
  'wifi-roaming': wifiRoaming,
  mesh,
  'wifi-scan': wifiScan,
  'radar-scan': radarScan,
  clients,
  'device-control': deviceControl,
  lan,
  subnets,
  ipv6,
  'remote-access': remoteAccess,
  'vpn-client': vpnClient,
  tailscale,
  'network-quality': networkQuality,
  'test-bench': testBench,
  'data-statistics': dataStatistics,
  sqm,
  priorities,
  tuning,
  'wifi-driver': wifiDriver,
  firewall,
  'port-forwards': portForwards,
  dnsfilter,
  adguardhome,
  banip,
  upnp,
  'system-overview': systemOverview,
  'admin-password': adminPassword,
  https,
  upgrade,
  packages,
  time,
  schedules,
  startup,
  processes,
  logs,
  'backup-reset': backupReset,
  themes,
  language,
};

/** A page with its texts (menu.json's page.<id>.*), read in the language shown each time they're asked for. */
function withTexts(def: FeatureDef): Feature {
  const id = def.id;
  return {
    ...def,
    get title() {
      return tx('menu', `page.${id}.title`);
    },
    get description() {
      return tx('menu', `page.${id}.description`);
    },
    // its other words, and its title in English where English isn't shown
    get keywords() {
      const other = hasText('menu', `page.${id}.keywords`) ? searchWords('menu', `page.${id}.keywords` as MenuKey) : '';
      return `${other} ${searchWords('menu', `page.${id}.title`)}`;
    },
  };
}

const byId = Object.fromEntries(Object.entries(defs).map(([id, def]) => [id, withTexts(def)])) as Readonly<
  Record<FeatureId, Feature>
>;

export function featureById(id: FeatureId): Feature {
  return byId[id];
}

const all: readonly Feature[] = Object.values(byId);

/** Top-level entries, in menu order. */
const listed = all.filter((f) => f.inMenu !== false);

export const topLevel: readonly Feature[] = listed.filter((f) => f.group === undefined).sort((a, b) => a.order - b.order);

type MenuKey = Key<'menu'>;

/** A group with its pages; its title still read when asked for (a spread would copy it once, in English). */
function withPages(g: Group, features: readonly Feature[]): Group & { features: readonly Feature[] } {
  return {
    id: g.id,
    icon: g.icon,
    order: g.order,
    band: g.band,
    features,
    get title() {
      return g.title;
    },
  };
}

/** The menu's groups, with their titles in the language shown. */
export const groups: readonly Group[] = groupDefs.map((g) => ({
  ...g,
  get title() {
    return tx('menu', `group.${g.id}`);
  },
}));

/** Groups that have pages, each with its pages in menu order. */
export const menuGroups: readonly (Group & { features: readonly Feature[] })[] = groups
  .map((g) =>
    withPages(
      g,
      listed.filter((f) => f.group === g.id).sort((a, b) => a.order - b.order),
    ),
  )
  .filter((g) => g.features.length > 0)
  .sort((a, b) => a.order - b.order);

export type MenuGroup = (typeof menuGroups)[number];
export type MenuEntry = { kind: 'page'; feature: Feature } | { kind: 'group'; group: MenuGroup };

/** The whole menu: top-level pages and groups, by their shared order. */
export const menu: readonly MenuEntry[] = [
  ...topLevel.map((feature): MenuEntry & { order: number } => ({ kind: 'page', feature, order: feature.order })),
  ...menuGroups.map((group): MenuEntry & { order: number } => ({ kind: 'group', group, order: group.order })),
].sort((a, b) => a.order - b.order);

/** The menu in access point mode: without the pages only a router needs, and any group left empty. */
const accessPointMenu: readonly MenuEntry[] = menu.flatMap((entry): MenuEntry[] => {
  if (entry.kind === 'page') return entry.feature.routerOnly === true ? [] : [entry];
  const features = entry.group.features.filter((f) => f.routerOnly !== true);
  return features.length === 0 ? [] : [{ kind: 'group', group: withPages(entry.group, features) }];
});

export function menuFor(routerMode: RouterMode | undefined): readonly MenuEntry[] {
  return routerMode === 'ap' ? accessPointMenu : menu;
}

/** A menu entry's band; top-level pages (Home, Internet) are everyday ones. */
export function bandOf(entry: MenuEntry): Band {
  return entry.kind === 'group' ? entry.group.band : 'everyday';
}

/** The menu split into its bands, in order, empty bands left out. */
export function menuBands(entries: readonly MenuEntry[]): readonly { band: Band; entries: readonly MenuEntry[] }[] {
  const order: readonly Band[] = ['everyday', 'setup', 'router'];
  return order.map((band) => ({ band, entries: entries.filter((e) => bandOf(e) === band) })).filter((b) => b.entries.length > 0);
}

/** The group a page is in, if any. */
export function groupOf(feature: Feature): Group | undefined {
  return groups.find((g) => g.id === feature.group);
}
