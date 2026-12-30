import { keepsApart, namesLeadingTo, subnetPasswordRemoval } from '../ppsk/model';
import { tx } from '@/i18n/core';
// A subnet's settings as the pages edit them, and the UCI sections that make
// it: an interface on a bridge of its own, a DHCP pool, a firewall zone with
// forwardings for what it may reach and rules for what of the router it may
// use, access points when it has Wi-Fi (one name everywhere or one per band),
// a speed limit (an SQM queue on its bridge) and its label. One model for
// every subnet: the guest networks (guest, guest2, guest3: Guest Wi-Fi's,
// on Home and in Device control) and the others (net1…net8). Its VLAN ID and
// ports are the switch side's (bridge.ts). A new subnet starts from what
// it's for (guests, smart home, cameras, work); after that, everything is a
// setting. Plain functions, so the tests check them.
import { z } from 'zod';
import { type Owned, sectionChanges, type Wanted } from '@/lib/api/owned';
import { ifaceAddress, intToIp, ipToInt, netmaskOf, overlaps } from '@/lib/api/network';
import { bool, type Change, list, type Section, str } from '@/lib/api/uci';
import { addressListError, ipv4Error, isIpv4, isPrivateIpv4, leadingZerosError } from '@/lib/schemas';
import { addIntercept, interceptSection } from '../dns/intercept';
import { controlsOf } from '../device-control/limits-model';
import { networkTarget } from '../dnsfilter/who';
import { NETWORK_LISTS, TAILSCALE } from '../tailscale/sections';
import { defaultExtraLabel, EXTRA_IDS, type ExtraId, extraBridge, extraFirewallSections } from '../networks';
import { speedErrorText, speedOk } from '../speed-limit';
import { isGuestNetwork } from '../wifi-guest/guest';
import { bandLabel, type Creds, credsOf, generateKey, type JoinCode, type Radio } from '../wifi-guest/model';
import { NET_STANDARDS, standardBlocked, standardOf, withStandard } from '../wifi/net-standard';
import { keyError } from '../wifi/security';
import {
  discoveryWanted,
  linkName,
  mainLinks,
  readDiscovery,
  SERVICE_FILTERS,
  serviceListError,
  switchWanted,
} from './discovery';
import { VNET_META_TYPE } from './ids';

/** What a network is for decides what it starts with. */
export type Kind = 'visitors' | 'devices' | 'cameras' | 'work' | 'custom';
export const KINDS = ['visitors', 'devices', 'cameras', 'work', 'custom'] as const;

/** A guest network's label section's type (milkflint.guest): Guest Wi-Fi's own, kept for what reads it. */
export const GUEST_META_TYPE = 'guest_network';

/** The type of the section with a subnet's label, what it's for and its VLAN ID (milkflint.<id>). */
export function metaType(id: ExtraId): string {
  return isGuestNetwork(id) ? GUEST_META_TYPE : VNET_META_TYPE;
}

/** How far out it may go: the internet, the internet but not the modem's network, or neither. */
export type Internet = 'full' | 'no-upstream' | 'none';

/** The addresses "the network on the internet side" can have: a modem's page, the upstream router's. */
export const UPSTREAM_RANGES = ['10.0.0.0/8', '172.16.0.0/12', '192.168.0.0/16', '169.254.0.0/16'] as const;

export const credsFields = z.object({ ssid: z.string(), encryption: z.string(), cipher: z.string(), key: z.string() });

const wifiFields = z.object({
  enabled: z.boolean(),
  /** radio -> it broadcasts there */
  bands: z.record(z.string(), z.boolean()),
  /** One name, security and password on every band (`creds`), or each band its own (`own`). */
  same: z.boolean(),
  creds: credsFields,
  /** radio -> that band's own, while `same` is off */
  own: z.record(z.string(), credsFields),
  /** Wi-Fi devices on it can't reach each other (wired ones still can, through a switch). */
  isolate: z.boolean(),
  /** Its name is left out of what devices list (`hidden`): they join by typing it, or with the QR code. */
  hidden: z.boolean(),
  /** The newest Wi-Fi standard it shows (net-standard.ts): older devices that balk at Wi-Fi 6 join a Wi-Fi 4 one. */
  standard: z.enum(NET_STANDARDS),
});

export const vnetFields = z.object({
  id: z.enum(EXTRA_IDS),
  label: z.string(),
  kind: z.enum(KINDS),
  /** The router's address on it. */
  ipaddr: z.string(),
  /** Its size as a prefix length: '24' (254 devices) or '16'; one set in LuCI is kept. */
  prefix: z.string(),
  /** The router hands out addresses (DHCP). */
  dhcp: z.boolean(),
  /** The first and last address it hands out. */
  dhcpFrom: z.string(),
  dhcpTo: z.string(),
  leasetime: z.string(),
  /** Up to two DNS servers its devices are told to use; '' is the router. */
  dns: z.string(),
  internet: z.enum(['full', 'no-upstream', 'none']),
  /** Its devices may start connections to the home network. */
  toLan: z.boolean(),
  /** Home-network devices may start connections to it (to a camera's page, say). */
  fromLan: z.boolean(),
  /** Its devices may open the router's own pages and SSH; otherwise only DNS and DHCP. */
  router: z.boolean(),
  /** The other guest and VLAN networks it may start connections to. */
  others: z.array(z.string()),
  /** Its devices get IPv6 addresses too. */
  ipv6: z.boolean(),
  wifi: wifiFields,
  /** The speed limit for all its devices together, Mbit/s; '' is none that way. */
  downMbit: z.string(),
  upMbit: z.string(),
  /** Discovery between it and the main network (discovery.ts). */
  mdns: z.boolean(),
  mdnsServices: z.enum(SERVICE_FILTERS),
  /** The service types that cross, as typed, when `mdnsServices` is custom. */
  mdnsCustom: z.string(),
});

export type VnetForm = z.infer<typeof vnetFields>;
export type WifiForm = VnetForm['wifi'];

/** What the firewall lets a network do, read back from it (the Firewall page or LuCI may have changed it). */
export interface Access {
  internet: Internet;
  toLan: boolean;
  fromLan: boolean;
  router: boolean;
  others: ExtraId[];
}

