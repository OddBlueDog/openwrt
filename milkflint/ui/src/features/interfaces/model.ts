// Interfaces & devices, as LuCI's Network → Interfaces shows them. Each
// interface is set up by the page that keeps it (Internet has wan and wan6,
// LAN & DHCP has lan, a guest network or subnet its own page, a VPN tunnel
// its page) and edited there; one made in LuCI is edited in LuCI. This page
// shows them all as netifd runs them, and starts, stops and restarts them.
// A device (one of the router's ports, a bridge, a VLAN) can have a MAC
// address and an MTU of its own: options of the device section with its
// name, which LuCI's Devices tab and the other pages share, so only those
// two options are touched.
import { z } from 'zod';
import { type BuiltinPort, type NetworkDevice, type NetworkInterface, PPP_ERRORS, USER_REQUEST } from '@/lib/api/network';
import { sectionChanges } from '@/lib/api/owned';
import { bool, type Change, list, type Section, str } from '@/lib/api/uci';
import { isMac } from '@/lib/schemas';
import { portLabel } from '../dashboard/ports';
import { zoneTitles } from '../firewall/model';
import type { FeatureId } from '../ids';
import { isWanPort } from '../multi-wan/sections';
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
  if (name === 'wan' || name === 'wan6') return { page: 'internet', title: 'Internet' };
  if (isWanPort(name)) return { page: 'multi-wan', title: 'Multi-WAN' };
  if (name === 'lan') return { page: 'lan', title: 'LAN & DHCP' };
  if (isExtraNetwork(name)) return extraPage(name);
  if (isTunnelName(name)) return { page: 'vpn-client', title: 'Send through a VPN' };
  if (name === SERVER || name === OVPN) return { page: 'remote-access', title: 'Remote access' };
  return undefined;
}

const protocols: Readonly<Record<string, string>> = {
  static: 'Static address',
  dhcp: 'DHCP client',
  dhcpv6: 'DHCPv6 client',
  pppoe: 'PPPoE',
  wireguard: 'WireGuard',
  none: 'Unmanaged',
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
  if (name === 'wan6') return 'Internet (IPv6)';
  if (isWanPort(name)) return 'Internet · LAN ' + name.slice('mfwan_lan'.length);
  if (name === 'loopback') return 'The router itself';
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
  /** a bridge's ports */
  ports: string[];
  /** the internet comes in on it: the WAN port, or the device wan runs on */
  internet: boolean;
}

const VLAN_TYPES = new Set(['8021q', '8021ad']);

function kindOf(section: Section | undefined, live: NetworkDevice | undefined, port: BuiltinPort | undefined): string {
  if (port !== undefined) {
    // "LAN 1", "WAN", or "LAN port" for one named otherwise (eth0)
    const label = portLabel(port);
    return label === port.device ? 'LAN port' : label;
  }
  const type = str(section, 'type');
  if (type === 'bridge' || live?.devtype === 'bridge') return 'Bridge';
  const vid = str(section, 'vid');
  const on = str(section, 'ifname');
  if (type !== undefined && VLAN_TYPES.has(type)) return vid === undefined || on === undefined ? 'VLAN' : `VLAN ${vid} on ${on}`;
  if (live?.devtype === 'vlan') return 'VLAN';
  return type ?? 'Ethernet';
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
): DeviceRow[] {
  const sections = network.filter((s) => s['.type'] === 'device' && str(s, 'name') !== undefined);
  const sectionOf = (name: string): Section | undefined => sections.find((s) => str(s, 'name') === name);
  const kinds = new Set(['bridge', 'vlan', ...(ports.length === 0 ? ['ethernet'] : [])]);
  const wanDevices = network
    .filter((s) => s['.type'] === 'interface' && (s['.name'] === 'wan' || isWanPort(s['.name'])))
    .map((s) => str(s, 'device'));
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
      ports: s === undefined ? (d?.['bridge-members'] ?? []) : list(s, 'ports'),
      internet: port?.role === 'wan' || wanDevices.includes(name),
    };
  });
}

/** A MAC address a device can have as its own: not a group (multicast) address, and not all zeros. */
export function isUnicastMac(v: string): boolean {
  return isMac(v) && (Number.parseInt(v.slice(0, 2), 16) & 1) === 0 && !/^(00:){5}00$/.test(v);
}

/** A device's own settings: empty is what it has without them. */
export const deviceFormSchema = z
  .object({
    macaddr: z.string(),
    mtu: z.string(),
  })
  .superRefine((f, ctx) => {
    if (f.macaddr !== '' && !isUnicastMac(f.macaddr)) {
      ctx.addIssue({
        code: 'custom',
        path: ['macaddr'],
        message: 'Six pairs of 0–9 and a–f with colons, such as 02:1a:2b:3c:4d:5e; the first pair even.',
      });
    }
    // LuCI's range; no leading zero, as uci reads numbers the way C does (0576 is octal)
    if (f.mtu !== '' && !(/^[1-9]\d{2,3}$/.test(f.mtu) && Number(f.mtu) >= 576 && Number(f.mtu) <= 9200)) {
      ctx.addIssue({ code: 'custom', path: ['mtu'], message: 'A number from 576 to 9200.' });
    }
  });
export type DeviceForm = z.infer<typeof deviceFormSchema>;

export function deviceForm(row: DeviceRow): DeviceForm {
  return { macaddr: row.macaddr ?? '', mtu: row.mtu ?? '' };
}

/**
 * The changes that give the device these settings: its section's two
 * options set or unset (a section added for it when it has none, as LuCI
 * adds one), and a plain device's section dropped when nothing but its name
 * would be left in it.
 */
export function deviceChanges(row: DeviceRow, f: DeviceForm, network: readonly Section[]): Change[] {
  const values = { macaddr: f.macaddr, mtu: f.mtu };
  const s = network.find((x) => x['.name'] === row.section);
  if (s === undefined) {
    const set = Object.fromEntries(Object.entries(values).filter(([, v]) => v !== ''));
    return Object.keys(set).length === 0
      ? []
      : [{ op: 'add', config: 'network', type: 'device', values: { name: row.name, ...set } }];
  }
  const changes = sectionChanges({ config: 'network', type: 'device', name: s['.name'], values }, s);
  const kept = Object.keys(s).filter((k) => !k.startsWith('.') && k !== 'name' && !(k in values));
  return changes.length > 0 && kept.length === 0 && values.macaddr === '' && values.mtu === ''
    ? [{ op: 'delete', config: 'network', section: s['.name'] }]
    : changes;
}
