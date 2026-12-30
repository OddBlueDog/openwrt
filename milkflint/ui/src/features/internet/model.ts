import { tx } from '@/i18n/core';
// The Internet page's settings and the UCI changes that make them: each WAN
// interface (`wan`, Multi-WAN port uplinks like `mfwan_lan1`/`mfwan_lan3`, or
// LuCI-created `wan2`), its provider VLAN as an 802.1q device, its IPv6
// companion (`wan6` / `<iface>6`), and Smart Queue's queue where applicable.
import { z } from 'zod';
import { bool, type Change, list, type Section, str } from '@/lib/api/uci';
import { plannedLinks, sharesLinks } from '@/lib/api/uplinks';
import { addressListError, ipv4Error, isIpv4 } from '@/lib/schemas';
import { connectionKind, linkNames } from '../multi-wan/link-name';
import { label as multiWanLabel } from '../multi-wan/model';
import { isWanPort, wanZone } from '../multi-wan/sections';
import { isLineQueue, pppoeDevice, queueMove } from '../sqm/model';
import { BACKUP } from '../usb-internet/backup';
import { isUsbInterface, MARK, netDevice, USB_ONLY, usbErrors, usbFields, usbForm, usbValues } from '../usb-internet/model';
import { fromStored, toStored } from './client-id';

const internetFields = z.object({
  ...usbFields.shape,
  /** Logical UCI interface name ('wan', 'mfwan_lan1', 'mfwan_lan3', 'wan2', ...); defaults to 'wan'. */
  iface: z.string().optional(),
  pppname: z.string().optional(),
  /** Companion IPv6 interface name ('wan6', 'mfwan_lan16', 'wan26', ...); defaults to 'wan6' / `<iface>6`. */
  ipv6Iface: z.string().optional(),
  /** Firewall wan zone UCI section name, used when adding a new secondary IPv6 companion to the wan zone. */
  wanZoneSection: z.string().optional(),
  /** Current network list of the firewall wan zone. */
  wanZoneNetworks: z.array(z.string()).optional(),
  /** True when another network interface shares `vlanSection`, so clearing VLAN must not delete it. */
  sharedVlan: z.boolean().optional(),
  /** Existing 802.1q devices keyed by port and tag. LuCI can name them freely. */
  existingVlans: z.record(z.string(), z.object({ name: z.string(), section: z.string() })).optional(),
  /** True when this section is a Multi-WAN auto-created bare port (`mf_managed=1` on `mfwan_lan*`). */
  managedWanPort: z.boolean().optional(),
  /** Existing `mf_metric` / `metric` metadata when handing a managed port over to user-owned status. */
  managedPortMetric: z.string().optional(),
  /** True when `mwan3.<iface>` currently stores `mf_port` (cleared on handoff so Multi-WAN has zero drift). */
  mwan3HasPort: z.boolean().optional(),
  /** netifd's protocol, or 'usb' for a modem or phone (../usb-internet). */
  proto: z.string(),
  username: z.string(),
  password: z.string(),
  ipaddr: z.string(),
  netmask: z.string(),
  gateway: z.string(),
  /** Static IP only: the provider's DNS servers. Everything else: the DNS page. */
  staticDns: z.string(),
  ipv6: z.boolean(),
  wan6Exists: z.boolean(),
  /** The companion interface is turned off, which PPPoE's own IPv6 option may not agree with. */
  wan6Disabled: z.boolean().optional(),
  /** Companion IPv6 interface's device: '@wan'/'@<iface>' follows the connection (PPPoE's link), anything else is a port. */
  wan6Device: z.string(),
  /** The WAN port, under any VLAN. */
  port: z.string(),
  /** The provider's VLAN ID, '' for none. */
  vlan: z.string(),
  /** The 802.1q device section the VLAN is, when it has one. */
  vlanSection: z.union([z.string(), z.undefined()]),
  clientIdMode: z.enum(['text', 'hex']),
  clientId: z.string(),
  /** Smart Queue's queue for this connection, as sqm has it (../sqm/model.ts); undefined: none, or no sqm. Not edited here. */
  sqmQueue: z.union([z.custom<Section>(), z.undefined()]),
  /** The USB port is Multi-WAN's second connection already (../usb-internet/backup.ts). Not edited here. */
  usbBackup: z.boolean(),
  /** Link type Multi-WAN is monitoring, or '' when it doesn't use this connection. */
  multiWanKind: z.enum(['', 'plain', 'ipv4', 'ipv6']),
});