/** A VLAN network's parts as they are on the router; all missing for one being added. */
export interface VnetData {
  id: ExtraId;
  iface: Section | undefined;
  device: Section | undefined;
  dhcp: Section | undefined;
  zone: Section | undefined;
  /** forwardings, rules and redirects to or from its zone, whoever made them */
  firewall: Section[];
  /** radio -> its access point */
  aps: Record<string, Section>;
  meta: Section | undefined;
  /** the sections of its discovery pairs with the main network */
  links: string[];
  /** its interface isn't a plain static address (set in LuCI): left as it is */
  addressFixed: boolean;
  /** its address is written "192.168.30.1/24" (the page's way); else with a netmask, kept so */
  cidr: boolean;
  /** its interface is on a device of LuCI's other than its own bridge (br-lan.3, a port): left there, no bridge made */
  deviceFixed: boolean;
  /**
   * its firewall zone has another name than the network's (renamed in LuCI, which renames it in every forwarding
   * and rule too): its zone, forwardings and rules are left as they are, and `zone` and `firewall` are those
   */
  zoneFixed: boolean;
  /** its speed limit's SQM queue; null while it has none; undefined when it can't have one: no SQM installed, or on LuCI's device (no bridge of its own to put the queue on) */
  shaper: Section | null | undefined;
  form: VnetForm;
}

/** What the networks' settings need from the rest of the router. */
export interface VnetContext {
  radios: Radio[];
  /** The zone it goes out to the internet through, and the home network's. */
  wanZone: string;
  lanZone: string;
  /** The extra networks with a zone, for "others". */
  zones: ExtraId[];
  /** The main Wi-Fi's name, for new networks' names. */
  mainSsid: string | undefined;
  /** Copied onto new access points (MilkFlint sets 1). */
  dtim: string | undefined;
  /** The DNS page catches devices that use their own DNS: each network gets its redirect too. */
  dnsIntercept: boolean;
  /**
   * The firewall's defaults forward everything (forward ACCEPT): fw4 then passes traffic between
   * zones with no forwarding, so a network's limits (no internet, kept from the LAN) can't hold.
   */
  forwardAll: boolean;
  /** SQM is installed: a subnet can have a speed limit, a queue on its bridge. */
  sqm: boolean;
}

export const kinds: Record<
  Kind,
  {
    label: string;
    title: string;
    text: string;
    /** its VLAN ID's first choice */
    vid: number;
    wifi: { on: boolean; suffix: string; encryption: string; only2g: boolean; isolate: boolean };
    access: Omit<Access, 'others'>;
    leasetime: string;
  }
> = {
  // visitors' phones and laptops: the internet only, kept from your devices and from each other; addresses come and go
  visitors: {
    get label(): string {
      return tx('vlans', 'vnet.guests');
    },
    get title(): string {
      return tx('vlans', 'vnet.guests');
    },
    get text(): string {
      return tx('vlans', 'vnet.visitorsPhonesAndLaptopsTheInternetOnly');
    },
    vid: 9,
    wifi: { on: true, suffix: 'Guest', encryption: 'sae-mixed', only2g: false, isolate: true },
    access: { internet: 'full', toLan: false, fromLan: false, router: false },
    leasetime: '1h',
  },
  // plugs, bulbs, hubs: the internet, and the home network may reach them (their pages and apps); speakers and
  // TVs found there by casting need discovery between subnets (mDNS), turned on per subnet
  devices: {
    get label(): string {
      return tx('vlans', 'vnet.smartHome');
    },
    get title(): string {
      return tx('vlans', 'vnet.smartHome');
    },
    get text(): string {
      return tx('vlans', 'vnet.plugsBulbsSensorsAndHubsTheInternet');
    },
    vid: 20,
    wifi: { on: true, suffix: 'IoT', encryption: 'psk2', only2g: true, isolate: false },
    access: { internet: 'full', toLan: false, fromLan: true, router: false },
    leasetime: '12h',
  },
  // cameras and recorders: no internet, so they can't send anything out; your devices watch them
  cameras: {
    get label(): string {
      return tx('vlans', 'vnet.cameras');
    },
    get title(): string {
      return tx('vlans', 'vnet.cameras');
    },
    get text(): string {
      return tx('vlans', 'vnet.securityCamerasAndRecordersNoInternetAt');
    },
    vid: 30,
    wifi: { on: false, suffix: 'Cameras', encryption: 'psk2', only2g: true, isolate: false },
    access: { internet: 'none', toLan: false, fromLan: true, router: false },
    leasetime: '12h',
  },
  // a work laptop: the internet only, kept from the household and from each other
  work: {
    get label(): string {
      return tx('vlans', 'vnet.work');
    },
    get title(): string {
      return tx('vlans', 'vnet.workOrStudy');
    },
    get text(): string {
      return tx('vlans', 'vnet.aWorkLaptopOrALodgerThe');
    },
    vid: 40,
    wifi: { on: true, suffix: 'Work', encryption: 'sae-mixed', only2g: false, isolate: true },
    access: { internet: 'full', toLan: false, fromLan: false, router: false },
    leasetime: '12h',
  },
  custom: {
    get label(): string {
      return tx('vlans', 'portSheet.network');
    },
    get title(): string {
      return tx('vlans', 'vnet.somethingElse');
    },
    get text(): string {
      return tx('vlans', 'vnet.theInternetOnlyToStartWithSet');
    },
    vid: 50,
    wifi: { on: false, suffix: 'VLAN', encryption: 'sae-mixed', only2g: false, isolate: false },
    access: { internet: 'full', toLan: false, fromLan: false, router: false },
    leasetime: '12h',
  },
};

/** How long a device keeps its address before it asks again. */
export const LEASE_TIMES = [
  {
    value: '1h',
    get label(): string {
      return tx('vlans', 'vnet.1Hour');
    },
  },
  {
    value: '4h',
    get label(): string {
      return tx('vlans', 'vnet.4Hours');
    },
  },
  {
    value: '12h',
    get label(): string {
      return tx('vlans', 'vnet.12Hours');
    },
  },
  {
    value: '1d',
    get label(): string {
      return tx('vlans', 'vnet.1Day');
    },
  },
  {
    value: '7d',
    get label(): string {
      return tx('vlans', 'vnet.1Week');
    },
  },
] as const;

/** The network's size: one of these two. */
export const PREFIXES = [
  {
    value: '24',
    get label() {
      return tx('vlans', 'vnet.size', { prefix: 24, count: 254, mask: '255.255.255.0' });
    },
  },
  {
    value: '16',
    get label() {
      return tx('vlans', 'vnet.size', { prefix: 16, count: 65534, mask: '255.255.0.0' });
    },
  },
] as const;

export interface Range {
  ip: number;
  prefix: number;
}

/** The network's first address and its size. */
function block(ip: number, prefix: number): { base: number; size: number } {
  const size = 2 ** (32 - prefix);
  return { base: Math.floor(ip / size) * size, size };
}

/** OpenWrt's pool (start, limit: offsets in the network) as the first and last address. */
export function poolRange(ipaddr: string, prefix: string, start: string, limit: string): { from: string; to: string } {
  const ip = ipToInt(ipaddr);
  if (ip === undefined) return { from: '', to: '' };
  const { base } = block(ip, Number(prefix));
  const s = Number(start);
  const l = Number(limit);
  return { from: intToIp(base + s), to: intToIp(base + s + l - 1) };
}

