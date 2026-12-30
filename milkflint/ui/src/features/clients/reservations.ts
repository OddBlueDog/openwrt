import { listFormat } from '@/i18n/intl';
import { tx } from '@/i18n/core';
// A device's fixed addresses: one on each network it joins. Each is a dhcp
// host section as LuCI's Static Leases tab makes one (anonymous, with the
// device's MAC, the address and its name), so one device on the main
// network and a guest network has two. dnsmasq gives a device the address
// of the section whose address is on the network it asks on, and two of
// one device's on one network would be its pick of either, so a device has
// at most one per network. Two sections with one address stop dnsmasq
// starting at all, so an address is never another section's.
//
// The page edits a section's address and name and leaves the rest as LuCI
// (or the user) set it: a section with several MACs (one laptop on and off
// its dock) stays theirs when one of them changes or goes, and one with a
// DHCPv6 host ID or DUID, a tag or a lease time keeps it. A section made
// for another network copies what describes the device itself (its name,
// whether the name is in DNS, its DHCPv6 host ID and DUID, broadcast and
// lease time) and not what's about one network (tags, the dnsmasq instance).
import { clientMac, inSubnet, intToIp, ipToInt, validClientMac } from '@/lib/api/network';
import { bool, type Change, list, type Section, str } from '@/lib/api/uci';
import { leadingZerosError } from '@/lib/schemas';
import type { Network } from './api';

// A relay listens for requests (ignore=0) but never assigns local leases.
export function localPool(pool: Section | undefined): boolean {
  return pool?.['.type'] === 'dhcp' && !bool(pool, 'ignore') && str(pool, 'dhcpv4') !== 'disabled';
}

/** The address a host section reserves: an IPv4 address (LuCI's "ignore", which gives the device none, isn't one). */
export function reservedIp(host: Section | undefined): string | undefined {
  const ip = str(host, 'ip');
  return ip !== undefined && ipToInt(ip) !== undefined ? ip : undefined;
}

/** The host sections that are the device `mac`'s: those that list its MAC (LuCI may list several in one). */
export function hostsOf(mac: string, hosts: readonly Section[]): Section[] {
  const m = clientMac(mac);
  return hosts.filter((h) => h['.type'] === 'host' && list(h, 'mac').some((x) => clientMac(x) === m));
}

/** The other MACs a host section lists besides `mac`'s, as written. */
export function othersIn(host: Section, mac: string): string[] {
  const m = clientMac(mac);
  return list(host, 'mac').filter((x) => clientMac(x) !== m);
}

/** The name you gave a device: its first host section's that has one. */
export function givenName(hosts: readonly Section[]): string | undefined {
  for (const h of hosts) {
    const name = str(h, 'name');
    if (name !== undefined && name !== '') return name;
  }
  return undefined;
}

/** "192.168.9.0/24": the addresses a network has. */
export function rangeText(n: Pick<Network, 'ip' | 'prefix'>): string {
  const size = 2 ** (32 - n.prefix);
  return `${intToIp(Math.floor((ipToInt(n.ip) ?? 0) / size) * size)}/${String(n.prefix)}`;
}

/** The network `ip` is on, if any, the router's own address included. */
function containing(ip: string, networks: readonly Network[]): Network | undefined {
  const a = ipToInt(ip);
  if (a === undefined) return undefined;
  return networks.find((n) => {
    const size = 2 ** (32 - n.prefix);
    return Math.floor(a / size) === Math.floor((ipToInt(n.ip) ?? -1) / size);
  });
}

/** The network a device's address `ip` is on (not the router's own address, not a network or broadcast address). */
export function networkOf(ip: string | undefined, networks: readonly Network[]): Network | undefined {
  if (ip === undefined) return undefined;
  return networks.find((n) => inSubnet(ip, n.ip, n.prefix) && ip !== n.ip);
}

/** One of a device's fixed addresses, as the sheet edits it. */
export interface AddressLine {
  /** for React and focus: its section's name, or one made for a new line */
  key: string;
  /** the host section it was read from; undefined for one added here */
  section: string | undefined;
  /** the network it's for (an interface's name); '' when its address is on none the router hands addresses out on */
  network: string;
  ip: string;
}

/** The network a line is for: the one it was put on, else (one whose network went) the one its address is on now. */
export function lineNetwork(l: Pick<AddressLine, 'network' | 'ip'>, networks: readonly Network[]): Network | undefined {
  return l.network === '' ? networkOf(l.ip, networks) : networks.find((n) => n.name === l.network);
}