export type InternetForm = z.infer<typeof internetFields>;

export type WanRole = 'primary' | 'backup' | 'balanced';

export interface InternetConnection {
  /** Logical UCI interface name ('wan', 'mfwan_lan1', 'mfwan_lan3', 'wan2', ...). */
  iface: string;
  /** Companion IPv6 UCI interface name ('wan6', 'mfwan_lan16', ...). */
  ipv6Iface: string;
  /** Human-readable name ('WAN', 'LAN 1', 'LAN 3', 'wan2'). */
  label: string;
  /** Role in active Multi-WAN, if Multi-WAN is enabled and tracks this link. */
  role: WanRole | undefined;
  /** Whether the USB modem / phone mode is available on this connection (`wan` only). */
  canUsb: boolean;
  form: InternetForm;
}

export interface InternetData {
  connections: InternetConnection[];
  multiWan: boolean;
}

const ifaceOf = (f: Pick<InternetForm, 'iface'>): string => f.iface ?? 'wan';
const ipv6IfaceOf = (f: Pick<InternetForm, 'iface' | 'ipv6Iface'>): string => {
  if (f.ipv6Iface !== undefined && f.ipv6Iface !== '') return f.ipv6Iface;
  const iface = ifaceOf(f);
  return iface === 'wan' ? 'wan6' : `${iface}6`;
};

/**
 * A WAN's device as a port and a VLAN ID: an 802.1q device section by that
 * name (LuCI's way, and this page's), or a name like eth1.911 / lan3.35, which
 * netifd makes into a VLAN device by itself.
 */
export function wanPort(sections: Section[], device: string): Pick<InternetForm, 'port' | 'vlan' | 'vlanSection'> {
  const vlanDev = sections.find((s) => s['.type'] === 'device' && str(s, 'type') === '8021q' && str(s, 'name') === device);
  if (vlanDev !== undefined)
    return { port: str(vlanDev, 'ifname') ?? device, vlan: str(vlanDev, 'vid') ?? '', vlanSection: vlanDev['.name'] };
  const m = /^(.+)\.(\d+)$/.exec(device);
  return m?.[1] !== undefined && m[2] !== undefined
    ? { port: m[1], vlan: m[2], vlanSection: undefined }
    : { port: device, vlan: '', vlanSection: undefined };
}

export function clientIdForm(raw: string): Pick<InternetForm, 'clientIdMode' | 'clientId'> {
  const { mode, value } = fromStored(raw);
  return { clientIdMode: mode, clientId: value };
}