/** The pool as OpenWrt has it, from its first and last address. */
export function poolOptions(f: Pick<VnetForm, 'ipaddr' | 'prefix' | 'dhcpFrom' | 'dhcpTo'>): { start: string; limit: string } {
  const ip = ipToInt(f.ipaddr);
  const from = ipToInt(f.dhcpFrom);
  const to = ipToInt(f.dhcpTo);
  if (ip === undefined || from === undefined || to === undefined) return { start: '100', limit: '150' };
  const { base } = block(ip, Number(f.prefix));
  return { start: String(from - base), limit: String(to - from + 1) };
}

/** A new network's pool: .100 to .249 of a /24, the same offsets in a /16. */
export function defaultPool(ipaddr: string, prefix: string): { from: string; to: string } {
  return poolRange(ipaddr, prefix, '100', '150');
}

/**
 * The form with the router's address or the network's size changed, its DHCP
 * pool moved along: the same place in the new network (.100 to .249 stays
 * .100 to .249), or the default pool when it doesn't fit there. While the
 * address isn't one yet, the pool waits.
 */
export function withAddress(f: VnetForm, next: { ipaddr?: string; prefix?: string }): VnetForm {
  const ipaddr = next.ipaddr ?? f.ipaddr;
  const prefix = next.prefix ?? f.prefix;
  const ip = ipToInt(ipaddr);
  const from = ipToInt(f.dhcpFrom);
  const to = ipToInt(f.dhcpTo);
  if (ip === undefined || from === undefined || to === undefined) return { ...f, ipaddr, prefix };
  const was = block(from, Number(f.prefix)).base;
  const { base, size } = block(ip, Number(prefix));
  const start = from - was;
  const end = to - was;
  if (start < 1 || end < start || end >= size - 1) {
    const pool = defaultPool(ipaddr, prefix);
    return { ...f, ipaddr, prefix, dhcpFrom: pool.from, dhcpTo: pool.to };
  }
  return { ...f, ipaddr, prefix, dhcpFrom: intToIp(base + start), dhcpTo: intToIp(base + end) };
}

function dnsServers(s: Section | undefined): string {
  for (const o of list(s, 'dhcp_option')) {
    const m = /^(?:6|option:dns-server),(.*)$/.exec(o);
    if (m !== null)
      return (m[1] ?? '')
        .split(',')
        .filter((x) => x !== '')
        .join(', ');
  }
  return '';
}

/** The DNS servers as typed: up to two addresses, by commas or spaces. */
export function dnsList(text: string): string[] {
  return text.split(/[\s,]+/).filter((x) => x !== '');
}

/** What a network may reach, from the firewall as it is. `id` is its zone's name. */
export function accessOf(
  id: string,
  firewall: readonly Section[],
  ctx: Pick<VnetContext, 'wanZone' | 'lanZone' | 'zones'>,
): Access {
  const zone = firewall.find((s) => s['.type'] === 'zone' && str(s, 'name') === id);
  const defaults = firewall.find((s) => s['.type'] === 'defaults');
  const on = (s: Section): boolean => bool(s, 'enabled', true);
  // the forwardings set up, not the defaults: with defaults that forward everything (ctx.forwardAll, which the
  // sheet warns about) every switch would read on, and a save would write forwardings that outlast the defaults
  const reaches = (from: string, to: string): boolean =>
    firewall.some((s) => s['.type'] === 'forwarding' && on(s) && str(s, 'src') === from && str(s, 'dest') === to);
  const upstreamBlocked = firewall.some(
    (s) => s['.name'] === `${id}_upstream` && s['.type'] === 'rule' && on(s) && str(s, 'src') === id,
  );
  const internet: Internet = !reaches(id, ctx.wanZone) ? 'none' : upstreamBlocked ? 'no-upstream' : 'full';
  return {
    internet,
    toLan: reaches(id, ctx.lanZone),
    fromLan: reaches(ctx.lanZone, id),
    router: (str(zone, 'input') ?? str(defaults, 'input') ?? 'REJECT').toUpperCase() === 'ACCEPT',
    others: ctx.zones.filter((o) => o !== id && reaches(id, o)),
  };
}

function sameCreds(a: Creds, b: Creds): boolean {
  return (
    a.ssid === b.ssid && a.encryption === b.encryption && a.cipher === b.cipher && (a.encryption === 'none' || a.key === b.key)
  );
}