/** A device's fixed addresses as the sheet's lines: in the networks' order (main first), any on no network now last. */
export function addressLines(hosts: readonly Section[], networks: readonly Network[]): AddressLine[] {
  const rank = (l: AddressLine): number => {
    const i = networks.findIndex((n) => n.name === l.network);
    return i === -1 ? networks.length : i;
  };
  // sort keeps the config's order between two on one network
  return hosts
    .flatMap((h): AddressLine[] => {
      const ip = reservedIp(h);
      if (ip === undefined) return [];
      return [{ key: h['.name'], section: h['.name'], network: networkOf(ip, networks)?.name ?? '', ip }];
    })
    .sort((a, b) => rank(a) - rank(b));
}

/** A device's fixed addresses, the main network's first. */
export function fixedAddresses(hosts: readonly Section[], networks: readonly Network[]): string[] {
  return addressLines(hosts, networks).map((l) => l.ip);
}

let made = 0;
/** A key for a line added in the sheet (a saved one's is its section's name). */
export const newLineKey = (): string => `new-${String((made += 1))}`;

/**
 * The line a device with no fixed address starts with, for when the switch
 * goes on: on the network it's on now (else the main one), at the address
 * it has there.
 */
export function firstLine(device: { mac: string; now: string | undefined }, ctx: ReserveContext): AddressLine {
  const network = networkOf(device.now, ctx.networks) ?? ctx.networks[0];
  return {
    key: newLineKey(),
    section: undefined,
    network: network?.name ?? 'lan',
    ip: network === undefined ? (device.now ?? '') : suggestAddress(network, device.mac, [], device, ctx),
  };
}

/** What the sheet saves of a device's addresses: its name, whether it has fixed ones, and which. */
export interface AddressForm {
  /** its name; undefined leaves each section's as it is, and a new section takes the name it was given */
  name: string | undefined;
  reserve: boolean;
  lines: readonly Pick<AddressLine, 'section' | 'ip'>[];
}

/** What a section made for another network takes from the device's first: what describes the device, not a network. */
const COPIED = ['dns', 'hostid', 'duid', 'broadcast', 'leasetime'] as const;

function newHost(mac: string, ip: string, name: string, like: Section | undefined): Change {
  const copied = Object.fromEntries(
    COPIED.flatMap((o) => {
      const v = like?.[o];
      return typeof v === 'string' || Array.isArray(v) ? [[o, v]] : [];
    }),
  );
  // as the page has always made one: its name in DNS too
  const dns = like === undefined ? { dns: '1' } : {};
  return {
    op: 'add',
    config: 'dhcp',
    type: 'host',
    values: { mac, ...(name === '' ? {} : { name }), ...dns, ...copied, ip },
  };
}

/** A section left with none of these does nothing for dnsmasq or odhcpd: it goes rather than stay empty. */
const MEANINGFUL = ['ip', 'name', 'hostid', 'duid'] as const;

/**
 * The changes that give the device `mac` (its sections `hosts`, as hostsOf
 * finds them) the name and fixed addresses of `f`:
 * - a line kept: its section's address set if it changed; one shared with
 *   other MACs keeps theirs, and the device gets a section of its own;
 * - a line removed, or all of them with the switch off: its section goes,
 *   or a shared one loses only this MAC; the device's name stays, on one
 *   of its sections with the address taken off (or a new one) when it has
 *   no other;
 * - a new line: a name-only section of its own takes the address (as the
 *   page always did), else a new section, copying what describes the device;
 * - the name: set on every one of its sections (a shared one's is the
 *   others' too), taken off them all when emptied (a shared section with no
 *   address just loses this MAC); a section left with nothing that does
 *   anything goes.
 * Nothing changes that doesn't need to.
 */
