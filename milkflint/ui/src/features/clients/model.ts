import { tx } from '@/i18n/core';
// What the All devices page says about the devices: how many are online and
// how, what a search found, and what's wrong with an edit (its fixed
// addresses: ./reservations.ts). And a device's name, the same on every page
// that lists devices (All devices, Data usage, Home).
import { z } from 'zod';
import { type Change, type Section, str } from '@/lib/api/uci';
import { listText } from '@/lib/format';
import { portLabel } from '../dashboard/ports';
import { speedErrorText, speedOk } from '../speed-limit';
import type { Device } from './api';
import { type AddressLine, forgetHostChanges, givenName, lineStates, type ReserveContext } from './reservations';

/** What a device without a name is called, wherever devices are listed; its address goes beside or under it. */
export const unnamedDeviceText = (): string => tx('clients', 'device.unnamed');

/** A device's name, or that it has none. */
export const deviceLabel = (name: string | undefined): string => name ?? unnamedDeviceText();

/**
 * A device's name, as All devices finds it: the one you gave it there (its
 * dhcp host section), else the one it sent when it asked for an address,
 * else the router's host hint (its first label). Undefined when none.
 */
export function deviceName(given: string | undefined, lease: string | undefined, hint: string | undefined): string | undefined {
  return [given, lease, hint?.split('.')[0]].find((n) => n !== undefined && n !== '');
}

export interface DeviceCounts {
  known: number;
  online: number;
  unknown?: boolean;
  wifi: number;
  wired: number;
  /** Wi-Fi devices by band, lowest band first */
  bands: { band: string; count: number }[];
}

const BAND_ORDER = ['2.4 GHz', '5 GHz', '6 GHz'];

/** How many devices are online, and how: on Wi-Fi (by band) or wired. */
export function deviceCounts(devices: readonly Pick<Device, 'online' | 'wifi' | 'behind' | 'unknown'>[]): DeviceCounts {
  const bands = new Map<string, number>();
  let online = 0;
  let wifi = 0;
  let wired = 0;
  for (const d of devices) {
    if (!d.online) continue;
    online += 1;
    // one behind a repeater reaches the router over the repeater's Wi-Fi
    const radio = d.wifi ?? d.behind;
    if (radio === undefined) {
      if (d.unknown !== true) wired += 1;
      continue;
    }
    wifi += 1;
    const band = radio.band ?? 'Wi-Fi';
    bands.set(band, (bands.get(band) ?? 0) + 1);
  }
  const rank = (b: string): number => {
    const i = BAND_ORDER.indexOf(b);
    return i === -1 ? BAND_ORDER.length : i;
  };
  return {
    known: devices.length,
    ...(devices.some((d) => d.unknown === true && d.behind === undefined) ? { unknown: true } : {}),
    online,
    wifi,
    wired,
    bands: [...bands].map(([band, count]) => ({ band, count })).sort((a, b) => rank(a.band) - rank(b.band)),
  };
}

/** How it's connected now, in a few words: "5 GHz · Home" ("5 GHz · Home · Cameras" on an extra password), "Wired · LAN 2", "Through hall-repeater", "Offline". */
export function connectionText(d: Pick<Device, 'online' | 'wifi' | 'wired' | 'behind' | 'unknown'>): string {
  if (d.wifi !== undefined)
    return [d.wifi.band ?? 'Wi-Fi', d.wifi.ssid, d.wifi.subnet].filter((x) => x !== undefined && x !== '').join(' · ');
  if (!d.online) return tx('clients', d.unknown === true ? 'connection.unknown' : 'connection.offline');
  if (d.behind !== undefined) return tx('clients', 'connection.through', { name: d.behind.name ?? d.behind.mac });
  if (d.unknown === true) return tx('clients', 'connection.unknownType');
  if (d.wired === undefined) return tx('clients', 'connection.wired');
  // as an access point the internet port is one of the network's ("wan" on the EX5601)
  const role = d.wired.port === 'eth1' || d.wired.port === 'wan' ? 'wan' : 'lan';
  return tx('clients', 'model.wired', { value: portLabel({ role, device: d.wired.port }) });
}

/** Its link's speed in bit/s: the Wi-Fi rate, or its port's; undefined when it isn't known. */
export function linkRate(d: Pick<Device, 'wifi' | 'wired'>): number | undefined {
  if (d.wifi !== undefined) return d.wifi.rate;
  return d.wired === undefined ? undefined : d.wired.speed * 1e6;
}