/** A subnet's settings and parts as loaded; undefined for one not set up. */
export function readVnet(
  id: ExtraId,
  c: {
    network: readonly Section[];
    dhcp: readonly Section[];
    firewall: readonly Section[];
    wireless: readonly Section[];
    milkflint: readonly Section[];
    /** undefined: SQM isn't installed */
    sqm?: readonly Section[] | undefined;
  },
  ctx: VnetContext,
): VnetData | undefined {
  const guest = isGuestNetwork(id);
  const bridge = extraBridge(id);
  const meta = c.milkflint.find((s) => s['.type'] === metaType(id) && s['.name'] === id);
  const iface = c.network.find((s) => s['.type'] === 'interface' && s['.name'] === id);
  const device = c.network.find((s) => s['.type'] === 'device' && str(s, 'name') === bridge);
  const pool = c.dhcp.find((s) => s['.type'] === 'dhcp' && str(s, 'interface') === id);
  // its zone: named as the network, or (renamed in LuCI) the one the network is in
  const isZone = (s: Section): boolean => s['.type'] === 'zone';
  const zone =
    c.firewall.find((s) => isZone(s) && str(s, 'name') === id) ??
    c.firewall.find((s) => isZone(s) && list(s, 'network').includes(id));
  const zoneName = str(zone, 'name') ?? id;
  const touches = (s: Section): boolean =>
    ['forwarding', 'rule', 'redirect', 'nat'].includes(s['.type']) && (str(s, 'src') === zoneName || str(s, 'dest') === zoneName);
  const isAp = (s: Section): boolean =>
    s['.type'] === 'wifi-iface' && (str(s, 'mode') ?? 'ap') === 'ap' && list(s, 'network').includes(id);
  const aps: Record<string, Section> = {};
  for (const s of c.wireless.filter(isAp)) {
    const radio = str(s, 'device');
    if (radio !== undefined && !(radio in aps)) aps[radio] = s;
  }
  // a guest network is any of its parts (Guest Wi-Fi made some without a label section); another subnet
  // only one this page made (its label section): one LuCI made under that name isn't its to change
  const none = iface === undefined && device === undefined && pool === undefined && zone === undefined;
  if (guest ? none && Object.keys(aps).length === 0 : meta === undefined) return undefined;
  const address = ifaceAddress(list(iface, 'ipaddr')[0], str(iface, 'netmask'));
  const ip = address?.ip ?? '';
  const prefix = String(address?.prefix ?? 24);
  const addressFixed = iface !== undefined && (str(iface, 'proto') !== 'static' || list(iface, 'ipaddr').length > 1);
  const ifaceDevice = str(iface, 'device');
  const deviceFixed = ifaceDevice !== undefined && ifaceDevice !== bridge;
  const kind = KINDS.find((k) => k === str(meta, 'kind')) ?? (guest ? 'visitors' : 'custom');
  const range = poolRange(ip, prefix, str(pool, 'start') ?? '100', str(pool, 'limit') ?? '150');
  const access = accessOf(zoneName, c.firewall, ctx);
  const first = Object.values(aps)[0];
  const enabled = Object.values(aps).some((s) => !bool(s, 'disabled'));
  const fresh = newWifi(kinds[kind], ctx, []);
  const creds = credsOf(first, fresh.creds);
  // a band with no access point yet starts from the others' settings
  const own = Object.fromEntries(ctx.radios.map((r) => [r.name, credsOf(aps[r.name], creds)]));
  // its speed limit: on its bridge the egress is what its devices download, the ingress what they upload
  const shaper =
    c.sqm === undefined || deviceFixed
      ? undefined
      : (c.sqm.find((s) => s['.type'] === 'queue' && str(s, 'interface') === bridge) ?? null);
  const limited = shaper !== undefined && shaper !== null && bool(shaper, 'enabled');
  const mbit = (option: string): string => {
    const kbit = Number(str(shaper ?? undefined, option) ?? '0');
    return limited && kbit > 0 ? String(kbit / 1000) : '';
  };
  const links = mainLinks(readDiscovery(c.milkflint).links, id);
  const [link] = links;
  return {
    id,
    iface,
    device,
    dhcp: pool,
    zone,
    firewall: c.firewall.filter(touches),
    aps,
    meta,
    links: links.map((l) => l.section),
    addressFixed,
    cidr: address?.cidr ?? true,
    deviceFixed,
    zoneFixed: zoneName !== id,
    shaper,
    form: {
      id,
      label: str(meta, 'label') ?? defaultExtraLabel(id),
      kind,
      ipaddr: ip,
      prefix,
      dhcp: pool !== undefined && !bool(pool, 'ignore'),
      dhcpFrom: range.from,
      dhcpTo: range.to,
      // a pool without one has OpenWrt's 12h; none yet, its kind's
      leasetime: pool === undefined ? kinds[kind].leasetime : (str(pool, 'leasetime') ?? '12h'),
      dns: dnsServers(pool),
      ...access,
      ipv6: str(iface, 'ip6assign') !== undefined,
      wifi: {
        enabled,
        // no access point yet: the bands its kind starts with, for when Wi-Fi is turned on
        bands:
          first === undefined
            ? fresh.bands
            : Object.fromEntries(
                ctx.radios.map((r) => [r.name, aps[r.name] !== undefined && (!enabled || !bool(aps[r.name], 'disabled'))]),
              ),
        same: Object.values(aps).every((ap) => sameCreds(credsOf(ap, creds), creds)),
        creds,
        own,
        // its own Wi-Fi off, but reached by extra passwords: as those keep them, not as its access points last did
        isolate:
          !enabled && namesLeadingTo(c.wireless, id).length > 0
            ? keepsApart(c.wireless, id)
            : first === undefined
              ? fresh.isolate
              : bool(first, 'isolate'),
        hidden: first !== undefined && bool(first, 'hidden'),
        standard: first === undefined ? fresh.standard : standardOf(list(first, 'hostapd_bss_options')),
      },
      downMbit: mbit('upload'),
      upMbit: mbit('download'),
      mdns: link !== undefined,
      mdnsServices: link?.services ?? 'common',
      mdnsCustom: link?.custom.join(' ') ?? '',
    },
  };
}

function newWifi(k: (typeof kinds)[Kind], ctx: Pick<VnetContext, 'radios' | 'mainSsid'>, taken: readonly string[]): WifiForm {
  const base =
    ctx.mainSsid === undefined || new TextEncoder().encode(`${ctx.mainSsid}-${k.wifi.suffix}`).length > 30
      ? k.wifi.suffix
      : `${ctx.mainSsid}-${k.wifi.suffix}`;
  let ssid = base;
  for (let n = 2; taken.includes(ssid); n++) ssid = `${base}${String(n)}`;
  const on = ctx.radios.filter((r) => r.on);
  const twoG = on.filter((r) => r.band === '2g');
  const chosen = k.wifi.only2g && twoG.length > 0 ? twoG : on.length > 0 ? on : ctx.radios;
  const creds = { ssid, encryption: k.wifi.encryption, cipher: '', key: generateKey() };
  return {
    enabled: k.wifi.on,
    bands: Object.fromEntries(ctx.radios.map((r) => [r.name, chosen.includes(r)])),
    same: true,
    creds,
    own: Object.fromEntries(ctx.radios.map((r) => [r.name, { ...creds }])),
    isolate: k.wifi.isolate,
    hidden: false,
    standard: 'ax',
  };
}

/** A new network's settings, by what it's for. `ipaddr` comes from freeAddress; `taken` are names in use. */
export function newVnet(
  id: ExtraId,
  kind: Kind,
  ipaddr: string,
  ctx: Pick<VnetContext, 'radios' | 'mainSsid'>,
  taken: { labels: readonly string[]; ssids: readonly string[] },
): VnetForm {
  const k = kinds[kind];
  let label = k.label;
  for (let n = 2; taken.labels.includes(label); n++) label = `${k.label} ${String(n)}`;
  const pool = defaultPool(ipaddr, '24');
  return {
    id,
    label,
    kind,
    ipaddr,
    prefix: '24',
    dhcp: true,
    dhcpFrom: pool.from,
    dhcpTo: pool.to,
    leasetime: k.leasetime,
    dns: '',
    ...k.access,
    others: [],
    ipv6: false,
    wifi: newWifi(k, ctx, taken.ssids),
    downMbit: '',
    upMbit: '',
    mdns: false,
    mdnsServices: 'common',
    mdnsCustom: '',
  };
}

/** The parts of a network not set up yet. */
export function blankVnet(form: VnetForm): VnetData {
  return {
    id: form.id,
    iface: undefined,
    device: undefined,
    dhcp: undefined,
    zone: undefined,
    firewall: [],
    aps: {},
    meta: undefined,
    links: [],
    addressFixed: false,
    cidr: true,
    deviceFixed: false,
    zoneFixed: false,
    shaper: undefined,
    form,
  };
}

