import { tx } from '@/i18n/core';
// Interfaces & devices, as LuCI's Network → Interfaces shows them. Each
// interface is set up by the page that keeps it (Internet has wan and wan6,
// LAN & DHCP has lan, a guest network or subnet its own page, a VPN tunnel
// its page) and edited there; one made in LuCI is edited in LuCI. This page
// shows them all as netifd runs them, and starts, stops and restarts them.
// A device (one of the router's ports, a bridge, a VLAN) can have a MAC
// address and an MTU of its own, and a port one speed to offer: options of
// the device section with its name, which LuCI's Devices tab and the other
// pages share, so only those options are touched.
import { z } from 'zod';
import { type BuiltinPort, type NetworkDevice, type NetworkInterface, PPP_ERRORS, USER_REQUEST } from '@/lib/api/network';
import { sectionChanges } from '@/lib/api/owned';
import { bool, type Change, list, type Section, str } from '@/lib/api/uci';
import { isInternetLink } from '@/lib/api/uplinks';
import { isMac } from '@/lib/schemas';
import { fastest, portLabel, speedText } from '../dashboard/ports';
import { zoneTitles } from '../firewall/model';
import type { FeatureId } from '../ids';
import { isWanPort, wanZone } from '../multi-wan/sections';
import { extraLabels, extraPage, isExtraNetwork } from '../networks';
import { OVPN, SERVER } from '../remote-access/sections';
import { isTunnelName } from '../vpn-client/sections';
import { tunnelLabel } from '../vpn-running';

// ---- Interfaces ----

/** The page that sets an interface up and keeps it. */
export interface Keeper {
  page: FeatureId;
  title: string;
}

/** The page that keeps an interface; undefined for one made in LuCI. */
export function keeperOf(name: string): Keeper | undefined {
  if (name === 'wan' || name === 'wan6') return { page: 'internet', title: tx('interfaces', 'model.internet') };
  if (isWanPort(name)) return { page: 'multi-wan', title: tx('interfaces', 'model.multiWAN') };
  if (name === 'lan') return { page: 'lan', title: tx('interfaces', 'model.lANDHCP') };
  if (isExtraNetwork(name)) return extraPage(name);
  if (isTunnelName(name)) return { page: 'vpn-client', title: tx('interfaces', 'model.sendThroughAVPN') };
  if (name === SERVER || name === OVPN) return { page: 'remote-access', title: tx('interfaces', 'model.remoteAccess') };
  return undefined;
}

const protocols: Readonly<Record<string, string>> = {
  get static(): string {
    return tx('interfaces', 'model.staticAddress');
  },
  get dhcp(): string {
    return tx('interfaces', 'model.dHCPClient');
  },
  get dhcpv6(): string {
    return tx('interfaces', 'model.dHCPv6Client');
  },
  pppoe: 'PPPoE',
  wireguard: 'WireGuard',
  amneziawg: 'AmneziaWG',
  get none(): string {
    return tx('interfaces', 'model.unmanaged');
  },
};

/** "DHCP client" for dhcp; a protocol without words of its own as netifd names it. */
export const protocolLabel = (proto: string): string => protocols[proto] ?? proto;

/**
 * up: netifd has it up; starting: it's on its way (asking for an address,
 * waiting for its device); down: stopped, or failed (see errors);
 * disabled: turned off in its settings, so netifd doesn't run it at all.
 */
export type InterfaceState = 'up' | 'starting' | 'down' | 'disabled';

export interface InterfaceRow {
  name: string;
  /** what the pages call it: "Internet", "Home network", a subnet's or VPN tunnel's label */
  label: string | undefined;
  keeper: Keeper | undefined;
  proto: string;
  /** the device it runs on: netifd's, or the configured one while it's down */
  device: string | undefined;
  /** undefined until netifd's status has come */
  state: InterfaceState | undefined;
  /** seconds */
  uptime: number | undefined;
  /** "192.168.1.1/24", "fd12::1/64" */
  addresses: string[];
  /** what went wrong, in words where there are some (PPPoE's), else netifd's code (NO_DEVICE…) */
  errors: string[];
}

function labelOf(name: string, network: readonly Section[], milkflint: readonly Section[]): string | undefined {
  if (name === 'wan6') return tx('interfaces', 'model.internetIPv6');
  if (isWanPort(name)) return tx('interfaces', 'model.internetLAN') + name.slice('mfwan_lan'.length);
  if (name === 'loopback') return tx('interfaces', 'model.theRouterItself');
  if (isExtraNetwork(name)) return extraLabels(milkflint)[name];
  if (isTunnelName(name)) return tunnelLabel(name, milkflint, network);
  return zoneTitles[name];
}