/** The form's checks: what each connection type needs, the VLAN ID and the client ID. */
export const internetFormSchema = internetFields.superRefine((f, ctx) => {
  const e: Partial<Record<keyof InternetForm, string | undefined>> = {};
  if (f.proto === 'pppoe' && f.username === '') e.username = tx('internet', 'validate.username');
  if (f.proto === 'static') {
    e.ipaddr = ipv4Error(f.ipaddr, tx('internet', 'validate.ipaddr'));
    e.netmask = ipv4Error(f.netmask, tx('internet', 'validate.netmask'));
    e.gateway = ipv4Error(f.gateway, tx('internet', 'validate.gateway'));
    const servers = f.staticDns.split(/[\s,]+/).filter((s) => s !== '');
    const dnsMessage = tx('internet', 'validate.staticDns');
    e.staticDns = servers.length === 0 ? dnsMessage : addressListError(servers, isIpv4, dnsMessage);
  }
  // hidden while the connection is over USB, which doesn't use it
  if (f.proto !== 'usb' && f.vlan !== '') {
    if (!(/^\d{1,4}$/.test(f.vlan) && Number(f.vlan) >= 1 && Number(f.vlan) <= 4094)) {
      e.vlan = tx('internet', 'validate.vlan');
    } else if (f.port.trim() === '') {
      e.vlan = tx('internet', 'validate.vlanPort');
    }
  }
  if (f.proto === 'dhcp' && toStored(f.clientIdMode, f.clientId) === undefined) {
    e.clientId = f.clientIdMode === 'hex' ? tx('internet', 'validate.clientId.hex') : tx('internet', 'validate.clientId.tooLong');
  }
  if (f.proto === 'usb') {
    Object.assign(e, usbErrors(f));
    if (f.usbBackup) e.proto = tx('internet', 'validate.usbBackup');
  }
  if (f.multiWanKind !== '' && f.multiWanKind !== (f.proto === 'usb' ? connectionKind(f) : 'plain'))
    e.proto = tx('internet', 'validate.multiWan');
  for (const [path, message] of Object.entries(e))
    if (message !== undefined) ctx.addIssue({ code: 'custom', path: [path], message });
});

const vlanKey = (f: InternetForm): string => `${f.port}.${f.vlan}`;
const cableDevice = (f: InternetForm): string => (f.vlan === '' ? f.port : (f.existingVlans?.[vlanKey(f)]?.name ?? vlanKey(f)));

/** An interface's options set and unset; nothing at all when there are none. */
const writes = (section: string, values: Record<string, string | string[]>, options: string[]): Change[] => [
  ...(Object.keys(values).length === 0 ? [] : [{ op: 'set' as const, config: 'network', section, values }]),
  ...(options.length === 0 ? [] : [{ op: 'unset' as const, config: 'network', section, options }]),
];

/**
 * wan on the USB port. The cable's port and VLAN, as saved, are kept aside
 * (mf_port) for going back. A modem brings its own IPv6 interface up, so wan6
 * rests, and whether IPv6 was off is kept too (mf_ipv6); a phone is plain
 * DHCP, which wan6 follows.
 */
function usbChanges(f: InternetForm, before: InternetForm): Change[] {
  const iface = ifaceOf(f);
  const ipv6Iface = ipv6IfaceOf(f);
  const ref = `@${iface}`;
  // for something else than it was: everything is written. Otherwise only what was edited.
  const fresh = before.proto !== 'usb' || f.usbKind !== before.usbKind;
  const old = fresh ? {} : usbValues(before);
  const set: Record<string, string | string[]> = fresh ? { mf_port: cableDevice(before) } : {};
  const unset = fresh ? ['ipaddr', 'netmask', 'gateway', 'dns', 'peerdns', 'ipv6'] : [];
  for (const [option, value] of Object.entries(usbValues(f))) {
    if (option in old && value === old[option]) continue;
    if (value === undefined) unset.push(option);
    else set[option] = value;
  }
  // the router keeps a QMI modem from roaming, or lets it, only on an interface with the mark
  if (f.usbKind === 'qmi' && f.roaming !== before.roaming) set[MARK] = '1';
  const phone = f.usbKind === 'phone';
  const ipv6Edited = fresh || f.ipv6 !== before.ipv6;
  if (ipv6Edited) {
    if (!phone && !f.ipv6) set['mf_ipv6'] = '0';
    else unset.push('mf_ipv6');
  }
  const changes = writes(iface, set, unset);
  if (!ipv6Edited) return [...changes, ...queueChanges(f, before)];
  const wan6 = { device: phone ? ref : f.wan6Device, disabled: phone && f.ipv6 ? '0' : '1' };
  if (f.wan6Exists) changes.push({ op: 'set', config: 'network', section: ipv6Iface, values: wan6 });
  else if (phone && f.ipv6) {
    changes.push({ op: 'add', config: 'network', type: 'interface', name: ipv6Iface, values: { device: ref, proto: 'dhcpv6' } });
    if (f.wanZoneSection !== undefined && f.wanZoneNetworks !== undefined && !f.wanZoneNetworks.includes(ipv6Iface)) {
      changes.push({
        op: 'set',
        config: 'firewall',
        section: f.wanZoneSection,
        values: { network: [...f.wanZoneNetworks, ipv6Iface] },
      });
    }
  }
  return [...changes, ...queueChanges(f, before)];
}

