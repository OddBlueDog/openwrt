import { tx } from '@/i18n/core';
// What Subnets & VLANs reads: OpenWrt's own config (UCI) for the LAN's
// bridge, its VLANs and each network's parts, MilkFlint's for their labels,
// the board's port list, and netifd's live view of the ports (link and speed).
import {
  ifaceAddress,
  getBuiltinPorts,
  getDevices,
  getInterfaces,
  ipToInt,
  liveRanges,
  type NetworkDevice,
  type NetworkInterface,
} from '@/lib/api/network';
import { getOpenvpnConfig } from '@/lib/api/openvpn';
import { bool, emptyIfMissing, getConfig, list, missingConfig, type Section, str } from '@/lib/api/uci';
import { networkZone } from '@/lib/api/zones';
import { isPrivateIpv4 } from '@/lib/schemas';
import { localPool } from '../clients/reservations';
import { interceptOn } from '../dns/intercept';
import { EXTRA_IDS, type ExtraId, extraBridge, extraLabels, extraZones, isExtraIface, isExtraNetwork } from '../networks';
import { GUEST_IDS, isGuestNetwork } from '../wifi-guest/guest';
import type { Radio } from '../wifi-guest/model';
import { readL2, vlanDevice } from './bridge';
import { readDiscovery } from './discovery';
import { isVnet, VNET_IDS, type VnetId } from './ids';
import { freeVid, type LuciSubnet, mainRangeText, type VlanData, vlanFor } from './model';
import { freeAddress, kinds, poolRange, readVnet, type VnetContext, withAddress } from './vnet';

/** The radios a network can broadcast on: as on Guest Wi-Fi, one that's off with no access point isn't offered. */
export function radiosOf(wireless: readonly Section[]): Radio[] {
  const isAp = (s: Section): boolean => s['.type'] === 'wifi-iface' && (str(s, 'mode') ?? 'ap') === 'ap';
  return wireless
    .filter(
      (s) =>
        s['.type'] === 'wifi-device' &&
        (!bool(s, 'disabled') || wireless.some((i) => isAp(i) && str(i, 'device') === s['.name'])),
    )
    .map((s): Radio => ({
      name: s['.name'],
      band: str(s, 'band') ?? '',
      on: !bool(s, 'disabled'),
      requireMode: str(s, 'require_mode'),
    }))
    .sort((a, b) => ['2g', '5g', '6g'].indexOf(a.band) - ['2g', '5g', '6g'].indexOf(b.band));
}

function addressOf(s: Section | undefined): { ip: string; prefix: number } | undefined {
  return ifaceAddress(list(s, 'ipaddr')[0], str(s, 'netmask'));
}

/** "100–249": a pool's host numbers, as the cards show them. */
function poolText(iface: Section | undefined, pool: Section | undefined): string | undefined {
  if (!localPool(pool)) return undefined;
  const a = addressOf(iface);
  if (a === undefined) return undefined;
  const r = poolRange(a.ip, String(a.prefix), str(pool, 'start') ?? '100', str(pool, 'limit') ?? '150');
  const last = (ip: string): string => (a.prefix >= 24 ? (ip.split('.').at(-1) ?? ip) : ip);
  return `${last(r.from)}–${last(r.to)}`;
}

/** Everything the page reads, as fetched: the configs, netifd's interfaces and the board's ports. */
export interface VlanSources {
  network: Section[];
  wireless: Section[];
  dhcp: Section[];
  firewall: Section[];
  milkflint: Section[];
  interfaces: NetworkInterface[];
  builtin: { role: string; device: string }[];
  /** SQM's config, for speed limits; undefined when SQM isn't installed */
  sqm?: Section[] | undefined;
  /** OpenVPN's config, to keep ovpn_in's pushed routes in sync when a subnet moves or is removed */
  openvpn?: Section[] | undefined;
}

export async function loadVlans(): Promise<VlanData> {
  const [network, wireless, dhcp, firewall, milkflint, interfaces, builtin, sqm, openvpn] = await Promise.all([
    getConfig('network'),
    getConfig('wireless'),
    getConfig('dhcp'),
    getConfig('firewall'),
    getConfig('milkflint').catch(emptyIfMissing),
    getInterfaces().catch((): NetworkInterface[] => []),
    getBuiltinPorts().catch(() => []),
    getConfig('sqm').catch(missingConfig),
    getOpenvpnConfig(),
  ]);
  return vlanDataOf({ network, wireless, dhcp, firewall, milkflint, interfaces, builtin, sqm, openvpn });
}