export function editChanges(mac: string, hosts: readonly Section[], f: AddressForm): Change[] {
  const lines = f.reserve ? f.lines : [];
  const keepNames = f.name === undefined;
  const name = f.name ?? givenName(hosts) ?? '';
  const changes: Change[] = [];
  const shared = (h: Section): boolean => othersIn(h, mac).length > 0;
  const like = hosts.find((h) => !shared(h)) ?? hosts[0];
  const added = lines.filter((l) => l.section === undefined || !hosts.some((h) => h['.name'] === l.section));
  // a new line's address goes on a section of its own with no address yet (a name, say) first: the last
  // of them first, as dnsmasq tries the last written first and one with no address matches every network
  const bare = hosts.filter((h) => h['ip'] === undefined && !shared(h)).reverse();
  const takes = new Map(bare.flatMap((h, i) => (i < added.length ? [[h['.name'], added[i]?.ip ?? '']] : [])));
  /** its own sections that lose their address, in order: one of them may keep its name */
  const freed: Section[] = [];
  // a host ID that's only what odhcpd would take from one of its addresses (as this page writes them) says
  // nothing of its own: it goes with the addresses; one set otherwise (in LuCI) stays
  const derived = new Set(hosts.flatMap((h) => (reservedIp(h) === undefined ? [] : [hostidValue(derivedHostid(reservedIp(h)))])));
  const ownHostid = (h: Section): boolean => {
    const v = str(h, 'hostid');
    return v !== undefined && !derived.has(hostidValue(v));
  };
  /** whether, after these changes, some section still names this device */
  let stays = false;

  const takeOut = (h: Section): void => {
    changes.push({ op: 'set', config: 'dhcp', section: h['.name'], values: { mac: othersIn(h, mac) } });
  };
  // `ip`: its new address; `drop`: its address goes
  const update = (h: Section, ip: string | undefined, drop: boolean): void => {
    if (!keepNames && name === '' && shared(h) && h['ip'] === undefined) {
      // a name shared with another MAC and nothing else: this one leaves it, the others keep their name
      takeOut(h);
      return;
    }
    const set: Record<string, string> = {};
    const unset: string[] = [];
    if (ip !== undefined && ip !== str(h, 'ip')) set['ip'] = ip;
    if (drop) unset.push('ip');
    if (drop && h['hostid'] !== undefined && !ownHostid(h)) unset.push('hostid');
    if (!keepNames && name !== '' && str(h, 'name') !== name) set['name'] = name;
    if (!keepNames && name === '' && h['name'] !== undefined) unset.push('name');
    const left = MEANINGFUL.some((o) => {
      if (o === 'ip') return ip !== undefined || (!drop && h['ip'] !== undefined);
      if (o === 'name') return keepNames ? h['name'] !== undefined : name !== '';
      if (o === 'hostid') return drop ? ownHostid(h) : h[o] !== undefined;
      return h[o] !== undefined;
    });
    if (!left && !shared(h)) {
      changes.push({ op: 'delete', config: 'dhcp', section: h['.name'] });
      return;
    }
    stays = true;
    if (Object.keys(set).length > 0) changes.push({ op: 'set', config: 'dhcp', section: h['.name'], values: set });
    if (unset.length > 0) changes.push({ op: 'unset', config: 'dhcp', section: h['.name'], options: unset });
  };

  for (const h of hosts) {
    const ip = reservedIp(h);
    if (ip === undefined) {
      // a name only (or LuCI's "ignore", left as it is): its name kept up to date, a new address put on it
      update(h, takes.get(h['.name']), false);
      continue;
    }
    const line = lines.find((l) => l.section === h['.name']);
    if (line === undefined) {
      if (shared(h)) takeOut(h);
      else freed.push(h);
    } else if (line.ip !== ip && shared(h)) {
      // the others keep the address they share; this device gets one of its own
      takeOut(h);
      changes.push(newHost(mac, line.ip, name, like));
      stays = true;
    } else update(h, line.ip, false);
  }
  for (const l of added.slice(takes.size)) {
    changes.push(newHost(mac, l.ip, name, like));
    stays = true;
  }
  // the device keeps its name (and a DHCPv6 host ID or DUID LuCI gave it) on a section of its own
  const keeper = stays
    ? undefined
    : (freed.find((h) => ownHostid(h) || h['duid'] !== undefined) ??
      (name === '' ? undefined : (freed.find((h) => str(h, 'name') === name) ?? freed[0])));
  for (const h of freed) {
    if (h === keeper) update(h, undefined, true);
    else changes.push({ op: 'delete', config: 'dhcp', section: h['.name'] });
  }
  if (!stays && keeper === undefined && name !== '') {
    changes.push({ op: 'add', config: 'dhcp', type: 'host', values: { mac, name, dns: '1' } });
  }
  // with no address left, a host ID that was only an address's (as this page puts one on each of its
  // sections) goes from a name-only section that stays, as it does from the keeper
  if (lines.length === 0) {
    for (const h of hosts) {
      if (h['ip'] !== undefined || shared(h) || h['hostid'] === undefined || ownHostid(h)) continue;
      if (changes.some((c) => c.op === 'delete' && c.section === h['.name'])) continue;
      const unset = changes.find((c) => c.op === 'unset' && c.section === h['.name']);
      if (unset?.op === 'unset') {
        if (!unset.options.includes('hostid')) unset.options.push('hostid');
      } else changes.push({ op: 'unset', config: 'dhcp', section: h['.name'], options: ['hostid'] });
    }
  }
  return settled(mac, hosts, changes, lines, name);
}

