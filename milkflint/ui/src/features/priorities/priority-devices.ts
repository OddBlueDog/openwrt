import { tx } from '@/i18n/core';
import { z } from 'zod';
import type { AddressName } from '@/lib/api/names';
import { isIpv4, isMac } from '@/lib/schemas';

export interface PriorityDevice {
  mac: string;
  name: string | undefined;
  ips: string[];
  /** a Wi-Fi repeater's: those of `ips` another device behind it has the lease of */
  leasedTo?: Map<string, NonNullable<AddressName['leasedTo']>>;
}

const ipv6 = z.ipv6();
const subnet = z.union([z.cidrv4(), z.cidrv6()]);
export const anyDevice = 'any';

export function isSubnet(value: string): boolean {
  return subnet.safeParse(value).success;
}

export function isSourceAddress(value: string): boolean {
  return isIpv4(value) || isMac(value) || ipv6.safeParse(value).success || isSubnet(value);
}

// The router masks host bits. Deduplicate sources using that same network,
// including compressed IPv6 spellings and /32 or /128 single-host prefixes.
function subnetKey(value: string): string {
  const [ip = '', mask] = value.split('/');
  const bits = Number(mask);
  const v6 = ip.includes(':');
  const width = v6 ? 16 : 8;
  const base = v6 ? 16 : 10;
  const sep = v6 ? ':' : '.';
  let parts = ip.split(sep);
  if (v6) {
    const [left = '', right] = deviceKey(ip).split('::');
    const head = left === '' ? [] : left.split(':');
    const tail = right === undefined || right === '' ? [] : right.split(':');
    parts = [...head, ...Array<string>(8 - head.length - tail.length).fill('0'), ...tail];
  }
  const network = parts
    .map((part, i) => {
      const step = 2 ** Math.min(width, Math.max(0, (i + 1) * width - bits));
      return (Math.floor(Number.parseInt(part, base) / step) * step).toString(base);
    })
    .join(sep);
  return deviceKey(network) + (bits === parts.length * width ? '' : '/' + String(bits));
}

// IPv6 spellings such as fd00:0::1 and fd00::1 must select the same address.
export function deviceKey(value: string): string {
  const s = value.trim().toLowerCase();
  if (s.includes('/') && isSubnet(s)) return subnetKey(s);
  const mac = s.replaceAll('-', ':');
  if (isMac(mac)) return mac;
  if (ipv6.safeParse(s).success && URL.canParse('http://[' + s + ']/'))
    return new URL('http://[' + s + ']/').hostname.slice(1, -1);
  return s;
}

/** One checkbox per device, including devices known only by IPv6. */
export function priorityDevices(addresses: ReadonlyMap<string, AddressName>): PriorityDevice[] {
  const known = new Map<string, PriorityDevice>();
  for (const [ip, info] of addresses) {
    if (info.mac === undefined || !isMac(info.mac)) continue;
    const mac = info.mac.toLowerCase();
    const d: PriorityDevice = known.get(mac) ?? { mac, name: info.name, ips: [] };
    d.name ??= info.name;
    const address = deviceKey(ip);
    if (!d.ips.includes(address)) d.ips.push(address);
    if (info.leasedTo !== undefined) d.leasedTo = new Map([...(d.leasedTo ?? []), [address, info.leasedTo]]);
    known.set(mac, d);
  }
  for (const d of known.values()) d.ips.sort((a, b) => Number(isIpv4(b)) - Number(isIpv4(a)));
  return [...known.values()].sort((a, b) =>
    a.name === undefined && b.name !== undefined
      ? 1
      : a.name !== undefined && b.name === undefined
        ? -1
        : (a.name ?? a.mac).localeCompare(b.name ?? b.mac, undefined, { numeric: true }),
  );
}

/** Each known device's addresses by its MAC, for telling a rule on a MAC from a rule on that device's address. */
export function ownersOf(devices: readonly Pick<PriorityDevice, 'mac' | 'ips'>[]): (mac: string) => readonly string[] {
  const held = new Map(devices.map((d) => [deviceKey(d.mac), d.ips]));
  return (mac) => held.get(mac) ?? [];
}

/** The device as one of its addresses names it: by a repeater's, whichever is behind it there. */
export function deviceAt(d: PriorityDevice, ip: string): PriorityDevice {
  const leasedTo = d.leasedTo?.get(ip);
  return leasedTo === undefined ? d : { ...d, name: leasedTo.name };
}

export function deviceFor(devices: PriorityDevice[], address: string): PriorityDevice | undefined {
  const key = deviceKey(address);
  const d = devices.find((x) => x.mac === key || x.ips.includes(key));
  return d && deviceAt(d, key);
}

export function matchesDevice(d: PriorityDevice, search: string, vendor?: string): boolean {
  const query = search.trim().toLowerCase();
  return (
    [d.name ?? '', d.mac, vendor ?? '', ...d.ips].some((value) => value.toLowerCase().includes(query)) ||
    (d.mac.replaceAll(':', '').includes(query.replace(/[:-]/g, '')) && /[0-9a-f]/.test(query))
  );
}

// Keep an invalid batch intact so the user can correct it without losing lines.
export function parseDeviceInput(text: string, selected: string[]): { add: string[]; error?: string } {
  const add = new Set<string>();
  if (text.trim() !== '' && /^[,\s]+$/.test(text))
    return { add: [], error: tx('priorities', 'priorityDevices.enterAnIPAddressMACAddressOr') };
  for (const token of text.split(/[\s,]+/)) {
    if (token === '') continue;
    const key = deviceKey(token);
    if (!isSourceAddress(key))
      return {
        add: [],
        error:
          tx('priorities', 'priorityDevices.check') +
          token.slice(0, 64) +
          tx('priorities', 'priorityDevices.enterAnIPAddressMACAddressOr2'),
      };
    if (!selected.includes(key)) add.add(key);
  }
  if (add.size === 0 && text.trim() !== '')
    return { add: [], error: tx('priorities', 'priorityDevices.thisAddressIsAlreadySelected') };
  return { add: [...add] };
}