/**
 * The changes that make `before` into `f`. Only what was edited is written:
 * LuCI and the other pages can have set the rest. Another protocol is
 * written whole, and what the old one had goes.
 */
export function toChanges(f: InternetForm, before: InternetForm): Change[] {
  if (f.proto === 'usb') return usbChanges(f, before);
  const iface = ifaceOf(f);
  const ipv6Iface = ipv6IfaceOf(f);
  const ref = `@${iface}`;
  // off the USB port again: everything it added goes, and the cable's device is back
  const fromUsb = before.proto === 'usb';
  const protoChanged = f.proto !== before.proto;
  const edited = (...keys: (keyof InternetForm)[]): boolean => protoChanged || keys.some((k) => f[k] !== before[k]);
  const values: Record<string, string | string[]> = protoChanged ? { proto: f.proto } : {};
  const unset: string[] = fromUsb ? [...USB_ONLY] : [];
  if (f.proto === 'pppoe') {
    if (edited('username')) values['username'] = f.username;
    if (edited('password')) values['password'] = f.password;
    // Keep a custom LuCI session name. The default for mfwan_lanN loses N at IFNAMSIZ.
    if (isWanPort(iface) && (before.pppname ?? '') === '') values['pppname'] = pppoeDevice(iface);
  } else if (protoChanged) unset.push('username', 'password');
  if (f.proto === 'static') {
    // the form's netmask can be the usual one, not in the config yet
    if (edited('ipaddr', 'netmask')) {
      values['ipaddr'] = f.ipaddr;
      values['netmask'] = f.netmask;
    }
    if (edited('gateway')) values['gateway'] = f.gateway;
  } else if (protoChanged) unset.push('ipaddr', 'netmask', 'gateway');

  // with DHCP or PPPoE the provider's DNS servers are used, unless the DNS page chooses others
  if (f.proto === 'static') {
    if (edited('staticDns')) {
      values['dns'] = f.staticDns.split(/[\s,]+/).filter((s) => s !== '');
      values['peerdns'] = '0';
    }
  } else if (protoChanged) unset.push('dns', 'peerdns');

  // only when it was edited: a value OpenWrt can't use stays as it was until then
  if (f.clientId !== before.clientId || f.clientIdMode !== before.clientIdMode) {
    const clientid = toStored(f.clientIdMode, f.clientId);
    if (clientid === '') unset.push('clientid');
    else if (clientid !== undefined) {
      values['clientid'] = clientid;
      // 25.12's sendclientid can swap it for a generated ID; unset means "auto", which sends this one
      unset.push('sendclientid');
    }
  }

  const changes: Change[] = [];
  // The provider's VLAN: a standard LuCI-compatible 802.1q device on the WAN
  // port, which `<iface>` (and its IPv6 sibling on the port) then uses; none
  // puts them back on the port itself.
  const device = cableDevice(f);
  if (fromUsb) values['device'] = device;
  if (f.vlan !== before.vlan) {
    const owned = before.sharedVlan === true ? undefined : before.vlanSection;
    if (f.vlan === '' || before.existingVlans?.[vlanKey(f)] !== undefined) {
      if (owned !== undefined) changes.push({ op: 'delete', config: 'network', section: owned });
    } else {
      const vlanDev = { type: '8021q', ifname: f.port, vid: f.vlan, name: device };
      if (owned !== undefined) {
        changes.push({ op: 'set', config: 'network', section: owned, values: vlanDev });
      } else {
        const name = `${iface}_vlan`;
        const taken = Object.values(before.existingVlans ?? {}).some((s) => s.section === name);
        changes.push({ op: 'add', config: 'network', type: 'device', ...(taken ? {} : { name }), values: vlanDev });
      }
    }
    values['device'] = device;
  }

  // PPPoE's IPv6 as OpenWrt sets it up: the link asks for IPv6 (ipv6 1, not
  // auto, which would add an interface of its own), and `<ipv6Iface>` runs
  // DHCPv6 on it (`@<iface>`), so the IPv6 switch, IPv6 page and status stay
  // consistent. Leaving PPPoE puts `<ipv6Iface>` back on the port/VLAN, and
  // one that was on the port goes with it to another VLAN.
  let wan6Device = f.wan6Device;
  if (f.proto === 'pppoe' && edited('ipv6')) {
    values['ipv6'] = f.ipv6 ? '1' : '0';
    wan6Device = ref;
  } else if (fromUsb || (protoChanged && before.proto === 'pppoe') || wan6Device === cableDevice(before)) wan6Device = device;
  if (f.proto !== 'pppoe' && protoChanged) unset.push('ipv6');

  // Handing off a Multi-WAN auto-managed port (`mfwan_lan*`, bare DHCP) once the
  // user customises its VLAN, protocol, IPv6 companion, or DHCP client ID: clear
  // `mf_managed`/`mf_bridge` (and `mwan3.<iface>.mf_port`) and record `mf_metric`
  // so Multi-WAN treats it as a user-owned WAN link with zero drift and never
  // deletes it (which would lose settings or orphan `<iface>6` on `@<iface>`).
  const customisingManagedPort =
    before.managedWanPort === true &&
    (f.proto !== 'dhcp' || f.vlan !== '' || f.ipv6 || f.clientId !== before.clientId || f.clientIdMode !== before.clientIdMode);
  if (customisingManagedPort) {
    unset.push('mf_managed', 'mf_bridge');
    if (before.managedPortMetric !== undefined) values['mf_metric'] = before.managedPortMetric;
  }

  changes.push(...writes(iface, values, unset));
  if (customisingManagedPort && before.mwan3HasPort === true) {
    changes.push({ op: 'unset', config: 'mwan3', section: iface, options: ['mf_port'] });
  }
  if (f.wan6Exists) {
    const wan6: Record<string, string> = {};
    if (wan6Device !== before.wan6Device) wan6['device'] = wan6Device;
    if (fromUsb || f.ipv6 !== before.ipv6 || (protoChanged && f.wan6Disabled === f.ipv6)) wan6['disabled'] = f.ipv6 ? '0' : '1';
    if (Object.keys(wan6).length > 0) changes.push({ op: 'set', config: 'network', section: ipv6Iface, values: wan6 });
  } else if (f.ipv6 && edited('ipv6')) {
    changes.push({ op: 'add', config: 'network', type: 'interface', name: ipv6Iface, values: { device: ref, proto: 'dhcpv6' } });
    if (f.wanZoneSection !== undefined && f.wanZoneNetworks !== undefined && !f.wanZoneNetworks.includes(ipv6Iface)) {
      changes.push({
        op: 'set',
        config: 'firewall',
        section: f.wanZoneSection,
        values: { network: [...f.wanZoneNetworks, ipv6Iface] },
      });
    }
  }
  return [...changes, ...queueChanges(f, before)];
}

