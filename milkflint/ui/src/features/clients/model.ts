// A device's entry in dhcp: a host section can hold just a name, and only one
// with an address is a reservation. And what the All devices page says about
// them: how many are online and how, and what's wrong with an edit. And a
// device's name, the same on every page that lists devices (All devices,
// Data usage, Home).
import { z } from 'zod';
import { intToIp, ipToInt } from '@/lib/api/network';
import { type Change, list, type Section, str } from '@/lib/api/uci';
import { listText } from '@/lib/format';
import { SPEED_ERROR, speedOk } from '../speed-limit';
import { type Device, type Network, networkOf } from './api';

/** What a device without a name is called, wherever devices are listed; its address goes beside or under it. */
export const UNNAMED_DEVICE = 'Unnamed device';

/** A device's name, or that it has none. */
export const deviceLabel = (name: string | undefined): string => name ?? UNNAMED_DEVICE;

/**
 * A device's name, as All devices finds it: the one you gave it there (its
 * dhcp host section), else the one it sent when it asked for an address,
 * else the router's host hint (its first label). Undefined when none.
 */
export function deviceName(given: string | undefined, lease: string | undefined, hint: string | undefined): string | undefined {
  return [given, lease, hint?.split('.')[0]].find((n) => n !== undefined && n !== '');
}

/** The address reserved for a device; a section that only names it has none. */
export const reservedIp = (host: Section | undefined): string | undefined => str(host, 'ip');

/** The changes for saving the editor; `section` is the device's host section, if it has one. */
export function editChanges(section: string | undefined, mac: string, name: string, reserve: boolean, ip: string): Change[] {
  if (!reserve && name === '') return section === undefined ? [] : [{ op: 'delete', config: 'dhcp', section }];
  const values = { ...(name === '' ? {} : { name }), ...(reserve ? { ip } : {}) };
  if (section === undefined) return [{ op: 'add', config: 'dhcp', type: 'host', values: { mac, dns: '1', ...values } }];
  const changes: Change[] = [{ op: 'set', config: 'dhcp', section, values }];
  const unset = [...(name === '' ? ['name'] : []), ...(reserve ? [] : ['ip'])];
  if (unset.length > 0) changes.push({ op: 'unset', config: 'dhcp', section, options: unset });
  return changes;
}

export interface DeviceCounts {
  known: number;
  online: number;
  wifi: number;
  wired: number;
  /** Wi-Fi devices by band, lowest band first */
  bands: { band: string; count: number }[];
}

const BAND_ORDER = ['2.4 GHz', '5 GHz', '6 GHz'];

/** How many devices are online, and how: on Wi-Fi (by band) or wired. */
export function deviceCounts(devices: readonly Pick<Device, 'online' | 'wifi'>[]): DeviceCounts {
  const bands = new Map<string, number>();
  let online = 0;
  let wifi = 0;
  for (const d of devices) {
    if (!d.online) continue;
    online += 1;
    if (d.wifi === undefined) continue;
    wifi += 1;
    const band = d.wifi.band ?? 'Wi-Fi';
    bands.set(band, (bands.get(band) ?? 0) + 1);
  }
  const rank = (b: string): number => {
    const i = BAND_ORDER.indexOf(b);
    return i === -1 ? BAND_ORDER.length : i;
  };
  return {
    known: devices.length,
    online,
    wifi,
    wired: online - wifi,
    bands: [...bands].map(([band, count]) => ({ band, count })).sort((a, b) => rank(a.band) - rank(b.band)),
  };
}

/** How it's connected now, in a few words: "5 GHz · Home", "Wired", "Offline". */
export function connectionText(d: Pick<Device, 'online' | 'wifi'>): string {
  if (d.wifi !== undefined) return [d.wifi.band ?? 'Wi-Fi', d.wifi.ssid].filter((x) => x !== undefined && x !== '').join(' · ');
  return d.online ? 'Wired' : 'Offline';
}

/** Which devices the list shows: all, those on Wi-Fi now, or those online on a cable (as the answer counts them). */
export type DeviceKind = 'all' | 'wifi' | 'wired';

export function ofKind(d: Pick<Device, 'online' | 'wifi'>, kind: DeviceKind): boolean {
  if (kind === 'all') return true;
  return kind === 'wifi' ? d.wifi !== undefined : d.online && d.wifi === undefined;
}

/** What the search found that a device's row doesn't show. */
export interface HiddenMatch {
  label: 'IPv6' | 'DUID';
  value: string;
}

/** A MAC or DUID as bare hex digits, so "AA-BB-…", "aa:bb:…" and "aabb…" compare the same. */
const bareHex = (s: string): string => s.toLowerCase().replace(/[:-]/g, '');