function stateOf(s: Section, live: NetworkInterface | undefined): InterfaceState {
  if (bool(s, 'disabled')) return 'disabled';
  if (live?.up === true) return 'up';
  return live?.pending === true ? 'starting' : 'down';
}

/** Every interface in /etc/config/network, in its order, with what netifd has of it (`live`, once it's come). */
export function interfaceRows(
  network: readonly Section[],
  milkflint: readonly Section[],
  live: readonly NetworkInterface[] | undefined,
): InterfaceRow[] {
  return network
    .filter((s) => s['.type'] === 'interface')
    .map((s) => {
      const name = s['.name'];
      const l = live?.find((i) => i.interface === name);
      const addresses = [...(l?.['ipv4-address'] ?? []), ...(l?.['ipv6-address'] ?? [])];
      return {
        name,
        label: labelOf(name, network, milkflint),
        keeper: keeperOf(name),
        proto: str(s, 'proto') ?? l?.proto ?? 'none',
        device: l?.l3_device ?? l?.device ?? str(s, 'device'),
        state: live === undefined ? undefined : stateOf(s, l),
        uptime: l?.up === true ? l.uptime : undefined,
        addresses: addresses.map((a) => `${a.address}/${String(a.mask)}`),
        // a stop leaves its code behind: not a fault
        errors: (l?.errors ?? []).flatMap((e) => (e.code === USER_REQUEST ? [] : [PPP_ERRORS[e.code] ?? e.code])),
      };
    });
}

/**
 * Whether this page reaches the router at one of the interface's addresses;
 * undefined when that can't be told (`host`, the page's IPv4 host, is
 * undefined: it was opened by name or at an IPv6 address).
 */
export function servesPage(row: InterfaceRow, host: string | undefined): boolean | undefined {
  return host === undefined ? undefined : row.addresses.some((a) => a.split('/')[0] === host);
}

export type StopWarning = 'none' | 'no-internet' | 'failover-v4' | 'no-ipv6' | 'failover-v6';

/**
 * What stopping an interface will do to internet access, taking Multi-WAN and
 * other active WAN-zone uplinks into account instead of assuming only `wan` / `wan6`.
 */
export function stopUplinkWarning(
  name: string,
  rows: readonly Pick<InterfaceRow, 'name' | 'state' | 'proto'>[],
  firewall?: readonly Section[],
  mwan3?: readonly Section[],
  live: readonly NetworkInterface[] = [],
): StopWarning {
  const zoneNets = list(wanZone(firewall ?? []), 'network');
  const mwanIfaces = (mwan3 ?? []).filter((s) => s['.type'] === 'interface').map((s) => s['.name']);
  const isV6 = (n: string, proto?: string): boolean =>
    n === 'wan6' ||
    n.endsWith('_6') ||
    proto === 'dhcpv6' ||
    (mwan3 ?? []).some((s) => s['.type'] === 'interface' && s['.name'] === n && str(s, 'family') === 'ipv6');
  const isUplink = (n: string, proto?: string): boolean =>
    n === 'wan' ||
    n === 'wan6' ||
    isWanPort(n) ||
    mwanIfaces.includes(n) ||
    (zoneNets.includes(n) && isInternetLink(n, proto, isV6(n, proto) ? 'ipv6' : 'ipv4', live));

  const target = rows.find((r) => r.name === name);
  if (!isUplink(name, target?.proto)) return 'none';
  const v6 = isV6(name, target?.proto);
  const otherUp = rows.some(
    (r) => r.name !== name && isUplink(r.name, r.proto) && isV6(r.name, r.proto) === v6 && r.state === 'up',
  );
  if (v6) return otherUp ? 'failover-v6' : 'no-ipv6';
  return otherUp ? 'failover-v4' : 'no-internet';
}

// ---- Devices ----

export interface DeviceRow {
  name: string;
  /** "LAN 1", "WAN", "Bridge", "VLAN 10 on eth1" */
  kind: string;
  /** the device section with its name, which holds its settings (the first, if LuCI left more than one) */
  section: string | undefined;
  /** what netifd has of it now; undefined while it isn't there (or the status hasn't come) */
  live: NetworkDevice | undefined;
  /** the MAC address and MTU set in its section */
  macaddr: string | undefined;
  mtu: string | undefined;
  /** the one speed its section has it offer, Mbit/s */
  speed: string | undefined;
  /** the speeds it can be set to, Mbit/s, fastest first: those slower than its fastest. None for what has no cable of its own */
  speeds: number[];
  /** a bridge's ports */
  ports: string[];
  /** the internet comes in on it: the WAN port, or the device wan runs on */
  internet: boolean;
}

const VLAN_TYPES = new Set(['8021q', '8021ad']);
/** What netifd calls a port: of a switch, or on its own. */
const PORT_TYPES = new Set(['dsa', 'ethernet']);