/** The address for a new network: 192.168.<VLAN ID>.1 when that's free (VLAN 20 is 192.168.20.1), else the next free one. */
export function freeAddress(vid: number, used: readonly Range[]): string {
  const free = (ip: number): boolean => !used.some((u) => overlaps(ip, 24, u.ip, u.prefix));
  const candidates = [
    ...(vid >= 2 && vid <= 254 ? [vid] : []),
    ...Array.from({ length: 200 }, (_, i) => 20 + i).filter((n) => n !== vid && n <= 254),
  ];
  for (const third of candidates) {
    const ip = ipToInt(`192.168.${String(third)}.1`);
    if (ip !== undefined && free(ip)) return `192.168.${String(third)}.1`;
  }
  return '10.20.0.1';
}

/** Everything a network's settings check, by field name (`ipaddr`, `wifi.creds.ssid`…), against the rest as they'll be. */
export function vnetErrors(
  f: VnetForm,
  net: Pick<VnetData, 'addressFixed'>,
  used: readonly (Range & { name: string })[],
  /** as on the router: a part unchanged from it isn't checked (LuCI may allow what these pages don't offer) */
  saved?: VnetForm,
  /** the radios, for what each band lets join */
  radios: readonly Radio[] = [],
): Record<string, string> {
  const e: Record<string, string> = {};
  const changed = (...keys: (keyof VnetForm)[]): boolean =>
    saved === undefined || keys.some((k) => JSON.stringify(f[k]) !== JSON.stringify(saved[k]));
  const wifiChanged = (radio: string | undefined): boolean => {
    if (saved === undefined) return true;
    const a = f.wifi;
    const b = saved.wifi;
    if (a.enabled !== b.enabled || a.same !== b.same) return true;
    const c = (w: typeof a): Creds => (radio === undefined ? w.creds : (w.own[radio] ?? w.creds));
    return JSON.stringify(c(a)) !== JSON.stringify(c(b));
  };
  if (new TextEncoder().encode(f.label).length > 32) e['label'] = tx('vlans', 'model.useUpTo32Characters');
  if (f.label.trim() === '') e['label'] = tx('vlans', 'vnet.giveItANameEGCameras');
  const ip = ipToInt(f.ipaddr);
  const prefix = Number(f.prefix);
  // leading zeros are checked as saved too (LuCI takes them): netifd and dnsmasq won't use them
  const zeros = (v: string): boolean => leadingZerosError(v) !== undefined;
  if (!net.addressFixed && (changed('ipaddr', 'prefix') || zeros(f.ipaddr))) {
    const ipError = ipv4Error(f.ipaddr, tx('vlans', 'vnet.enterAnIPv4AddressEG192'));
    if (ipError !== undefined) e['ipaddr'] = ipError;
    else if (ip !== undefined && !isPrivateIpv4(ip)) e['ipaddr'] = tx('vlans', 'vnet.useAPrivateAddress10X172');
    else if (ip !== undefined) {
      const { base, size } = block(ip, prefix);
      const clash = used.find((u) => overlaps(ip, prefix, u.ip, u.prefix));
      if (ip === base || ip === base + size - 1) e['ipaddr'] = tx('vlans', 'vnet.thatsTheNetworksOwnAddressNotOne');
      else if (clash !== undefined) e['ipaddr'] = tx('vlans', 'vnet.usesThatRangePickAnother', { name: clash.name });
    }
  }
  if (f.dhcp && ip !== undefined && !Number.isNaN(prefix) && changed('dhcp', 'dhcpFrom', 'dhcpTo', 'ipaddr', 'prefix')) {
    const { base, size } = block(ip, prefix);
    const from = ipToInt(f.dhcpFrom);
    const to = ipToInt(f.dhcpTo);
    const inside = (x: number): boolean => x > base && x < base + size - 1;
    const fromZeros = leadingZerosError(f.dhcpFrom);
    const toZeros = leadingZerosError(f.dhcpTo);
    if (fromZeros !== undefined) e['dhcpFrom'] = fromZeros;
    else if (from === undefined || !inside(from))
      e['dhcpFrom'] = tx('vlans', 'vnet.anAddressInsideTheNetworkEG', { value: intToIp(base + 100) });
    else if (toZeros !== undefined) e['dhcpTo'] = toZeros;
    else if (to === undefined || !inside(to))
      e['dhcpTo'] = tx('vlans', 'vnet.anAddressInsideTheNetworkEG', { value: intToIp(base + Math.min(249, size - 2)) });
    else if (to < from) e['dhcpTo'] = tx('vlans', 'vnet.theLastAddressComesAfterTheFirst');
  }
  const dns = dnsList(f.dns);
  const dnsError = addressListError(dns, isIpv4, tx('vlans', 'vnet.iPv4AddressesEG999'));
  if (!changed('dns') && !dns.some(zeros)) {
    // as LuCI set it
  } else if (dns.length > 2) e['dns'] = tx('vlans', 'vnet.upToTwoServers');
  else if (dnsError !== undefined) e['dns'] = dnsError;
  if (f.wifi.enabled) {
    const check = (c: Creds, at: string): void => {
      const bytes = new TextEncoder().encode(c.ssid).length;
      if (bytes < 1 || bytes > 32) e[`${at}.ssid`] = tx('vlans', 'vnet.use1To32Characters');
      const bad = keyError(c.encryption, c.key);
      if (bad !== undefined) e[`${at}.key`] = bad;
    };
    if (f.wifi.same) {
      if (wifiChanged(undefined)) check(f.wifi.creds, 'wifi.creds');
    } else
      for (const [radio, on] of Object.entries(f.wifi.bands))
        if (on && wifiChanged(radio)) check(f.wifi.own[radio] ?? f.wifi.creds, `wifi.own.${radio}`);
    if (!Object.values(f.wifi.bands).some(Boolean)) e['wifi.bands'] = tx('vlans', 'vnet.pickAtLeastOneBand');
    // a band that newly gets it counts as a change too: no device could join it there
    for (const r of radios) {
      if (f.wifi.bands[r.name] !== true) continue;
      if (saved?.wifi.standard === f.wifi.standard && saved.wifi.bands[r.name] === true) continue;
      const blocked = standardBlocked(f.wifi.standard, r.band, r.requireMode);
      if (blocked !== undefined) {
        e['wifi.standard'] = blocked;
        break;
      }
    }
  }
  if (changed('downMbit') && !speedOk(f.downMbit)) e['downMbit'] = speedErrorText();
  if (changed('upMbit') && !speedOk(f.upMbit)) e['upMbit'] = speedErrorText();
  if (f.mdns && f.mdnsServices === 'custom' && changed('mdns', 'mdnsServices', 'mdnsCustom')) {
    const bad = serviceListError(f.mdnsCustom);
    if (bad !== undefined) e['mdnsCustom'] = bad;
  }
  return e;
}