/** The device a queue for this internet connection goes on. */
const queueDevice = (f: InternetForm): string =>
  f.proto === 'usb' ? netDevice(f) : f.proto === 'pppoe' ? (f.pppname ?? pppoeDevice(ifaceOf(f))) : f.port;

/** Match one connection, including a queue saved with its old long PPPoE name. */
function ownsQueue(f: InternetForm, device: string | undefined): boolean {
  if (device === undefined || device === '') return false;
  if (f.proto === 'usb') return device === netDevice(f);
  return (
    device === f.port ||
    device === cableDevice(f) ||
    device === queueDevice(f) ||
    (f.proto === 'pppoe' && device === `pppoe-${ifaceOf(f)}`)
  );
}

/**
 * Where Smart Queue's queue goes with these changes; undefined: it stays.
 * It goes with PPPoE: onto the session's own device, where CAKE reads the
 * packets inside it (on the port it sees only PPPoE frames), and back onto
 * the port without it. It goes with a modem or phone too. A queue on any
 * other device than the connection's stays.
 */
export function sqmQueueTo(f: InternetForm, before: InternetForm): string | undefined {
  if (before.sqmQueue === undefined) return undefined;
  const on = str(before.sqmQueue, 'interface');
  const to = queueDevice(f);
  if (to === queueDevice(before)) {
    if (f.proto === 'pppoe' && isWanPort(ifaceOf(f)) && on === `pppoe-${ifaceOf(f)}` && on !== to) return to;
    // A queue specifically placed on a WAN VLAN device (e.g. eth1.40) must follow
    // when that VLAN is changed or removed, so it is never left on a deleted device.
    if (before.vlan !== '' && f.vlan !== before.vlan && on === cableDevice(before)) {
      const next = cableDevice(f);
      return next !== on ? next : undefined;
    }
    return undefined;
  }
  return ownsQueue(before, on) && on !== to ? to : undefined;
}