function kindOf(section: Section | undefined, live: NetworkDevice | undefined, port: BuiltinPort | undefined): string {
  if (port !== undefined) {
    // "LAN 1", "WAN", or "LAN port" for one named otherwise (eth0)
    const label = portLabel(port);
    return label === port.device ? tx('interfaces', 'model.lANPort') : label;
  }
  const type = str(section, 'type');
  if (type === 'bridge' || live?.devtype === 'bridge') return tx('interfaces', 'model.bridge');
  const vid = str(section, 'vid');
  const on = str(section, 'ifname');
  if (type !== undefined && VLAN_TYPES.has(type))
    return vid === undefined || on === undefined ? 'VLAN' : tx('interfaces', 'model.vLANOn', { vid, on });
  if (live?.devtype === 'vlan') return 'VLAN';
  return type ?? tx('interfaces', 'model.ethernet');
}

/** "1000baseT-F": the speeds of a link's full-duplex modes, Mbit/s, fastest first. */
function speedsOf(modes: readonly string[] | undefined): number[] {
  const all = (modes ?? []).flatMap((m) => {
    const speed = /^(\d+)base.*-F$/.exec(m)?.[1];
    return speed === undefined ? [] : [Number(speed)];
  });
  return [...new Set(all)].sort((a, b) => b - a);
}

/**
 * What a port can be set to: any speed from 100 Mbit/s that isn't its
 * fastest. At its fastest alone it would have no link with slower devices,
 * and Automatic takes it anyway. Only a port has one to set: a VLAN or a
 * macvlan reports the speeds of the port below it.
 */
function settableSpeeds(live: NetworkDevice | undefined): number[] {
  if (!PORT_TYPES.has(live?.devtype ?? '')) return [];
  const max = fastest(live?.['link-supported']) ?? 0;
  return speedsOf(live?.['link-supported']).filter((s) => s >= 100 && s < max);
}

/** A link's modes at one speed: "100baseT-F" and "100baseT-H" (half duplex). */
const modesAt = (modes: readonly string[] | undefined, speed: string): string[] =>
  (modes ?? []).filter((m) => m.startsWith(`${speed}base`));

/**
 * Whether the device plugged in now would lose its link at this speed. Set to
 * one, the port offers its modes at that speed, half duplex too, and the two
 * ends need one in common. While either end's modes aren't known it isn't said.
 */
export function losesLink(row: DeviceRow, speed: string): boolean {
  const ours = modesAt(row.live?.['link-supported'], speed);
  const theirs = row.live?.['link-partner-advertising'] ?? [];
  return row.live?.carrier === true && ours.length > 0 && theirs.length > 0 && !ours.some((m) => theirs.includes(m));
}

/**
 * The speeds a port's drop-down has, fastest first. One set elsewhere that
 * isn't among them stays as it's written until another is picked: the port's
 * fastest, 10 Mbit/s, or what is no speed of the port's at all (0100, 1000F).
 */
export function speedChoices(row: DeviceRow): { value: string; label: string }[] {
  const { speed } = row;
  const choices = row.speeds.map((s) => ({ value: String(s), label: speedText(s) }));
  if (speed === undefined || choices.some((c) => c.value === speed)) return choices;
  const supported = row.live?.['link-supported'] ?? [];
  const known = /^[1-9]\d*$/.test(speed);
  const text = known ? speedText(Number(speed)) : speed;
  const has = known && (supported.length === 0 || modesAt(supported, speed).length > 0);
  const label = has ? text : tx('interfaces', 'deviceSheet.notASpeedOfThisPort', { speed: text });
  const mbit = (c: { value: string }): number => Number.parseInt(c.value, 10);
  return [...choices, { value: speed, label }].sort((x, y) => mbit(y) - mbit(x));
}

/**
 * The devices a MAC address or MTU is set on: the router's own ports, the
 * bridges and VLANs, and any device with a section of its own (one set up
 * in LuCI). Not the Wi-Fi networks (the Wi-Fi pages set theirs), and not the
 * port that only carries the switch's ports (eth0 on a router with a
 * switch), unless the board names no ports, when every Ethernet device is.
 */