/** An IPv6 address written out in full (eight groups of four digits), so a shortened one compares the same; undefined when `s` isn't one. */
export function fullIpv6(s: string): string | undefined {
  const a = s.trim().toLowerCase();
  if (!/^[0-9a-f:]+$/.test(a)) return undefined;
  const halves = a.split('::');
  if (halves.length > 2) return undefined;
  const groups = (h: string): string[] => (h === '' ? [] : h.split(':'));
  const head = groups(halves[0] ?? '');
  const tail = groups(halves[1] ?? '');
  const gap = halves.length === 2 ? 8 - head.length - tail.length : 0;
  if (halves.length === 2 && gap < 1) return undefined;
  const all = [...head, ...Array<string>(gap).fill('0'), ...tail];
  if (all.length !== 8 || all.some((g) => !/^[0-9a-f]{1,4}$/.test(g))) return undefined;
  return all.map((g) => g.padStart(4, '0')).join(':');
}

/**
 * Whether a device matches what's typed in the search, and where: 'shown'
 * when its name, IPv4 address, MAC or Wi-Fi network does (what its row
 * shows), else the IPv6 address or DUID that does. A MAC or DUID matches
 * however it's written (colons, dashes or neither) and an IPv6 address in
 * full or shortened. Those two need four characters or more, so a few
 * digits typed towards an IPv4 address don't find every device by them.
 * Undefined: no match.
 */
export function searchMatch(
  d: Pick<Device, 'name' | 'ip' | 'mac' | 'wifi' | 'ipv6' | 'duids'>,
  query: string,
): 'shown' | HiddenMatch | undefined {
  const q = query.trim().toLowerCase();
  if (q === '') return 'shown';
  const has = (v: string | undefined): boolean => v?.toLowerCase().includes(q) === true;
  const hex = /^[0-9a-f:-]+$/.test(q) && bareHex(q).length >= 4 ? bareHex(q) : undefined;
  const hexHas = (v: string): boolean => hex !== undefined && bareHex(v).includes(hex);
  if ([d.name, d.ip, d.mac, d.wifi?.ssid].some(has) || hexHas(d.mac)) return 'shown';
  if (q.length < 4) return undefined;
  const full = fullIpv6(q);
  const v6 = d.ipv6.find((a) => has(a) || (full !== undefined && fullIpv6(a) === full));
  if (v6 !== undefined) return { label: 'IPv6', value: v6 };
  const duid = d.duids.find((x) => has(x) || hexHas(x));
  return duid === undefined ? undefined : { label: 'DUID', value: duid };
}

/** Whether a device matches what's typed in the search (searchMatch, anywhere). */
export function matches(d: Pick<Device, 'name' | 'ip' | 'mac' | 'wifi' | 'ipv6' | 'duids'>, query: string): boolean {
  return searchMatch(d, query) !== undefined;
}

/** A name a device can have: it becomes its local name on the network. */
export function nameError(name: string): string | undefined {
  return name !== '' && !/^[A-Za-z0-9-]{1,63}$/.test(name)
    ? 'Letters, digits and hyphens only (it becomes the device’s local name).'
    : undefined;
}

/** A network as "192.168.1.1/24": the router's address on it and its size. */
const networkText = (n: Network): string => `${n.ip}/${String(n.prefix)}`;

/** "a, b or c". */
const orText = (items: readonly string[]): string =>
  items.length <= 1 ? (items[0] ?? '') : `${items.slice(0, -1).join(', ')} or ${items.at(-1) ?? ''}`;

/** What's wrong with reserving `ip` for the device `mac`, if anything: it must be in one of the networks the router hands addresses out on. */
export function reserveError(
  ip: string,
  mac: string,
  data: { devices: readonly Pick<Device, 'mac' | 'name' | 'reservation'>[]; networks: readonly Network[] },
): string | undefined {
  if (data.networks.some((n) => n.ip === ip)) return 'That’s the router’s own address.';
  if (networkOf(ip, data.networks) === undefined) {
    const nets = data.networks.map(networkText);
    return nets.length === 1
      ? `Use an address in your network (${nets[0] ?? ''}).`
      : `Use an address in one of your networks (${orText(nets)}).`;
  }
  const takenBy = data.devices.find((d) => d.mac !== mac && reservedIp(d.reservation) === ip);
  return takenBy === undefined ? undefined : `Already reserved for ${takenBy.name ?? takenBy.mac}.`;
}

/** "192.168.20.0/24": the network a router address is on. */
function networkAddress(n: Network): string {
  const size = 2 ** (32 - n.prefix);
  return `${intToIp(Math.floor((ipToInt(n.ip) ?? 0) / size) * size)}/${String(n.prefix)}`;
}