function encryptionOf(c: Creds): string {
  return c.cipher === '' ? c.encryption : `${c.encryption}+${c.cipher}`;
}

/** "Net1", "Net2": rule names' suffix, as the guest networks' are "Guest2". */
function suffix(id: ExtraId): string {
  return `${id.charAt(0).toUpperCase()}${id.slice(1)}`;
}

/**
 * The sections a network needs to be what its settings say, the sections it
 * keeps (so ones it no longer needs are deleted), and other sections to
 * delete: a forwarding made elsewhere that gives access the settings no
 * longer do. `vid` is its VLAN ID, for its label section.
 */
export function vnetWanted(
  f: VnetForm,
  net: VnetData,
  vid: string,
  ctx: VnetContext,
): { wanted: Wanted[]; owned: Owned[]; deleted: { config: string; section: string }[] } {
  const id = f.id;
  const bridge = extraBridge(id);
  const wanted: Wanted[] = [];
  const deleted: { config: string; section: string }[] = [];
  const w = (config: string, type: string, name: string, values: Wanted['values']): void => {
    // a zone renamed in LuCI: written under the network's name, a save would rename it back and drop its forwardings
    if (config === 'firewall' && net.zoneFixed) return;
    wanted.push({ config, type, name, values });
  };
  const label = f.label.trim();
  w('milkflint', metaType(id), id, { label, kind: f.kind, vid: vid === '' ? undefined : vid });

  // a bridge of its own: its VLAN's device and its access points join it; up while they're down. One LuCI
  // put on another device keeps it
  if (!net.deviceFixed)
    w('network', 'device', net.device?.['.name'] ?? `${id}_dev`, { name: bridge, type: 'bridge', bridge_empty: '1' });
  // an address set in LuCI (another protocol, more than one) is left as it is: no key is no change
  const address = net.cidr
    ? { ipaddr: [`${f.ipaddr}/${f.prefix}`], netmask: undefined }
    : { ipaddr: f.ipaddr, netmask: netmaskOf(Number(f.prefix)) };
  w('network', 'interface', id, {
    ...(net.addressFixed ? {} : { proto: 'static', ...address }),
    ...(net.deviceFixed ? {} : { device: bridge }),
    ip6assign: f.ipv6 ? (str(net.iface, 'ip6assign') ?? '64') : undefined,
  });

  // DNS servers for its devices: option 6, beside whatever else LuCI gave it
  const servers = dnsList(f.dns);
  const options = [
    ...list(net.dhcp, 'dhcp_option').filter((o) => !/^(?:6|option:dns-server),/.test(o)),
    ...(servers.length > 0 ? [`6,${servers.join(',')}`] : []),
  ];
  const pool = poolOptions(f);
  w('dhcp', 'dhcp', net.dhcp?.['.name'] ?? id, {
    // rpcd commits dhcp before the network and its label. Identify a
    // pool we made if the next boot finds only this first file.
    ...(net.dhcp === undefined && !isGuestNetwork(id) ? { mf_subnet: id } : {}),
    interface: id,
    start: pool.start,
    limit: pool.limit,
    leasetime: f.leasetime,
    ignore: f.dhcp ? undefined : '1',
    dhcp_option: options,
    // for a new network, or when the switch changes: LuCI's relay (or anything else) stays otherwise
    ...(net.iface !== undefined && f.ipv6 === net.form.ipv6
      ? {}
      : { dhcpv6: f.ipv6 ? 'server' : undefined, ra: f.ipv6 ? 'server' : undefined }),
  });

  // the zone: what of the router it may use; forwardings for where it may go
  // a zone changed in LuCI keeps its other policies
  w(
    'firewall',
    'zone',
    net.zone?.['.name'] ?? id,
    net.zone === undefined
      ? { name: id, network: [id], input: f.router ? 'ACCEPT' : 'REJECT', output: 'ACCEPT', forward: 'REJECT' }
      : f.router === net.form.router
        ? {}
        : { input: f.router ? 'ACCEPT' : 'REJECT' },
  );
  const forward = (name: string, src: string, dest: string, on: boolean): void => {
    if (net.zoneFixed) return;
    const same = (s: Section): boolean => s['.type'] === 'forwarding' && str(s, 'src') === src && str(s, 'dest') === dest;
    // one set up elsewhere (LuCI, an earlier Guest Wi-Fi) that's on already gives it: no second copy
    const elsewhere = net.firewall.some((s) => same(s) && s['.name'] !== name && bool(s, 'enabled', true));
    if (on && elsewhere && !net.firewall.some((s) => s['.name'] === name)) return;
    if (on) {
      w('firewall', 'forwarding', name, { src, dest, enabled: undefined });
      return;
    }
    // off: ours, if it's there turned off, stays so (as the Firewall page left it)
    const mine = net.firewall.find((s) => s['.name'] === name && same(s));
    if (mine !== undefined && !bool(mine, 'enabled', true)) w('firewall', 'forwarding', name, { src, dest, enabled: '0' });
    // one made elsewhere that's on goes too, else the access would stay
    for (const s of net.firewall)
      if (same(s) && s['.name'] !== name && bool(s, 'enabled', true)) deleted.push({ config: 'firewall', section: s['.name'] });
  };
  forward(`${id}_wan`, id, ctx.wanZone, f.internet !== 'none');
  forward(`${id}_lan`, id, ctx.lanZone, f.toLan);
  forward(`lan_${id}`, ctx.lanZone, id, f.fromLan);
  for (const o of EXTRA_IDS) {
    if (o === id) continue;
    forward(`${id}_to_${o}`, id, o, f.others.includes(o) && ctx.zones.includes(o));
  }
  if (f.internet === 'no-upstream') {
    w('firewall', 'rule', `${id}_upstream`, {
      name: `Block-Upstream-${suffix(id)}`,
      src: id,
      dest: ctx.wanZone,
      dest_ip: [...UPSTREAM_RANGES],
      proto: 'all',
      family: 'ipv4',
      target: 'REJECT',
    });
  }
  // a rule that accepts the port from this zone, made elsewhere (LuCI names its own), gives it already
  const allows = (name: string, port: string): boolean =>
    !net.firewall.some((s) => s['.name'] === name) &&
    net.firewall.some(
      (s) =>
        s['.type'] === 'rule' &&
        str(s, 'src') === id &&
        list(s, 'dest_port').includes(port) &&
        (str(s, 'target') ?? '').toUpperCase() === 'ACCEPT' &&
        bool(s, 'enabled', true),
    );
  const rule = (name: string, port: string, values: Wanted['values']): void => {
    if (!allows(name, port)) w('firewall', 'rule', name, values);
  };
  if (!f.router) {
    rule(`${id}_dns`, '53', {
      name: `Allow-DNS-${suffix(id)}`,
      src: id,
      dest_port: '53',
      proto: ['tcp', 'udp'],
      target: 'ACCEPT',
    });
    rule(`${id}_dhcp`, '67', {
      name: `Allow-DHCP-${suffix(id)}`,
      src: id,
      dest_port: '67',
      proto: ['udp'],
      family: 'ipv4',
      target: 'ACCEPT',
    });
    if (f.ipv6) {
      rule(`${id}_dhcpv6`, '547', {
        name: `Allow-DHCPv6-${suffix(id)}`,
        src: id,
        dest_port: '547',
        proto: ['udp'],
        family: 'ipv6',
        target: 'ACCEPT',
      });
      // neighbour discovery and router solicitations: IPv6 doesn't work without them
      w('firewall', 'rule', `${id}_icmpv6`, {
        name: `Allow-ICMPv6-${suffix(id)}`,
        src: id,
        proto: ['icmp'],
        icmp_type: ['echo-request', 'neighbour-advertisement', 'neighbour-solicitation', 'router-solicitation'],
        family: 'ipv6',
        target: 'ACCEPT',
      });
    }
  }
  // the DNS page's "catch devices with their own DNS", as on the home network
  const intercept = interceptSection(id);
  if (ctx.dnsIntercept || net.firewall.some((s) => s['.name'] === intercept)) {
    const add = addIntercept(id);
    if (add.op === 'add') w('firewall', 'redirect', intercept, add.values);
  }

  // Wi-Fi: an access point for each band picked, all of them off while its Wi-Fi is. A band not picked has
  // none (owned, so it goes): that's how the bands are still known when the Wi-Fi comes back on
  for (const r of ctx.radios) {
    const ap = net.aps[r.name];
    if (f.wifi.bands[r.name] !== true) continue;
    if (!f.wifi.enabled) {
      if (ap !== undefined) w('wireless', 'wifi-iface', ap['.name'], { disabled: '1' });
      continue;
    }
    const c = f.wifi.same ? f.wifi.creds : (f.wifi.own[r.name] ?? f.wifi.creds);
    // the standard only when changed here, or on a new access point: one LuCI set differently keeps its own
    const raw = list(ap, 'hostapd_bss_options');
    const standard =
      (ap === undefined || f.wifi.standard !== net.form.wifi.standard) && standardOf(raw) !== f.wifi.standard
        ? { hostapd_bss_options: withStandard(raw, f.wifi.standard) }
        : {};
    // a hidden name likewise: a band LuCI hid or showed by itself stays so through other saves; shown, the option goes
    const hidden = ap === undefined || f.wifi.hidden !== net.form.wifi.hidden ? { hidden: f.wifi.hidden ? '1' : undefined } : {};
    w('wireless', 'wifi-iface', ap?.['.name'] ?? `${id}_${r.name}`, {
      device: r.name,
      mode: 'ap',
      network: [id],
      ssid: c.ssid,
      encryption: encryptionOf(c),
      key: c.encryption === 'none' ? undefined : c.key,
      isolate: f.wifi.isolate ? '1' : '0',
      bridge_isolate: f.wifi.isolate ? '1' : '0',
      ...standard,
      ...hidden,
      ...(ap === undefined && ctx.dtim !== undefined ? { dtim_period: ctx.dtim } : {}),
      disabled: '0',
    });
  }

  // the speed limit: CAKE on its bridge, shared evenly between its devices; a queue set up in LuCI keeps
  // its own settings, and one turned off keeps them too, for next time
  if (ctx.sqm && !net.deviceFixed) {
    const kbit = (v: string): string => (v === '' ? '0' : String(Math.round(Number(v) * 1000)));
    // egress on the bridge is what its devices download, ingress what they upload; 0 leaves that way alone
    const rates = { upload: kbit(f.downMbit), download: kbit(f.upMbit) };
    const limited = f.downMbit !== '' || f.upMbit !== '';
    const shaper = net.shaper ?? undefined;
    if (shaper === undefined && limited)
      w('sqm', 'queue', id, {
        enabled: '1',
        interface: bridge,
        ...rates,
        qdisc: 'cake',
        script: 'piece_of_cake.qos',
        linklayer: 'none',
        qdisc_advanced: '1',
        qdisc_really_really_advanced: '1',
        // fair per device: by where it comes from on the way in, where it goes on the way out. nonat: sqm
        // gives CAKE nat, which on this side of the router's NAT would see every device as the router
        iqdisc_opts: 'nonat dual-srchost',
        eqdisc_opts: 'nonat dual-dsthost',
      });
    else if (shaper !== undefined)
      w('sqm', 'queue', shaper['.name'], limited ? { enabled: '1', ...rates } : bool(shaper, 'enabled') ? { enabled: '0' } : {});
  }

  // discovery: its rule lets the subnet's mDNS in under its zone's own name, renamed in LuCI or not
  if (f.mdns) {
    wanted.push(
      ...discoveryWanted({
        id,
        section: net.links[0],
        services: f.mdnsServices,
        custom: f.mdnsCustom,
        zone: str(net.zone, 'name') ?? id,
        ruleName: `Allow-mDNS-${suffix(id)}`,
      }),
    );
    // pairing a subnet turns discovery on; one saved paired leaves the switch as it is
    if (!net.form.mdns || net.iface === undefined) wanted.push(switchWanted(true));
  }

  // the sheet edits the first pair; one more, written by hand, goes only with discovery itself
  const links = f.mdns ? net.links.slice(0, 1) : net.links;
  return { wanted, owned: vnetOwned(id, { ...net, links }, ctx.radios), deleted };
}