/**
 * Whether Smart Queue turns off with these changes: its speeds are the line's
 * they were set for, and a cable's and a mobile connection's have nothing to
 * do with each other.
 */
export function sqmQueueStops(f: InternetForm, before: InternetForm): boolean {
  const usb = f.proto === 'usb' || before.proto === 'usb';
  return usb && bool(before.sqmQueue, 'enabled') && sqmQueueTo(f, before) !== undefined;
}

function queueChanges(f: InternetForm, before: InternetForm): Change[] {
  const queue = before.sqmQueue;
  const to = sqmQueueTo(f, before);
  if (queue === undefined || to === undefined) return [];
  const values = { ...queueMove(queue, to), ...(sqmQueueStops(f, before) && { enabled: '0' }) };
  return [{ op: 'set', config: 'sqm', section: queue['.name'], values }];
}

// ---- Multi-WAN connection discovery ----

function isIpv6OnlySection(s: Section): boolean {
  const proto = str(s, 'proto') ?? '';
  if (['dhcpv6', '6in4', '6rd', 'dslite'].includes(proto)) return true;
  const name = s['.name'];
  return (
    name === 'wan6' ||
    name.endsWith('_6') ||
    (name.endsWith('6') && !isWanPort(name) && !['dhcp', 'static', 'pppoe'].includes(proto))
  );
}

/** Find the companion IPv6 UCI section for an IPv4 WAN interface, if one exists. */
function findIpv6Companion(sections: readonly Section[], iface: string): { name: string; section: Section | undefined } {
  const candidates = [`${iface}6`, `${iface}_6`, ...(iface === 'wan' ? [] : [`${iface}_v6`])];
  for (const name of candidates) {
    const found = sections.find((s) => s['.type'] === 'interface' && s['.name'] === name);
    if (found !== undefined) return { name, section: found };
  }
  return { name: candidates[0] ?? `${iface}6`, section: undefined };
}