/** Why a wired device's own link may be slower than its port's. */
export const sharedPortText = (): string => tx('clients', 'model.otherDevicesAreOnThisPortToo');

/** Which devices the list shows: all, those on Wi-Fi now, or those online on a cable (as the answer counts them). */
export type DeviceKind = 'all' | 'wifi' | 'wired';

export function ofKind(d: Pick<Device, 'online' | 'wifi' | 'behind' | 'unknown'>, kind: DeviceKind): boolean {
  if (kind === 'all') return true;
  const wifi = d.wifi !== undefined || (d.online && d.behind !== undefined);
  return kind === 'wifi' ? wifi : d.online && !wifi && d.unknown !== true;
}

/** What the search found that a device's row doesn't show: an IPv6 address, a DUID, or a fixed address on another network. */
export interface HiddenMatch {
  label: 'IPv6' | 'DUID' | 'Fixed';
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
 * when its name, IPv4 address, MAC, Wi-Fi network or the repeater it goes
 * through does (what its row shows), else the IPv6 address, DUID or fixed address (one on another
 * network than the one shown) that does. A MAC or DUID matches however it's
 * written (colons, dashes or neither) and an IPv6 address in full or
 * shortened. Those need four characters or more, so a few digits typed
 * towards an IPv4 address don't find every device by them. Undefined: no
 * match.
 */
export function searchMatch(
  d: Pick<Device, 'name' | 'ip' | 'mac' | 'online' | 'wifi' | 'behind' | 'ipv6' | 'duids' | 'fixed'>,
  query: string,
  vendor?: string,
): 'shown' | HiddenMatch | undefined {
  const q = query.trim().toLowerCase();
  if (q === '') return 'shown';
  const has = (v: string | undefined): boolean => v?.toLowerCase().includes(q) === true;
  const hex = /^[0-9a-f:-]+$/.test(q) && bareHex(q).length >= 4 ? bareHex(q) : undefined;
  const hexHas = (v: string): boolean => hex !== undefined && bareHex(v).includes(hex);
  const through = d.online ? (d.behind?.name ?? d.behind?.mac) : undefined;
  if ([d.name, d.ip, d.mac, d.wifi?.ssid, through, vendor].some(has) || hexHas(d.mac)) return 'shown';
  if (d.online && d.behind !== undefined && d.behind.name === undefined && hexHas(d.behind.mac)) return 'shown';
  if (q.length < 4) return undefined;
  const fixed = d.fixed.find(has);
  if (fixed !== undefined) return { label: 'Fixed', value: fixed };
  const full = fullIpv6(q);
  const v6 = d.ipv6.find((a) => has(a) || (full !== undefined && fullIpv6(a) === full));
  if (v6 !== undefined) return { label: 'IPv6', value: v6 };
  const duid = d.duids.find((x) => has(x) || hexHas(x));
  return duid === undefined ? undefined : { label: 'DUID', value: duid };
}

/** Whether a device matches what's typed in the search (searchMatch, anywhere). */
export function matches(d: Parameters<typeof searchMatch>[0], query: string): boolean {
  return searchMatch(d, query) !== undefined;
}

/** What dnsmasq takes for a setting in a device's line: no address for it, or how long it keeps one. */
const NOT_A_NAME = /^(?:ignore|infinite|\d+[smhdw]?)$/i;

/**
 * A name a device can have: it becomes its local name on the network. A
 * hyphen first is more than untidy: dnsmasq refuses to start with one, and
 * the network is without addresses and names.
 */
export function nameError(name: string): string | undefined {
  if (name === '') return undefined;
  if (!/^[A-Za-z0-9-]{1,63}$/.test(name)) return tx('clients', 'edit.name.error');
  if (name.startsWith('-')) return tx('clients', 'model.startWithALetterOrADigit');
  if (NOT_A_NAME.test(name)) return tx('clients', 'model.theRoutersDHCPServerReadsThisAs');
  return undefined;
}

/**
 * Whether a device can be removed from the list: it isn't online. What
 * keeps it there is the router's memory of it (a lease, a neighbour
 * entry), and its name, fixed addresses and speed limit if it has them.
 */
export const removable = (d: Pick<Device, 'online' | 'unknown'>): boolean => !d.online && d.unknown !== true;

/**
 * The devices "Remove those that have left" takes: offline, with no name
 * or fixed address given here (no host section) and no speed limit.
 * Those are ones you set up, so they stay until removed one by one.
 */
export function leftDevices(
  devices: readonly Pick<Device, 'mac' | 'online' | 'hosts' | 'unknown'>[],
  limited: (mac: string) => boolean,
): string[] {
  return devices.filter((d) => removable(d) && d.hosts.length === 0 && !limited(d.mac)).map((d) => d.mac);
}

/**
 * The UCI changes that go with removing the device `mac`: its host sections
 * (its name, its fixed address on each network; one LuCI gave several MACs
 * only loses this one) and its speed limit's section, where it has them.
 */
export function forgetChanges(mac: string, hosts: readonly Section[], limitSection: string | undefined): Change[] {
  return [
    ...forgetHostChanges(mac, hosts),
    ...(limitSection === undefined ? [] : [{ op: 'delete', config: 'milkflint', section: limitSection } as const]),
  ];
}

/** What a removal's confirm says goes with the device, from what it has: "its name and fixed address". Undefined: nothing but what the router remembers. */
export function forgetWhat(d: Pick<Device, 'hosts' | 'fixed'>, hasLimit: boolean): string | undefined {
  const parts = [
    ...(givenName(d.hosts) !== undefined ? [tx('clients', 'forget.name')] : []),
    ...(d.fixed.length === 1
      ? [tx('clients', 'addresses.fixedAddress2')]
      : d.fixed.length > 1
        ? [tx('clients', 'model.fixedAddresses', { length: String(d.fixed.length) })]
        : []),
    ...(hasLimit ? [tx('clients', 'model.speedLimit')] : []),
    // its section goes with the rest (kept, it would keep the device on the list): it can get an address again
    ...(d.hosts.some((h) => str(h, 'ip') === 'ignore') ? [tx('clients', 'model.luCIsBlockOnGivingItAnAddress')] : []),
  ];
  return parts.length === 0 ? undefined : tx('clients', 'forget.its', { parts: listText(parts) });
}

/** A speed limit as typed in the sheet: '' (none) or Mbit/s, to a tenth, from 0.5 to 10,000 (a subnet's are the same). */
export function speedError(v: string): string | undefined {
  return speedOk(v) ? undefined : speedErrorText();
}

/**
 * The sheet's checks for the device against the router's networks, host
 * sections and other devices: its name, each fixed address (lineStates'
 * errors, on its line's box) and its speed limit. A speed limit is checked
 * once it's changed from what the router has (one set by hand may not fit
 * the boxes' tenths).
 */
export function deviceFormSchema(
  device: Pick<Device, 'mac' | 'now' | 'online'>,
  data: ReserveContext,
  saved?: Pick<DeviceForm, 'downMbit' | 'upMbit'>,
): z.ZodType<DeviceForm, DeviceForm> {
  return deviceFields.superRefine((f, ctx) => {
    const name = nameError(f.name);
    if (name !== undefined) ctx.addIssue({ code: 'custom', path: ['name'], message: name });
    if (f.reserve) {
      lineStates(device.mac, f.lines, data, device).forEach((s, i) => {
        if (s.error !== undefined) ctx.addIssue({ code: 'custom', path: ['lines', i, 'ip'], message: s.error });
      });
    }
    for (const way of ['downMbit', 'upMbit'] as const) {
      const e = f[way] === saved?.[way] ? undefined : speedError(f[way]);
      if (e !== undefined) ctx.addIssue({ code: 'custom', path: [way], message: e });
    }
  });
}

const deviceFields = z.object({
  name: z.string(),
  /** it has fixed addresses: `lines` */
  reserve: z.boolean(),
  /** its fixed addresses, a line each (kept while the switch is off, so turning it back on finds them) */
  lines: z.array(
    z.object({ key: z.string(), section: z.union([z.string(), z.undefined()]), network: z.string(), ip: z.string() }),
  ) satisfies z.ZodType<AddressLine[], AddressLine[]>,
  /** its speed limits, Mbit/s; '' is none that way */
  downMbit: z.string(),
  upMbit: z.string(),
});

export type DeviceForm = z.infer<typeof deviceFields>;