/** A host section as it stands after a save, and the change that adds it if it's new. */
interface After {
  section: Section;
  add?: Extract<Change, { op: 'add' }>;
}

/** The device's sections (`hosts`) after `changes`, as uci leaves them, new ones last. */
function applied(hosts: readonly Section[], changes: readonly Change[]): After[] {
  let out: After[] = hosts.map((h) => ({ section: { ...h } }));
  for (const c of changes) {
    if (c.config !== 'dhcp') continue;
    if (c.op === 'add') {
      out.push({ section: { '.type': c.type, '.name': `+${String(out.length)}`, ...c.values }, add: c });
    } else if (c.op === 'delete') {
      out = out.filter((a) => a.section['.name'] !== c.section);
    } else if (c.op === 'set' || c.op === 'unset') {
      const a = out.find((x) => x.section['.name'] === c.section);
      if (a === undefined) continue;
      if (c.op === 'set') Object.assign(a.section, c.values);
      else for (const o of c.options) Reflect.deleteProperty(a.section, o);
    }
  }
  return out;
}

/** What only describes the device, which a name-only section after an address section can lose. */
const NAME_ONLY = new Set(['mac', 'name', 'dns', 'hostid']);

/**
 * The host ID odhcpd gives a host section with none of its own: its IPv4
 * address's last number, read as hex (192.168.1.20 → 20, i.e. 0x20); a
 * section without an address, 0.
 */
export function derivedHostid(ip: string | undefined): string {
  const last = ip === undefined || ipToInt(ip) === undefined ? undefined : ip.split('.')[3];
  return last === undefined ? '0' : String(Number(last));
}

/** A host ID as odhcpd reads it (hex, an optional 0x), to compare two written differently; "ignore" as itself. */
const hostidValue = (v: string): string =>
  v === 'ignore' ? v : String(Number.parseInt(v.replace(/^0x/i, '') === '' ? '0' : v.replace(/^0x/i, ''), 16));

/**
 * The finishing touches on what a save leaves of the device's own sections
 * (those that list its MAC alone):
 * - the name it goes by (`name`) doesn't go with a line: when the section
 *   that held it went, or a shared one lost this device, and none that's
 *   left has a name, the first of its own with an address takes it;
 * - a name-only one after one with an address goes, its name and its
 *   DHCPv6 host ID kept on the others: dnsmasq tries the last written
 *   first, and one with no address matches every network, so it would win
 *   over the fixed address (one holding more than those is left as LuCI
 *   set it);
 * - with more than one, they all get one DHCPv6 host ID: odhcpd folds the
 *   sections of one MAC into one, the last one's settings winning as it
 *   reads them, and without a host ID it takes each one's from its IPv4
 *   address. Different ones would change the device's DHCPv6 address and
 *   drop its static bindings at every reload. It's the one a section has
 *   already (the last, which is odhcpd's now), else the one odhcpd would
 *   give the first line's address (the main network's).
 */