/** Every section a network can have, by name: those not wanted are deleted. None of the firewall's for a zone renamed in LuCI. */
export function vnetOwned(
  id: ExtraId,
  net: Pick<VnetData, 'device' | 'dhcp' | 'zone' | 'zoneFixed' | 'aps' | 'shaper' | 'links'>,
  radios: readonly Radio[],
): Owned[] {
  const firewall = [net.zone?.['.name'] ?? id, ...extraFirewallSections(id).filter((s) => s !== id), interceptSection(id)];
  return [
    { config: 'milkflint', name: id },
    ...(net.links.length === 0 ? [linkName(id)] : net.links).map((name) => ({ config: 'milkflint', name })),
    // discovery's rule goes whatever the zone's name, as it's made under either
    { config: 'firewall', name: `${id}_mdns` },
    { config: 'network', name: net.device?.['.name'] ?? `${id}_dev` },
    { config: 'network', name: id },
    { config: 'dhcp', name: net.dhcp?.['.name'] ?? id },
    ...(net.zoneFixed ? [] : firewall).map((name) => ({ config: 'firewall', name })),
    ...radios.map((r) => ({ config: 'wireless', name: net.aps[r.name]?.['.name'] ?? `${id}_${r.name}` })),
    ...Object.values(net.aps).map((s) => ({ config: 'wireless', name: s['.name'] })),
    // a queue LuCI set up for its bridge goes with it on Remove; while it stays, a save always wants it
    ...(net.shaper === undefined || net.shaper === null ? [] : [{ config: 'sqm', name: net.shaper['.name'] }]),
  ];
}