/** The page's data from what it fetched: plain, so the tests build it from fixtures. */
export function vlanDataOf(src: VlanSources): VlanData {
  const { network, wireless, dhcp, firewall, milkflint, interfaces, builtin, sqm, openvpn } = src;
  const radios = radiosOf(wireless);
  const isAp = (s: Section): boolean => s['.type'] === 'wifi-iface' && (str(s, 'mode') ?? 'ap') === 'ap';
  const mainAps = wireless.filter((s) => isAp(s) && !isExtraIface(s) && list(s, 'network').includes('lan'));
  const zoneOf = (net: string) => networkZone(firewall, net);
  const ctx: VnetContext = {
    radios,
    wanZone: zoneOf('wan') ?? 'wan',
    lanZone: zoneOf('lan') ?? 'lan',
    zones: extraZones(firewall),
    mainSsid: str(mainAps[0], 'ssid'),
    dtim: str(mainAps[0], 'dtim_period'),
    dnsIntercept: interceptOn(firewall),
    forwardAll:
      (
        str(
          firewall.find((s) => s['.type'] === 'defaults'),
          'forward',
        ) ?? ''
      ).toUpperCase() === 'ACCEPT',
    sqm: sqm !== undefined,
  };
  const labels = extraLabels(milkflint);
  const extraDevices: Partial<Record<ExtraId, string>> = {};
  for (const id of EXTRA_IDS) extraDevices[id] = extraBridge(id);
  // Board labels do not change when a spare socket becomes a WAN.
  // Follow 802.1q/802.1ad device sections as well as dotted names (lan3.35)
  // so custom-named VLAN devices on a LAN port are still excluded from VLAN switch ports.
  const vlanParents = new Map(
    network
      .filter((s) => s['.type'] === 'device' && ['8021q', '8021ad'].includes(str(s, 'type') ?? ''))
      .flatMap((s) => {
        const name = str(s, 'name');
        const parent = str(s, 'ifname');
        return name !== undefined && parent !== undefined ? [[name, parent.split('.')[0] ?? parent] as const] : [];
      }),
  );
  const uplinks = new Set(
    network
      .filter((s) => s['.type'] === 'interface' && zoneOf(s['.name']) === ctx.wanZone)
      .flatMap((s) => list(s, 'device').map((d) => vlanParents.get(d) ?? d.split('.')[0])),
  );
  const l2 = readL2(
    network,
    milkflint,
    builtin.filter((p) => p.role === 'wan' || !uplinks.has(p.device)),
    extraDevices,
  );
  const configs = { network, dhcp, firewall, wireless, milkflint, sqm, ...(openvpn === undefined ? {} : { openvpn }) };
  // every subnet, the guest networks first
  const nets = EXTRA_IDS.flatMap((id) => {
    const n = readVnet(id, configs, ctx);
    return n === undefined ? [] : [n];
  });
  // every subnet has its VLAN in the form, ports or not: its ID is a setting (a guest network's 9, 10, 11 to start)
  for (const n of nets) {
    // one LuCI put on another device (br-lan.3) is on that device's VLAN, which LuCI's own row shows
    if (n.deviceFixed) continue;
    if (l2.vlans.some((v) => v.owner.kind === 'extra' && v.owner.id === n.id)) continue;
    const saved = str(n.meta, 'vid');
    const fresh = isGuestNetwork(n.id) ? vlanFor(n.id, l2.vlans).vid : freeVid(l2.vlans, kinds[n.form.kind].vid);
    const vid = saved !== undefined && !l2.vlans.some((v) => v.vid === saved) ? saved : fresh;
    l2.vlans.push({ ...vlanFor(n.id, l2.vlans), vid });
  }

  const ifaceOf = (name: string): Section | undefined => network.find((s) => s['.type'] === 'interface' && s['.name'] === name);
  const poolOf = (name: string): Section | undefined => dhcp.find((s) => s['.type'] === 'dhcp' && str(s, 'interface') === name);
  // an access point broadcasts only while its radio is on too
  const radioOn = (s: Section): boolean =>
    !bool(
      wireless.find((r) => r['.type'] === 'wifi-device' && r['.name'] === str(s, 'device')),
      'disabled',
    );
  const ssidsOf = (net: string): string[] => [
    ...new Set(
      wireless
        .filter((s) => isAp(s) && !bool(s, 'disabled') && radioOn(s) && list(s, 'network').includes(net))
        .flatMap((s) => {
          const ssid = str(s, 'ssid');
          return ssid === undefined ? [] : [ssid];
        }),
    ),
  ];
  // the ranges subnets must stay clear of besides each other's (rangesBesides adds those): the LAN's and
  // every other live network's
  const used: VlanData['used'] = [];
  const lanAddr = addressOf(ifaceOf('lan'));
  const lanIp = lanAddr === undefined ? undefined : ipToInt(lanAddr.ip);
  if (lanIp !== undefined && lanAddr !== undefined) used.push({ ip: lanIp, prefix: lanAddr.prefix, name: mainRangeText() });
  used.push(...liveRanges(interfaces, (name) => name === 'lan' || name === 'loopback' || isExtraNetwork(name)));

  const countries = wireless.filter((s) => s['.type'] === 'wifi-device').map((s) => str(s, 'country') ?? '');
  const luci = luciSubnets(network, dhcp, firewall, l2, ctx.wanZone, ssidsOf);
  // a LuCI subnet that's down isn't in netifd's list: its range is still taken
  for (const l of luci) {
    const ip = ipToInt(l.ipaddr);
    if (ip !== undefined && !used.some((u) => u.ip === ip && u.prefix === l.prefix))
      used.push({ ip, prefix: l.prefix, name: `${l.name} (LuCI)` });
  }

  // a subnet with no address yet (its interface deleted in LuCI) gets a free range again
  for (const n of nets) {
    if (n.form.ipaddr !== '' || n.addressFixed) continue;
    const others = [
      ...used,
      ...nets.flatMap((o) => {
        const ip = ipToInt(o.form.ipaddr);
        return o.id === n.id || ip === undefined ? [] : [{ ip, prefix: Number(o.form.prefix) }];
      }),
    ];
    n.form = withAddress(n.form, { ipaddr: freeAddress(kinds[n.form.kind].vid, others) });
  }

  // A power cut can leave just our DHCP pool. Reuse that exact pool on
  // retry. A differently named LuCI pool, zone or bridge still owns its
  // interface name, even if its section has an anonymous name.
  const named = new Set([...network, ...firewall, ...milkflint].map((s) => s['.name']));
  for (const s of firewall) {
    if (s['.type'] === 'zone') for (const net of list(s, 'network')) named.add(net);
  }
  for (const s of dhcp) {
    const name = s['.name'];
    const iface = s['.type'] === 'dhcp' ? str(s, 'interface') : undefined;
    if (isVnet(name) && iface === name && str(s, 'mf_subnet') === name) continue;
    named.add(name);
    if (iface !== undefined) named.add(iface);
  }
  const freeIds = VNET_IDS.filter(
    (id) =>
      !named.has(id) &&
      !named.has(`${id}_dev`) &&
      !ctx.zones.includes(id) &&
      !network.some((s) => s['.type'] === 'device' && str(s, 'name') === extraBridge(id)),
  );
  const freeGuestIds = GUEST_IDS.filter((id) => !nets.some((n) => n.id === id));

  return {
    l2,
    nets,
    main: {
      ipaddr: lanAddr?.ip,
      prefix: lanAddr?.prefix,
      pool: poolText(ifaceOf('lan'), poolOf('lan')),
      ssids: ssidsOf('lan'),
    },
    luci,
    elsewhere: portsElsewhere(network, l2, luci, labels),
    ctx,
    discovery: readDiscovery(milkflint),
    noCountry: countries.length > 0 && countries.every((c) => c === '' || c === '00'),
    used,
    freeIds,
    freeGuestIds,
    labels,
    present: configs,
  };
}