function settled(
  mac: string,
  hosts: readonly Section[],
  changes: Change[],
  lines: readonly Pick<AddressLine, 'section' | 'ip'>[],
  name: string,
): Change[] {
  const own = (h: Section): boolean => list(h, 'mac').length > 0 && othersIn(h, mac).length === 0;
  const setOn = (a: After, values: Record<string, string>): void => {
    Object.assign(a.section, values);
    if (a.add !== undefined) {
      Object.assign(a.add.values, values);
      return;
    }
    const set = changes.find((c) => c.op === 'set' && c.section === a.section['.name']);
    if (set?.op === 'set') Object.assign(set.values, values);
    else changes.push({ op: 'set', config: 'dhcp', section: a.section['.name'], values });
  };

  let mine = applied(hosts, changes).filter((a) => own(a.section));
  const fixed = (a: After): boolean => reservedIp(a.section) !== undefined;
  if (name !== '') {
    const left = applied(hosts, changes).filter((a) => hostsOf(mac, [a.section]).length > 0);
    const to = mine.find(fixed) ?? mine[0];
    if (to !== undefined && !left.some((a) => (str(a.section, 'name') ?? '') !== '')) {
      // in DNS as it was on the section that held it
      const dns = hosts.find((h) => str(h, 'name') === name)?.['dns'];
      setOn(to, { name, ...(typeof dns === 'string' && to.section['dns'] === undefined ? { dns } : {}) });
    }
  }
  for (const [i, a] of mine.entries()) {
    const s = a.section;
    if (s['ip'] !== undefined || a.add !== undefined || !mine.slice(0, i).some(fixed)) continue;
    if (Object.keys(s).some((k) => !k.startsWith('.') && !NAME_ONLY.has(k))) continue;
    // its name stays on those with an address, and so does a host ID (LuCI's, on a section of its own)
    const named = str(s, 'name');
    if (named !== undefined) {
      for (const b of mine.filter((x) => fixed(x) && x.section['name'] === undefined)) setOn(b, { name: named });
    }
    const hostid = str(s, 'hostid');
    if (hostid !== undefined) {
      for (const b of mine.filter((x) => fixed(x) && x.section['hostid'] === undefined)) setOn(b, { hostid });
    }
    // whatever else was to be done to it: it goes
    for (let at = changes.length - 1; at >= 0; at -= 1) {
      const c = changes[at];
      if (c !== undefined && c.op !== 'add' && c.op !== 'order' && c.section === s['.name']) changes.splice(at, 1);
    }
    changes.push({ op: 'delete', config: 'dhcp', section: s['.name'] });
  }
  mine = applied(hosts, changes).filter((a) => own(a.section));

  // dnsmasq takes a section with a host ID but neither address nor name: none is given one
  const counted = mine.filter((a) => a.section['ip'] !== undefined || a.section['name'] !== undefined);
  if (counted.length < 2 || !counted.some(fixed)) return changes;
  const explicit = counted.map((a) => str(a.section, 'hostid')).findLast((v) => v !== undefined);
  const first =
    lines.find((l) => ipToInt(l.ip) !== undefined)?.ip ?? counted.map((a) => reservedIp(a.section)).find((v) => v !== undefined);
  const target = explicit ?? derivedHostid(first);
  for (const a of counted) {
    const has = str(a.section, 'hostid');
    if (has === undefined || hostidValue(has) !== hostidValue(target)) setOn(a, { hostid: target });
  }
  return changes;
}

/** The device's fixed address on the network `ip` is on, if it has one there. */
export function fixedOnNetworkOf(ip: string, hosts: readonly Section[], networks: readonly Network[]): string | undefined {
  const on = networkOf(ip, networks)?.name;
  return on === undefined ? undefined : addressLines(hosts, networks).find((l) => l.network === on)?.ip;
}

/**
 * The changes that fix `ip` for the device `mac` from another page than
 * All devices (Port forwards' "Keep this address"): its fixed address on
 * that network becomes `ip`, or it gets one there, and the names are left
 * as they are. `name` is for a device with no host section yet: the name
 * it goes by, where it can be a local name.
 */
export function keepAddressChanges(
  mac: string,
  hosts: readonly Section[],
  ip: string,
  networks: readonly Network[],
  name?: string,
): Change[] {
  const lines = addressLines(hosts, networks);
  const on = networkOf(ip, networks)?.name;
  // two on one network (LuCI's): the last written is the one dnsmasq gives out
  const i = on === undefined ? -1 : lines.findLastIndex((l) => l.network === on);
  const next =
    i === -1
      ? [...lines, { key: newLineKey(), section: undefined, network: on ?? '', ip }]
      : lines.map((l, j) => (j === i ? { ...l, ip } : l));
  return editChanges(mac, hosts, { name: hosts.length === 0 ? (name ?? '') : undefined, reserve: true, lines: next });
}

/**
 * The UCI changes that go with removing the device `mac` from the list:
 * each of its host sections (name, fixed addresses) goes, and one LuCI gave
 * several MACs only loses this one.
 */
export function forgetHostChanges(mac: string, hosts: readonly Section[]): Change[] {
  return hosts.map((h): Change => {
    const others = othersIn(h, mac);
    return others.length === 0
      ? { op: 'delete', config: 'dhcp', section: h['.name'] }
      : { op: 'set', config: 'dhcp', section: h['.name'], values: { mac: others } };
  });
}

// ---- what the sheet says about each line ----