/**
 * A word on a reservation for a device online on another network than the
 * address's: dnsmasq gives it only on the address's own network, so it
 * moves once the device joins that one (its Wi-Fi or port). Undefined: no
 * word needed.
 */
export function reserveNote(ip: string, device: Pick<Device, 'ip' | 'online'>, networks: readonly Network[]): string | undefined {
  const to = networkOf(ip, networks);
  const now = device.online ? networkOf(device.ip, networks) : undefined;
  if (to === undefined || now === undefined || to.name === now.name) return undefined;
  return `It’s on ${networkAddress(now)} now: it gets this address once it joins ${networkAddress(to)}.`;
}

/** The device sheet's form: its name, and whether to reserve an address and which. */
export interface DeviceFormData {
  devices: readonly Pick<Device, 'mac' | 'name' | 'reservation'>[];
  networks: readonly Network[];
}

/**
 * Whether a device can be removed from the list: it isn't online. What
 * keeps it there is the router's memory of it (a lease, a neighbour
 * entry), and its name, reserved address and speed limit if it has them.
 */
export const removable = (d: Pick<Device, 'online'>): boolean => !d.online;

/**
 * The devices "Remove those that have left" takes: offline, with no name
 * or reserved address given here (a host section) and no speed limit.
 * Those are ones you set up, so they stay until removed one by one.
 */
export function leftDevices(
  devices: readonly Pick<Device, 'mac' | 'online' | 'reservation'>[],
  limited: (mac: string) => boolean,
): string[] {
  return devices.filter((d) => removable(d) && d.reservation === undefined && !limited(d.mac)).map((d) => d.mac);
}

/**
 * The UCI changes that go with removing the device `mac`: its host section
 * (name, reserved address; one LuCI gave several MACs only loses this one)
 * and its speed limit's section, where it has them.
 */
export function forgetChanges(mac: string, host: Section | undefined, limitSection: string | undefined): Change[] {
  const changes: Change[] = [];
  if (host !== undefined) {
    const others = list(host, 'mac').filter((m) => m.toLowerCase() !== mac.toLowerCase());
    changes.push(
      others.length === 0
        ? { op: 'delete', config: 'dhcp', section: host['.name'] }
        : { op: 'set', config: 'dhcp', section: host['.name'], values: { mac: others } },
    );
  }
  if (limitSection !== undefined) changes.push({ op: 'delete', config: 'milkflint', section: limitSection });
  return changes;
}

/** What a removal's confirm says goes with the device, from what it has: "its name and fixed address". Undefined: nothing but what the router remembers. */
export function forgetWhat(d: Pick<Device, 'reservation'>, hasLimit: boolean): string | undefined {
  const parts = [
    ...(str(d.reservation, 'name') !== undefined ? ['name'] : []),
    ...(reservedIp(d.reservation) !== undefined ? ['fixed address'] : []),
    ...(hasLimit ? ['speed limit'] : []),
  ];
  return parts.length === 0 ? undefined : `its ${listText(parts)}`;
}

/** A speed limit as typed in the sheet: '' (none) or Mbit/s, to a tenth, from 0.5 to 10,000 (a subnet's are the same). */
export function speedError(v: string): string | undefined {
  return speedOk(v) ? undefined : SPEED_ERROR;
}

/**
 * The sheet's checks for the device `mac` against the router's other
 * devices and network. A speed limit is checked once it's changed from
 * what the router has (one set by hand may not fit the boxes' tenths).
 */
export function deviceFormSchema(
  mac: string,
  data: DeviceFormData,
  saved?: Pick<DeviceForm, 'downMbit' | 'upMbit'>,
): z.ZodType<DeviceForm, DeviceForm> {
  return deviceFields.superRefine((f, ctx) => {
    const name = nameError(f.name);
    if (name !== undefined) ctx.addIssue({ code: 'custom', path: ['name'], message: name });
    const ip = f.reserve ? reserveError(f.ip, mac, data) : undefined;
    if (ip !== undefined) ctx.addIssue({ code: 'custom', path: ['ip'], message: ip });
    for (const way of ['downMbit', 'upMbit'] as const) {
      const e = f[way] === saved?.[way] ? undefined : speedError(f[way]);
      if (e !== undefined) ctx.addIssue({ code: 'custom', path: [way], message: e });
    }
  });
}

const deviceFields = z.object({
  name: z.string(),
  reserve: z.boolean(),
  ip: z.string(),
  /** its speed limits, Mbit/s; '' is none that way */
  downMbit: z.string(),
  upMbit: z.string(),
});

export type DeviceForm = z.infer<typeof deviceFields>;
