// Only read host records. Never send the file, shell commands or unrelated UCI settings to the router.
import { isIpv4, isMac } from '@/lib/schemas';
import { str, type Change } from '@/lib/api/uci';
import { nameError } from './model';
import {
  addressLines,
  editChanges,
  givenName,
  hostsOf,
  lineStates,
  networkOf,
  othersIn,
  type ReserveContext,
} from './reservations';

export interface Reservation {
  mac: string;
  ip: string;
  name: string;
}
export interface Preview extends Reservation {
  reason: string;
  action: 'Add' | 'Replace' | 'Skip' | 'Unchanged';
  network: string;
  index: number;
}
const blank = (): Reservation => ({ mac: '', ip: '', name: '' });
export const maxBytes = 1024 * 1024;

export function readReservations(input: string): Reservation[] {
  const text = input.trim();
  if (text.length === 0) return [];
  if (text.length > maxBytes) throw new Error('Choose a file under 1 MB.');
  if (text.includes('\0')) throw new Error('Extract etc/config/dhcp from the backup first.');
  let rows: Reservation[] = [];
  if (text.startsWith('[') || text.startsWith('{')) {
    let records: unknown;
    try {
      records = JSON.parse(text);
    } catch {
      throw new Error('Check the JSON brackets, quotes and commas.');
    }
    if (!Array.isArray(records)) throw new Error('Use a JSON array of objects with mac, ip and an optional name.');
    for (const item of records as unknown[]) {
      const row = blank();
      if (typeof item === 'object' && item !== null) {
        for (const key of ['mac', 'ip', 'name'] as const) {
          const v = (item as Record<string, unknown>)[key];
          if (typeof v === 'string') row[key] = v.trim();
        }
      }
      rows.push(row);
    }
  } else if (/^\s*config\s/m.test(text)) {
    let host: Reservation | undefined;
    for (const line of text.split(/\r?\n/)) {
      const section = /^\s*config\s+['"]?([\w-]+)/.exec(line);
      if (section) {
        host = section[1] === 'host' ? blank() : undefined;
        if (host) rows.push(host);
        continue;
      }
      if (!host) continue;
      const m = /^\s*(?:option|list)\s+['"]?(mac|ip|name)['"]?\s+(?:'([^']*)'|"([^"]*)"|([^\s#]+))\s*(?:#.*)?$/.exec(line);
      if (m) {
        const key = m[1] as keyof Reservation;
        const value = (m[2] ?? m[3] ?? m[4] ?? '').trim();
        host[key] = host[key].length > 0 ? host[key] + ' ' + value : value;
      }
    }
  } else {
    const lines = text
      .split(/\r?\n/)
      .map((l) => l.trim())
      .filter((l) => l.length > 0 && !l.startsWith('#'));
    const split = (l: string) => l.split(/[,;\t]/).map((s) => s.trim().replace(/^"(.*)"$/, '$1'));
    const header = split(lines[0] ?? '').map((s) => s.toLowerCase());
    const named = header.includes('mac') && header.includes('ip');
    rows = lines.slice(named ? 1 : 0).map((line) => {
      const cells = split(line);
      const read = (key: string, i: number) => cells[named ? header.indexOf(key) : i] ?? '';
      return { mac: read('mac', 0), ip: read('ip', 1), name: read('name', 2) };
    });
  }
  if (rows.length === 0) throw new Error('No reservations found. Choose the DHCP configuration, a JSON list or a CSV file.');
  if (rows.length > 1000) throw new Error('Import up to 1,000 reservations at a time.');
  return rows;
}

export function planReservations(
  rows: Reservation[],
  data: ReserveContext & { lanDhcp?: boolean },
  replace: boolean,
  excluded: ReadonlySet<number> = new Set(),
): { preview: Preview[]; changes: Change[]; count: number } {
  const taken = new Set<string>();
  const seen = new Set<string>();
  const preview = rows.map((raw, index): Preview => {
    const mac = raw.mac.trim().toLowerCase().replaceAll('-', ':');
    const ip = raw.ip.trim();
    // what other routers' lists have for no name
    const name = raw.name.trim() === '-' ? '' : raw.name.trim();
    const net = networkOf(ip, data.networks);
    const base = { mac, ip, name, index, network: net?.label ?? '' };
    const skip = (reason: string): Preview => ({ ...base, action: 'Skip', reason });
    if (!isMac(mac) || mac === '00:00:00:00:00:00' || parseInt(mac.slice(0, 2), 16) % 2 !== 0)
      return skip('Enter one device MAC, e.g. 02:11:22:33:44:55.');
    if (!isIpv4(ip)) return skip('Enter a valid IPv4 address.');
    const badName = nameError(name);
    if (badName !== undefined) return skip(badName);
    if (net?.name === 'lan' && data.lanDhcp === false) return skip('The main network uses another DHCP server.');
    const hosts = hostsOf(mac, data.hosts);
    if (hosts.some((h) => str(h, 'ip') === 'ignore')) return skip('This device is excluded from DHCP.');
    const existing = addressLines(hosts, data.networks).filter((l) => l.network === net?.name);
    const old = existing[0];
    const state = lineStates(mac, [{ key: 'new', section: old?.section, ip, network: net?.name ?? '' }], data, {
      online: false,
      now: undefined,
    })[0];
    if (state?.error !== undefined || !net) return skip(state?.error ?? 'Outside the networks served here.');
    const key = mac + '/' + net.name;
    if (seen.has(key)) return skip('This device already appears on this network in the file.');
    if (taken.has(ip)) return skip('Another row already uses this address.');
    if (existing.length > 1 || hosts.some((h) => othersIn(h, mac).length > 0))
      return skip('Shared or multiple entries. Edit this device individually.');
    const before = givenName(hosts);
    const rename = name !== '' && before !== undefined && before !== name;
    if (state?.warning !== undefined && old?.ip !== ip) return skip(state.warning);
    seen.add(key);
    taken.add(ip);
    if (old?.ip === ip && (name.length === 0 || name === before))
      return { ...base, action: 'Unchanged', reason: 'Already reserved' };
    const changes = [old && old.ip !== ip ? 'Was ' + old.ip : '', rename ? 'Renames ' + before : ''].filter(Boolean);
    const replacing = changes.length > 0;
    if (replacing && !replace) return skip('Kept existing · ' + changes.join(' · '));
    return {
      ...base,
      action: replacing ? 'Replace' : 'Add',
      reason: replacing ? changes.join(' · ') : old ? 'Add name' : net.label,
    };
  });
  // One diff per device, even for a laptop on several networks. This also
  // keeps name-only sections, DUIDs, tags and leases as All devices does.
  const groups = new Map<string, Preview[]>();
  for (const row of preview) {
    if (excluded.has(row.index) || (row.action !== 'Add' && row.action !== 'Replace')) continue;
    const group = groups.get(row.mac) ?? [];
    group.push(row);
    groups.set(row.mac, group);
  }
  const changes: Change[] = [];
  for (const [mac, group] of groups) {
    const names = new Set(group.map((r) => r.name).filter(Boolean));
    if (names.size > 1) {
      for (const row of group) {
        row.action = 'Skip';
        row.reason = 'Different names for this device.';
      }
      continue;
    }
    const hosts = hostsOf(mac, data.hosts);
    const lines = addressLines(hosts, data.networks);
    for (const { ip } of group) {
      const network = networkOf(ip, data.networks)?.name ?? '';
      const line = lines.find((l) => l.network === network);
      if (line) line.ip = ip;
      else lines.push({ key: ip, ip, network, section: undefined });
    }
    const name = group.find((r) => r.name.length > 0)?.name;
    changes.push(...editChanges(mac, hosts, { reserve: true, lines, name: name === givenName(hosts) ? undefined : name }));
  }
  return {
    preview,
    changes,
    count: preview.filter((r) => !excluded.has(r.index) && (r.action === 'Add' || r.action === 'Replace')).length,
  };
}