/**
 * Everything a network is made of, for Remove: its own sections, its zone
 * and the firewall's others to or from it, any other access point that's only
 * on it (a second one LuCI added on a band), the routing rules for what
 * comes in from it, any discovery pair naming it, its filtering and blocked
 * apps, and its place among a VPN
 * tunnel's networks (or a saved profile's) and Tailscale's, so the next subnet
 * to take its name isn't found from another, sent through that tunnel or
 * shared with the tailnet.
 */
export function vnetRemoval(
  net: VnetData,
  radios: readonly Radio[],
  present: { network: readonly Section[]; wireless: readonly Section[]; milkflint: readonly Section[] },
): { owned: Owned[]; deleted: { config: string; section: string }[]; changes: Change[] } {
  const onlyHere = (s: Section): boolean => {
    const nets = list(s, 'network');
    return s['.type'] === 'wifi-iface' && nets.length > 0 && nets.every((n) => n === net.id);
  };
  const tailscaleExtraDeleted: { config: string; section: string }[] = [];
  const milkflintChanges = present.milkflint.flatMap((s) => {
    const naming = ['guests', ...NETWORK_LISTS].filter((option) => list(s, option).includes(net.id));
    if (naming.length === 0) return [];
    const values: Record<string, string | string[] | undefined> = Object.fromEntries(
      naming.map((option) => [option, list(s, option).filter((n) => n !== net.id)]),
    );
    // Tailscale blocks whose last network was this one turn off cleanly, and
    // any block-only sections they owned go with them so the page stays valid and settled.
    if (s['.type'] === TAILSCALE && s['.name'] === TAILSCALE) {
      const remaining = (option: string): string[] => {
        const v = values[option];
        return Array.isArray(v) ? v : list(s, option);
      };
      if (
        naming.includes('share_net') &&
        bool(s, 'share') &&
        remaining('share_net').length === 0 &&
        list(s, 'share_range').length === 0
      ) {
        values['share'] = '0';
        if (!bool(s, 'offer_exit')) {
          tailscaleExtraDeleted.push(
            { config: 'firewall', section: `${TAILSCALE}_nat` },
            { config: 'firewall', section: `${TAILSCALE}_nat6` },
          );
        }
      }
      if (naming.includes('reach_net') && bool(s, 'reach') && remaining('reach_net').length === 0) {
        values['reach'] = '0';
      }
      if (naming.includes('exit_net') && bool(s, 'use_exit') && remaining('exit_net').length === 0 && !bool(s, 'exit_router')) {
        values['use_exit'] = '0';
        tailscaleExtraDeleted.push(
          { config: 'network', section: `${TAILSCALE}_rest` },
          { config: 'network', section: `${TAILSCALE}_rest6` },
        );
      }
    }
    return sectionChanges({ config: 'milkflint', type: s['.type'], name: s['.name'], values }, s);
  });
  return {
    owned: vnetOwned(net.id, net, radios),
    deleted: [
      // its zone too: under another name (renamed in LuCI), it isn't one of the sections a save keeps
      ...[...(net.zone === undefined ? [] : [net.zone]), ...net.firewall].map((s) => ({
        config: 'firewall',
        section: s['.name'],
      })),
      ...tailscaleExtraDeleted,
      ...present.wireless.filter(onlyHere).map((s) => ({ config: 'wireless', section: s['.name'] })),
      ...present.network
        .filter(
          (s) =>
            (['rule', 'rule6'].includes(s['.type']) && (str(s, 'in') === net.id || str(s, 'out') === net.id)) ||
            (['route', 'route6'].includes(s['.type']) && str(s, 'interface') === net.id),
        )
        .map((s) => ({ config: 'network', section: s['.name'] })),
      ...present.milkflint
        .filter(
          (s) =>
            (s['.type'] === 'mdns_link' && list(s, 'network').includes(net.id)) ||
            (s['.type'] === 'dnsfilter_network' && str(s, 'network') === net.id),
        )
        .map((s) => ({ config: 'milkflint', section: s['.name'] })),
      ...controlsOf(present.milkflint, networkTarget(net.id, present.milkflint)).map(({ config, name }) => ({
        config,
        section: name,
      })),
    ],
    changes: [...subnetPasswordRemoval(present.wireless, net.id), ...milkflintChanges],
  };
}

/** The QR codes that join a subnet's Wi-Fi as saved: one when every band is the same, else one per band; none
 * while it's off, or for a security a QR code can't carry (one with a username). */
export function joinCodesOf(f: Pick<VnetForm, 'wifi'>, radios: readonly Radio[]): JoinCode[] {
  if (!f.wifi.enabled) return [];
  const on = radios.filter((r) => f.wifi.bands[r.name] === true);
  const codes = f.wifi.same
    ? on.slice(0, 1).map((radio) => ({ radio, creds: f.wifi.creds, band: undefined }))
    : on.map((radio) => ({ radio, creds: f.wifi.own[radio.name] ?? f.wifi.creds, band: bandLabel(radio.band) }));
  return codes.flatMap(({ radio, creds, band }) => {
    // OWE is open to a phone
    const encryption = creds.encryption === 'owe' ? 'none' : creds.encryption;
    if (encryption !== 'none' && !/^(psk|sae)/.test(encryption)) return [];
    if (creds.ssid === '') return [];
    return [{ key: radio.name, ssid: creds.ssid, band, encryption, password: creds.key, hidden: f.wifi.hidden }];
  });
}

/** More settings' summary: its address, and anything not at its usual value. */
export function addressSummary(f: VnetForm): string {
  const parts = [`${f.ipaddr}/${f.prefix}`];
  if (!f.dhcp) parts.push(tx('vlans', 'vnet.noDhcp'));
  else if (f.leasetime !== '12h')
    parts.push(tx('vlans', 'vnet.leaseTime', { time: LEASE_TIMES.find((l) => l.value === f.leasetime)?.label ?? f.leasetime }));
  if (f.dns !== '') parts.push(`DNS ${dnsList(f.dns).join(', ')}`);
  if (f.ipv6) parts.push('IPv6');
  return parts.join(' · ');
}