/**
 * The subnets set up in LuCI rather than here: an interface with a static
 * private IPv4 address that isn't the LAN (nor on the LAN's own device, as a
 * second address is), a guest or VLAN network, the internet side or a
 * tunnel. Shown on the Subnets tab as they are; one on a VLAN of the LAN's
 * bridge (br-lan.30) also has its ports there.
 */
export function luciSubnets(
  network: readonly Section[],
  dhcp: readonly Section[],
  firewall: readonly Section[],
  l2: VlanData['l2'],
  wanZone: string,
  ssidsOf: (net: string) => string[],
): LuciSubnet[] {
  const lan = network.find((s) => s['.type'] === 'interface' && s['.name'] === 'lan');
  const lanDevice = str(lan, 'device');
  const zoneOf = (net: string) => networkZone(firewall, net);
  return network.flatMap((s): LuciSubnet[] => {
    const name = s['.name'];
    if (s['.type'] !== 'interface' || ['lan', 'wan', 'wan6', 'loopback'].includes(name) || isExtraNetwork(name)) return [];
    if (str(s, 'proto') !== 'static') return [];
    const device = str(s, 'device');
    // an alias (@lan), the LAN's own device, the internet side, a tunnel: not a subnet of devices
    if (device === undefined || device === lanDevice || device.startsWith('@') || zoneOf(name) === wanZone) return [];
    if (/^(?:tun|tap|wg|ovpn|ppp|pppoe-|ifb)/.test(device)) return [];
    const a = addressOf(s);
    const ip = a === undefined ? undefined : ipToInt(a.ip);
    if (a === undefined || ip === undefined || !isPrivateIpv4(ip)) return [];
    // its own bridge's ports (the LAN bridge's VLAN device among them is that VLAN), or the one port it's on
    const bridge = network.find((d) => d['.type'] === 'device' && str(d, 'name') === device && str(d, 'type') === 'bridge');
    const vidOf = (dev: string): string | undefined =>
      l2.bridge === undefined ? undefined : vlanDevice(dev, l2.bridge.name, network);
    const vid = [device, ...list(bridge, 'ports')].map(vidOf).find((x) => x !== undefined);
    const vlan = vid === undefined ? undefined : l2.vlans.find((v) => v.vid === vid && v.owner.kind === 'iface');
    const bare = vlan === undefined && bridge === undefined && !device.includes('.') ? [device] : [];
    return [
      {
        name,
        ipaddr: a.ip,
        prefix: a.prefix,
        pool: poolText(
          s,
          dhcp.find((d) => d['.type'] === 'dhcp' && str(d, 'interface') === name),
        ),
        ssids: ssidsOf(name),
        device,
        vlanKey: vlan?.key,
        ports: [...list(bridge, 'ports').filter((p) => vidOf(p) === undefined), ...bare],
      },
    ];
  });
}