/** What Multi-WAN expects of `iface` ('' when it doesn't watch it): `savedUsb` as saved, for a connection over USB. */
function multiWanKindFor(
  mwan3: readonly Section[],
  iface: string,
  savedUsb: ReturnType<typeof usbForm> | undefined,
): InternetForm['multiWanKind'] {
  const globals = mwan3.find((s) => s['.name'] === 'globals');
  if (!bool(globals, 'enabled')) return '';
  const names = linkNames(iface);
  const tracked = mwan3.some((s) => s['.type'] === 'interface' && bool(s, 'mf_managed') && names.includes(s['.name']));
  if (!tracked) return '';
  return savedUsb === undefined ? 'plain' : connectionKind(savedUsb);
}

export interface InternetSources {
  network: Section[];
  firewall: Section[];
  mwan3: Section[];
  sqm?: Section[] | undefined;
  boardWanPort: string;
}

/**
 * Build the list of configurable WAN connections from UCI configs.
 * Pure so unit tests cover single-WAN, dual-WAN, inverted dual-WAN, lan3/lan4,
 * LuCI-created `wan2`, and shared 802.1q devices directly.
 */
export function internetConnectionsFrom(src: InternetSources): InternetData {
  const { network, firewall, mwan3, sqm, boardWanPort } = src;
  const zone = wanZone(firewall);
  const zoneNets = list(zone, 'network');

  // Inspect Multi-WAN plan for ordering and primary/backup/balanced roles.
  let multiWan = false;
  const linkRank = new Map<string, number>();
  const linkRole = new Map<string, WanRole>();
  if (mwan3.length > 0) {
    const links = plannedLinks({ mwan3, network, firewall, ports: [] }).filter((l) => l.family === 'ipv4');
    multiWan = links.length > 1;
    if (multiWan) {
      const top = Math.min(...links.map((l) => l.tier));
      const first = sharesLinks(links, 'ipv4') ? 'balanced' : 'primary';
      [...links]
        .sort((a, b) => a.tier - b.tier)
        .forEach(({ name, tier }, i) => {
          const base = name.replace(/_4$/, '');
          linkRank.set(base, i);
          linkRole.set(base, tier === top ? first : 'backup');
        });
    }
  }

  const mwanV4Ifaces = new Set(
    mwan3.filter((s) => s['.type'] === 'interface' && str(s, 'family') !== 'ipv6').map((s) => s['.name'].replace(/_4$/, '')),
  );

  const existingVlans: NonNullable<InternetForm['existingVlans']> = {};
  for (const s of network) {
    if (s['.type'] === 'device' && str(s, 'type') === '8021q') {
      const name = str(s, 'name');
      const port = str(s, 'ifname');
      const vid = str(s, 'vid');
      if (name !== undefined && port !== undefined && vid !== undefined)
        existingVlans[`${port}.${vid}`] ??= { name, section: s['.name'] };
    }
  }

  // Discover configurable IPv4 WAN interfaces: always `wan`, plus any WAN-zone / mfwan_lan* / mwan3 interfaces.
  const ifaceNames: string[] = ['wan'];
  for (const s of network) {
    if (s['.type'] !== 'interface') continue;
    const name = s['.name'];
    if (name === 'wan' || name === BACKUP || ['lan', 'loopback', 'globals'].includes(name)) continue;
    const proto = str(s, 'proto') ?? '';
    if (['none', 'wireguard', 'amneziawg'].includes(proto) || isIpv6OnlySection(s)) continue;
    if (isWanPort(name) || zoneNets.includes(name) || mwanV4Ifaces.has(name)) {
      if (!ifaceNames.includes(name)) ifaceNames.push(name);
    }
  }

  const orderedNames = [...ifaceNames].sort((a, b) => {
    if (multiWan) {
      const ra = linkRank.get(a) ?? (a === 'wan' ? 1000 : 2000);
      const rb = linkRank.get(b) ?? (b === 'wan' ? 1000 : 2000);
      if (ra !== rb) return ra - rb;
    }
    return ifaceNames.indexOf(a) - ifaceNames.indexOf(b);
  });

  const usbBackup = network.some((s) => s['.name'] === BACKUP);

  const connections: InternetConnection[] = orderedNames.map((iface) => {
    const sec = network.find((s) => s['.type'] === 'interface' && s['.name'] === iface);
    const companion = findIpv6Companion(network, iface);
    const wan6 = companion.section;
    const dns = list(sec, 'dns');
    const usb = iface === 'wan' && isUsbInterface(sec);
    const fallbackPort = iface === 'wan' ? boardWanPort : isWanPort(iface) ? iface.slice('mfwan_'.length) : '';
    const device = usb ? (str(sec, 'mf_port') ?? boardWanPort) : (str(sec, 'device') ?? fallbackPort);
    const savedUsb = usbForm(sec, null);
    const portInfo = wanPort(network, device);
    const sharedVlan =
      portInfo.vlanSection !== undefined &&
      network.some(
        (other) =>
          other['.type'] === 'interface' &&
          other['.name'] !== iface &&
          other['.name'] !== companion.name &&
          str(other, 'device') === device,
      );

    const mwanSec = mwan3.find((s) => s['.type'] === 'interface' && s['.name'] === iface);
    const managedWanPort =
      sec !== undefined &&
      bool(sec, 'mf_managed') &&
      isWanPort(iface) &&
      str(sec, 'proto') === 'dhcp' &&
      /^lan\d+$/.test(str(sec, 'device') ?? '');
    const pppname = str(sec, 'pppname');
    // PPPoE without the option, or on auto, gets IPv6 by itself: netifd adds an interface for it
    const pppIpv6 = str(sec, 'proto') === 'pppoe' ? (str(sec, 'ipv6') ?? 'auto') : undefined;
    const wan6Disabled = bool(wan6, 'disabled');
    const form: InternetForm = {
      ...savedUsb,
      pppname: pppname === '' ? undefined : pppname,
      iface,
      ipv6Iface: companion.name,
      wanZoneSection: zone?.['.name'],
      wanZoneNetworks: zone === undefined ? undefined : zoneNets,
      sharedVlan,
      existingVlans,
      managedWanPort,
      managedPortMetric: managedWanPort && str(sec, 'mf_metric') === undefined ? (str(sec, 'metric') ?? 'unset') : undefined,
      mwan3HasPort: managedWanPort && str(mwanSec, 'mf_port') !== undefined,
      proto: usb ? 'usb' : (str(sec, 'proto') ?? 'dhcp'),
      username: str(sec, 'username') ?? '',
      password: str(sec, 'password') ?? '',
      ipaddr: str(sec, 'ipaddr') ?? '',
      netmask: str(sec, 'netmask') ?? '255.255.255.0',
      gateway: str(sec, 'gateway') ?? '',
      staticDns: dns.join(', '),
      ipv6:
        usb && str(sec, 'proto') !== 'dhcp'
          ? bool(sec, 'mf_ipv6', true)
          : pppIpv6 === 'auto' || (pppIpv6 !== '0' && wan6 !== undefined && !wan6Disabled),
      wan6Exists: wan6 !== undefined,
      wan6Disabled,
      wan6Device: str(wan6, 'device') ?? device,
      ...portInfo,
      ...clientIdForm(str(sec, 'clientid') ?? ''),
      sqmQueue: undefined,
      usbBackup: iface === 'wan' ? usbBackup : false,
      multiWanKind: multiWanKindFor(mwan3, iface, usb ? savedUsb : undefined),
    };
    form.sqmQueue = sqm?.find((q) => isLineQueue(q) && ownsQueue(form, str(q, 'interface')));

    return {
      iface,
      ipv6Iface: companion.name,
      label: multiWanLabel({ name: iface }),
      role: linkRole.get(iface),
      canUsb: iface === 'wan',
      form,
    };
  });

  return { connections, multiWan };
}