/** What the sheet checks each line against: the router's networks, every host section, and the devices. */
export interface ReserveContext {
  /** the networks the router hands addresses out on, the main one first */
  networks: readonly Network[];
  /** its other networks, with DHCP off */
  unserved: readonly Network[];
  /** every dhcp host section */
  hosts: readonly Section[];
  /** the devices it knows, for whose an address is */
  devices: readonly {
    mac: string;
    name: string | undefined;
    leases: readonly string[];
    now: string | undefined;
    online: boolean;
  }[];
}

/** What a line says under its box: an error (it can't be saved), a warning, or a note. */
export interface LineState {
  error?: string;
  warning?: string;
  note?: string;
}

/** "a, b or c". */
export function orText(items: readonly string[]): string {
  return items.length <= 1 ? (items[0] ?? '') : listFormat({ type: 'disjunction' }).format(items);
}

/**
 * Who has `ip` reserved besides the device `mac`, if anyone: a host section
 * other than `except` with that address that isn't the device's alone (one
 * that is, a line taken off, goes with the save). Its name, else its other
 * device's name (`nameOf`) or MAC. Two sections with one address stop
 * dnsmasq starting, so nothing may write one.
 */
export function reservedBy(
  ip: string,
  mac: string,
  hosts: readonly Section[],
  nameOf: (mac: string) => string | undefined,
  except?: string,
): string | undefined {
  const at = ipToInt(ip);
  const m = clientMac(mac);
  const h = hosts.find((x) => {
    const r = reservedIp(x);
    if (x['.name'] === except || r === undefined || ipToInt(r) !== at) return false;
    return !(list(x, 'mac').some((y) => clientMac(y) === m) && othersIn(x, mac).length === 0);
  });
  if (h === undefined) return undefined;
  const others = othersIn(h, mac);
  const name = str(h, 'name');
  if (name !== undefined && name !== '' && others.length === list(h, 'mac').length) return name;
  const other = others[0];
  if (other === undefined) return name ?? tx('clients', 'reservations.anotherDevice');
  return nameOf(clientMac(other)) ?? clientMac(other);
}

const ownAddressError = (ip: string, n: Network): string | undefined => {
  const a = ipToInt(ip);
  const base = ipToInt(rangeText(n).split('/')[0] ?? '');
  if (a === undefined || base === undefined) return undefined;
  if (a === base) return tx('clients', 'reservations.thatsTheNetworksOwnAddressNoDevice', { value: rangeText(n) });
  if (a === base + 2 ** (32 - n.prefix) - 1) return tx('clients', 'reservations.thatsTheNetworksBroadcastAddressNoDevice');
  return undefined;
};

/**
 * Each line's error, warning or note, for the device `mac` with these
 * lines. An address must be on its line's network (a line whose network
 * went may take one on any network that has no line yet), one per network,
 * not the router's, not a network or broadcast address, and not reserved
 * for anything else. One the router has as it was left alone, even on no
 * network now: that's a warning. Another device using it now is a warning
 * too, as dnsmasq gives it once that device lets it go.
 */