/**
 * The LAN ports something besides the LAN bridge has, by port: a LuCI
 * subnet's own bridge or the port itself, a guest network's bridge given it
 * in LuCI. Those can't go on the LAN bridge too (a port is in one bridge).
 */
export function portsElsewhere(
  network: readonly Section[],
  l2: VlanData['l2'],
  luci: readonly LuciSubnet[],
  labels: Readonly<Record<ExtraId, string>>,
): Record<string, string> {
  const out: Record<string, string> = {};
  const ours = new Set(l2.ports.map((p) => p.device));
  const bridged = new Set(l2.bridge?.ports ?? []);
  for (const l of luci) for (const p of l.ports) if (ours.has(p) && !bridged.has(p)) out[p] = `${l.name} (LuCI)`;
  for (const [id, b] of Object.entries(l2.extraBridges) as [ExtraId, { ports: string[] }][])
    for (const p of b.ports) if (ours.has(p) && !bridged.has(p)) out[p] = labels[id];
  // any other bridge set up in LuCI with no subnet of its own
  for (const s of network) {
    if (s['.type'] !== 'device' || str(s, 'type') !== 'bridge' || str(s, 'name') === l2.bridge?.name) continue;
    for (const p of list(s, 'ports'))
      if (ours.has(p) && !bridged.has(p)) out[p] ??= `${str(s, 'name') ?? tx('vlans', 'api.aBridge')} (LuCI)`;
  }
  return out;
}

/** A port's link now. */
export interface PortLink {
  up: boolean;
  /** Mbit/s, while there's a link */
  mbit: number | undefined;
}

/** What netifd has running: each port's link. */
export interface VlanLive {
  links: Record<string, PortLink>;
}

export async function loadVlanLive(): Promise<VlanLive> {
  const devices: Record<string, NetworkDevice> = await getDevices();
  const links: Record<string, PortLink> = {};
  for (const [name, d] of Object.entries(devices)) {
    const m = /^(\d+)[FH]$/.exec(d.speed ?? '');
    links[name] = { up: d.carrier === true, mbit: d.carrier === true && m !== null ? Number(m[1]) : undefined };
  }
  return { links };
}

/** A VLAN network's id, read from anywhere (a route's sub-path, say). */
export function asVnet(id: string | undefined): VnetId | undefined {
  return isVnet(id) ? id : undefined;
}