export function deviceRows(
  network: readonly Section[],
  ports: readonly BuiltinPort[],
  live: Readonly<Record<string, NetworkDevice>> | undefined,
  firewall?: readonly Section[],
): DeviceRow[] {
  const sections = network.filter((s) => s['.type'] === 'device' && str(s, 'name') !== undefined);
  const sectionOf = (name: string): Section | undefined => sections.find((s) => str(s, 'name') === name);
  const kinds = new Set(['bridge', 'vlan', ...(ports.length === 0 ? ['ethernet'] : [])]);
  const wanZoneNets = new Set(list(wanZone(firewall ?? []), 'network'));
  const vlanParents = new Map(
    sections
      .filter((s) => VLAN_TYPES.has(str(s, 'type') ?? ''))
      .flatMap((s) => {
        const name = str(s, 'name');
        const parent = str(s, 'ifname');
        return name !== undefined && parent !== undefined ? [[name, parent] as const] : [];
      }),
  );
  const wanDevices = network
    .filter(
      (s) =>
        s['.type'] === 'interface' &&
        (s['.name'] === 'wan' || isWanPort(s['.name']) || /^wan\d+$/.test(s['.name']) || wanZoneNets.has(s['.name'])),
    )
    .map((s) => str(s, 'device'))
    // on a VLAN of a port (dotted name or custom-named 802.1q device), the internet comes in on the port too
    .flatMap((d) => {
      const parent = d === undefined ? undefined : (vlanParents.get(d) ?? d.split('.')[0]);
      return [d, parent, parent?.split('.')[0]];
    });
  const names = [
    ...ports.map((p) => p.device),
    ...sections.map((s) => str(s, 'name') ?? ''),
    ...Object.entries(live ?? {}).flatMap(([name, d]) => (d.devtype !== undefined && kinds.has(d.devtype) ? [name] : [])),
  ];
  return [...new Set(names)].map((name) => {
    const s = sectionOf(name);
    const d = live?.[name];
    const port = ports.find((p) => p.device === name);
    return {
      name,
      kind: kindOf(s, d, port),
      section: s?.['.name'],
      live: d,
      macaddr: str(s, 'macaddr'),
      mtu: str(s, 'mtu'),
      speed: str(s, 'speed'),
      speeds: settableSpeeds(d),
      ports: s === undefined ? (d?.['bridge-members'] ?? []) : list(s, 'ports'),
      internet: port?.role === 'wan' || wanDevices.includes(name),
    };
  });
}

/** A MAC address a device can have as its own: not a group (multicast) address, and not all zeros. */
export function isUnicastMac(v: string): boolean {
  return isMac(v) && (Number.parseInt(v.slice(0, 2), 16) & 1) === 0 && !/^(00:){5}00$/.test(v);
}

/** A device's own settings: empty is what it has without them (any speed, for a port). */
export const deviceFormSchema = z
  .object({
    macaddr: z.string(),
    mtu: z.string(),
    speed: z.string(),
  })
  .superRefine((f, ctx) => {
    if (f.macaddr !== '' && !isUnicastMac(f.macaddr)) {
      ctx.addIssue({
        code: 'custom',
        path: ['macaddr'],
        message: tx('interfaces', 'model.sixPairsOf09AndA'),
      });
    }
    // LuCI's range; no leading zero, as uci reads numbers the way C does (0576 is octal)
    if (f.mtu !== '' && !(/^[1-9]\d{2,3}$/.test(f.mtu) && Number(f.mtu) >= 576 && Number(f.mtu) <= 9200)) {
      ctx.addIssue({ code: 'custom', path: ['mtu'], message: tx('interfaces', 'model.aNumberFrom576To9200') });
    }
  });
export type DeviceForm = z.infer<typeof deviceFormSchema>;

export function deviceForm(row: DeviceRow): DeviceForm {
  return { macaddr: row.macaddr ?? '', mtu: row.mtu ?? '', speed: row.speed ?? '' };
}

/**
 * The changes that give the device these settings: its section's
 * options set or unset (a section added for it when it has none, as LuCI
 * adds one), and a plain device's section dropped when nothing but its name
 * would be left in it.
 */
export function deviceChanges(row: DeviceRow, f: DeviceForm, network: readonly Section[]): Change[] {
  const s = network.find((x) => x['.name'] === row.section);
  const values: Record<string, string> = { macaddr: f.macaddr, mtu: f.mtu, speed: f.speed };
  // a new speed is agreed with the other end, also on a port set by hand to
  // a fixed speed or to half duplex. (netifd leaves the agreeing as it is
  // when the option goes, so it's set.)
  if (f.speed !== (row.speed ?? '')) {
    if (str(s, 'duplex') !== undefined) values['duplex'] = '';
    if (!bool(s, 'autoneg', true)) values['autoneg'] = '1';
  }
  if (s === undefined) {
    const set = Object.fromEntries(Object.entries(values).filter(([, v]) => v !== ''));
    return Object.keys(set).length === 0
      ? []
      : [{ op: 'add', config: 'network', type: 'device', values: { name: row.name, ...set } }];
  }
  const changes = sectionChanges({ config: 'network', type: 'device', name: s['.name'], values }, s);
  const kept = Object.keys(s).filter((k) => !k.startsWith('.') && k !== 'name' && !(k in values));
  return changes.length > 0 && kept.length === 0 && Object.values(values).every((v) => v === '')
    ? [{ op: 'delete', config: 'network', section: s['.name'] }]
    : changes;
}