export function lineStates(
  mac: string,
  lines: readonly AddressLine[],
  ctx: ReserveContext,
  device: { now: string | undefined; online: boolean },
): LineState[] {
  const m = clientMac(mac);
  const single = ctx.networks.length === 1;
  const nowOn = device.online ? networkOf(device.now, ctx.networks) : undefined;
  const nets = lines.map((l) => lineNetwork(l, ctx.networks)?.name);
  return lines.map((l, i): LineState => {
    const net = l.network === '' ? undefined : ctx.networks.find((n) => n.name === l.network);
    const range = net === undefined ? '' : rangeText(net);
    const savedIp = l.section === undefined ? undefined : reservedIp(ctx.hosts.find((h) => h['.name'] === l.section));
    if (l.ip === '')
      return {
        error:
          net === undefined || single
            ? tx('clients', 'reservations.typeTheAddressItShouldAlwaysGet')
            : tx('clients', 'reservations.typeAnAddressOn', { label: net.label }),
      };
    const n = ipToInt(l.ip);
    if (n === undefined) {
      return {
        error:
          single || net === undefined
            ? tx('clients', 'reservations.typeAnAddressSuchAs', { value: example(net ?? ctx.networks[0]) })
            : tx('clients', 'reservations.typeAnAddressOn2', { label: net.label, range }),
      };
    }
    // the router reads 020 as no number at all, and dnsmasq then won't start
    const zeros = leadingZerosError(l.ip);
    if (zeros !== undefined) return { error: zeros };
    if ([...ctx.networks, ...ctx.unserved].some((n) => n.ip === l.ip)) return { error: tx('clients', 'edit.ip.error.router') };
    if (ctx.networks.some((n) => n.gateway === l.ip)) return { error: tx('clients', 'reservations.thatsTheMainRoutersAddress') };
    if (net !== undefined) {
      const own = ownAddressError(l.ip, net);
      if (own !== undefined) return { error: own };
      if (networkOf(l.ip, [net]) === undefined) {
        const other = containing(l.ip, ctx.networks);
        if (other !== undefined && !single)
          return {
            error: tx('clients', 'reservations.thatsAnAddressOnThisOneIs', { label: other.label, label2: net.label, range }),
          };
        return {
          error: single
            ? tx('clients', 'reservations.useAnAddressInYourNetwork', { range })
            : tx('clients', 'reservations.useAnAddressOn', { label: net.label, range }),
        };
      }
    } else {
      // its network went: as the router has it, it's only a warning
      const to = networkOf(l.ip, ctx.networks);
      if (to === undefined) {
        if (l.ip === savedIp) return { warning: staleText(l.ip, ctx) };
        const within = containing(l.ip, ctx.networks);
        const own = within === undefined ? undefined : ownAddressError(l.ip, within);
        if (own !== undefined) return { error: own };
        const all = ctx.networks.map(rangeText);
        return {
          error: single
            ? tx('clients', 'reservations.useAnAddressInYourNetwork2', { value: all[0] ?? '' })
            : tx('clients', 'reservations.useAnAddressOnOneOfYour', { value: orText(all) }),
        };
      }
    }
    const here = nets[i];
    const first = nets.findIndex((n) => n !== undefined && n === here);
    if (here !== undefined && first !== i) {
      const n = ctx.networks.find((x) => x.name === here);
      return {
        error: tx('clients', 'reservations.oneAddressPerNetworkItHasOn', {
          value: lines[first]?.ip ?? '',
          value2: n?.label ?? here,
        }),
      };
    }
    const taken = reservedBy(l.ip, mac, ctx.hosts, (x) => ctx.devices.find((d) => d.mac === x)?.name, l.section);
    if (taken !== undefined) return { error: tx('clients', 'reservations.alreadyReservedFor', { taken }) };
    const using = ctx.devices.find((d) => d.mac !== m && (d.leases.includes(l.ip) || (d.online && d.now === l.ip)));
    if (using !== undefined) {
      const who = using.name ?? using.mac;
      return { warning: tx('clients', 'reservations.isUsingThisAddressNowThisDevice', { who, who2: who }) };
    }
    const to = lineNetwork(l, ctx.networks);
    if (nowOn !== undefined && to !== undefined && nowOn.name !== to.name && !single) {
      return { note: tx('clients', 'reservations.itsOnNowItGetsThisAddress', { label: nowOn.label, label2: to.label }) };
    }
    return {};
  });
}

/** Why a fixed address does nothing now: its network has DHCP off, or there's no such network any more. */
function staleText(ip: string, ctx: ReserveContext): string {
  const off = containing(ip, ctx.unserved);
  if (off !== undefined) return tx('clients', 'reservations.doesntHandOutAddressesItsDHCPIs', { label: off.label });
  return tx('clients', 'reservations.noneOfYourNetworksHasThisAddress');
}

/** An address on `n` to show as an example: its 20th, or its last on a smaller one. */
export function example(n: Network | undefined): string {
  if (n === undefined) return '192.168.1.20';
  const size = 2 ** (32 - n.prefix);
  const base = Math.floor((ipToInt(n.ip) ?? 0) / size) * size;
  return intToIp(base + Math.min(20, size - 2));
}

/**
 * An address to start a new line for `network` with: the one the device has
 * there now, else the same host number as its other fixed address (…1.20 →
 * …9.20) or as the address it has now, if that's free; else none.
 */
export function suggestAddress(
  network: Network,
  mac: string,
  lines: readonly Pick<AddressLine, 'ip'>[],
  device: { now: string | undefined },
  ctx: ReserveContext,
): string {
  const m = clientMac(mac);
  const size = 2 ** (32 - network.prefix);
  const base = Math.floor((ipToInt(network.ip) ?? 0) / size) * size;
  const moved = (ip: string | undefined): string | undefined => {
    const from = ip === undefined ? undefined : containing(ip, ctx.networks);
    const a = ip === undefined ? undefined : ipToInt(ip);
    if (from === undefined || a === undefined) return undefined;
    const offset = a % 2 ** (32 - from.prefix);
    return offset > 0 && offset < size - 1 ? intToIp(base + offset) : undefined;
  };
  const free = (ip: string | undefined): ip is string =>
    ip !== undefined &&
    ip !== network.gateway &&
    networkOf(ip, [network]) !== undefined &&
    !ctx.hosts.some((h) => reservedIp(h) === ip && !list(h, 'mac').some((x) => clientMac(x) === m)) &&
    !ctx.devices.some((d) => d.mac !== m && (d.leases.includes(ip) || (d.online && d.now === ip)));
  const candidates = [
    device.now !== undefined && networkOf(device.now, [network]) !== undefined ? device.now : undefined,
    ...lines.map((l) => moved(l.ip)),
    moved(device.now),
  ];
  return candidates.find(free) ?? '';
}

export interface MovePlan {
  changes: Change[];
  error?: string;
  warning?: string;
}

/** Move one saved IPv4 address in a single DHCP apply. Build both halves
 * with the regular editor so names, DHCPv6 settings and other networks
 * stay with their device. Never replace a destination's existing address. */
export function moveReservation(
  sourceMac: string,
  line: AddressLine,
  target: string,
  ctx: ReserveContext & { lanDhcp?: boolean },
): MovePlan {
  const stop = (error: string): MovePlan => ({ changes: [], error });
  const mac = clientMac(target);
  const from = clientMac(sourceMac);
  if (!validClientMac(mac)) return stop(tx('clients', 'import.enterOneDeviceMACEG02'));
  if (mac === from) return stop(tx('clients', 'move.same'));
  const source = hostsOf(from, ctx.hosts);
  const old = source.find((h) => h['.name'] === line.section && reservedIp(h) === line.ip);
  if (old === undefined) return stop(tx('clients', 'reservationActions.addressesChangedWhileYouWereEditingReview'));
  const network = networkOf(line.ip, ctx.networks);
  if (network?.name !== line.network) return stop(tx('clients', 'import.outsideTheNetworksServedHere'));
  if (network.name === 'lan' && ctx.lanDhcp === false) return stop(tx('clients', 'import.theMainNetworkUsesAnotherDHCPServer'));
  const dest = hostsOf(mac, ctx.hosts);
  if (othersIn(old, from).length > 0 || dest.some((h) => othersIn(h, mac).length > 0)) return stop(tx('clients', 'move.shared'));
  if (dest.some((h) => str(h, 'ip') === 'ignore')) return stop(tx('clients', 'import.thisDeviceIsExcludedFromDHCP'));
  const current = addressLines(dest, ctx.networks);
  const conflict = current.find((l) => l.network === network.name);
  if (conflict) return stop(tx('clients', 'move.taken', { ip: conflict.ip, network: network.label }));
  // Exempt the exact record being moved. Other claims still matter.
  const check = lineStates(mac, [line], ctx, { now: undefined, online: false })[0];
  if (check?.error !== undefined) return stop(check.error);
  const third = ctx.devices.find(
    (d) => d.mac !== from && d.mac !== mac && (d.leases.includes(line.ip) || (d.online && d.now === line.ip)),
  );
  if (third) return stop(tx('clients', 'move.inUse', { mac: third.mac }));
  const keep = addressLines(source, ctx.networks).filter((l) => l.section !== line.section);
  const changes = editChanges(from, source, { reserve: keep.length > 0, name: undefined, lines: keep });
  // With several sections the editor can remove the whole old section.
  // Don't lose a custom tag, DUID or lease option that exists only there.
  if (changes.some((c) => c.op === 'delete' && c.section === line.section)) {
    const extra = Object.keys(old).some((key) => {
      if (key.startsWith('.') || ['mac', 'ip', 'name', 'dns'].includes(key)) return false;
      if (key === 'hostid' && str(old, key) === derivedHostid(line.ip)) return false;
      return !source.some((h) => h !== old && h[key] === old[key]);
    });
    if (extra) return stop(tx('clients', 'move.custom'));
  }
  changes.push(
    ...editChanges(mac, dest, { reserve: true, name: undefined, lines: [...current, { section: undefined, ip: line.ip }] }),
  );
  const owner = ctx.devices.find((d) => d.mac === from);
  return owner?.leases.includes(line.ip) === true || (owner?.online === true && owner.now === line.ip)
    ? { changes, warning: tx('clients', 'move.lease') }
    : { changes };
}
