// Extra passwords on one Wi-Fi name, each leading to a subnet, as OpenWrt's
// own sections (LuCI leaves them alone):
// - wifi-vlan: a subnet on the name's access points (network), with its own
//   interface there (<interface>-<name>) and a VLAN ID that only hostapd
//   uses, to tie a password to it;
// - wifi-station: a password (key) and the VLAN ID (vid) it leads to.
// Both list their access points (iface): without one they'd apply to every
// Wi-Fi network, guest ones too. The main password stays the access points'
// own key. Such a name uses WPA2-PSK: WPA3-SAE can't tell passwords apart here.
// Stations with a MAC address of their own, or whose VLAN isn't one of the
// subnets, were made elsewhere and are left as they are.
import { z } from 'zod';
import { tx } from '@/i18n/core';
import { listFormat } from '@/i18n/intl';
import { type Owned, reconcile, type Values, type Wanted } from '@/lib/api/owned';
import { bool, type Change, list, type Section, str } from '@/lib/api/uci';
import { extraLabels } from '../networks';
import { VNET_IDS, type VnetId } from '../vlans/ids';
import { bandLabel } from '../wifi/model';
import { isRawKey, isWpa2, keyError } from '../wifi/security';

const ANY_DEVICE = '00:00:00:00:00:00';
/** The longest name a network interface can have. */
const IFNAME_MAX = 15;

/** A main Wi-Fi name: the access points that broadcast it, one per band. */
export interface WifiName {
  ssid: string;
  /** their sections, 2.4 GHz first */
  ifaces: string[];
  /** not in scans, which its QR code has to say */
  hidden: boolean;
}

export interface ExtraPassword {
  /** its wifi-station section; '' for one not saved yet */
  section: string;
  /** the subnet it leads to */
  net: string;
  key: string;
}

export interface Subnet {
  id: VnetId;
  label: string;
}

export interface PpskData {
  /** every section of the wireless config */
  wireless: Section[];
  names: WifiName[];
  subnets: Subnet[];
  /** hardware offloading with WED is on, which hasn't been tried with these */
  wed: boolean;
}

const isType =
  (type: string) =>
  (s: Section): boolean =>
    s['.type'] === type;
const isAp = (s: Section): boolean => s['.type'] === 'wifi-iface' && (str(s, 'mode') ?? 'ap') === 'ap';

const find = (wireless: readonly Section[], name: string): Section | undefined => wireless.find((s) => s['.name'] === name);
const bandOf = (wireless: readonly Section[], ap: Section): string => str(find(wireless, str(ap, 'device') ?? ''), 'band') ?? '';

/** The main network's names, bands in order; guest networks' and subnets' own Wi-Fi aren't among them. */
export function wifiNames(wireless: readonly Section[]): WifiName[] {
  const names = new Map<string, WifiName>();
  const aps = wireless
    .filter((s) => isAp(s) && list(s, 'network').includes('lan'))
    .sort((a, b) => bandOf(wireless, a).localeCompare(bandOf(wireless, b)));
  for (const ap of aps) {
    const ssid = str(ap, 'ssid') ?? '';
    if (ssid === '') continue;
    const name = names.get(ssid) ?? { ssid, ifaces: [], hidden: false };
    name.ifaces.push(ap['.name']);
    name.hidden ||= bool(ap, 'hidden');
    names.set(ssid, name);
  }
  return [...names.values()];
}

/** The subnets a password can lead to: Subnets & VLANs' own, as the network config has them. */
export function subnetsOf(network: readonly Section[], milkflint: readonly Section[]): Subnet[] {
  const labels = extraLabels(milkflint);
  return VNET_IDS.filter((id) => network.some((s) => s['.type'] === 'interface' && s['.name'] === id)).map((id) => ({
    id,
    label: labels[id],
  }));
}

/** The access points a wifi-vlan or wifi-station section is on: with no list, every one. */
function onIfaces(s: Section, wireless: readonly Section[]): string[] {
  const set = list(s, 'iface');
  return set.length > 0 ? set : wireless.filter(isAp).map((i) => i['.name']);
}

const overlaps = (a: readonly string[], b: readonly string[]): boolean => a.some((x) => b.includes(x));

/** A hand-written station can use the same ID for different VLANs on different access points. */
function vlansOfStation(station: Section, wireless: readonly Section[]): Section[] {
  const vid = str(station, 'vid');
  if (vid === undefined || vid === '') return [];
  const on = onIfaces(station, wireless);
  return wireless.filter((v) => v['.type'] === 'wifi-vlan' && str(v, 'vid') === vid && overlaps(onIfaces(v, wireless), on));
}

const unchanged = (a: ExtraPassword, b: ExtraPassword): boolean => a.section === b.section && a.net === b.net && a.key === b.key;

/** The extra passwords a name has, as saved, and the access points each is on. */
function savedPasswords(
  wireless: readonly Section[],
  name: Pick<WifiName, 'ifaces'>,
): (ExtraPassword & { ifaces: string[]; vlan: Section })[] {
  return wireless.filter(isType('wifi-station')).flatMap((s) => {
    const key = str(s, 'key');
    const ifaces = onIfaces(s, wireless);
    if (key === undefined || !overlaps(ifaces, name.ifaces) || list(s, 'mac').some((m) => m !== ANY_DEVICE)) return [];
    // Only edit a password with one unambiguous destination across all its access points.
    const [vlan, other] = vlansOfStation(s, wireless);
    if (!vlan || other || !ifaces.every((i) => onIfaces(vlan, wireless).includes(i))) return [];
    const net = VNET_IDS.find((id) => id === list(vlan, 'network')[0]);
    return net === undefined ? [] : [{ section: s['.name'], net, key, ifaces, vlan }];
  });
}

/** The extra passwords a name has, as saved. */
export function passwordsOf(wireless: readonly Section[], name: Pick<WifiName, 'ifaces'>): ExtraPassword[] {
  return savedPasswords(wireless, name).map(({ section, net, key }) => ({ section, net, key }));
}

/** The Wi-Fi names with an extra password leading to a subnet: a way its devices join. */
export function namesLeadingTo(wireless: readonly Section[], net: string): string[] {
  return wifiNames(wireless)
    .filter((name) => passwordsOf(wireless, name).some((p) => p.net === net))
    .map((name) => name.ssid);
}

/**
 * What's wrong with the passwords as edited: which one, and whether it's its
 * password or its subnet.
 */
export function passwordErrors(
  data: Pick<PpskData, 'wireless' | 'subnets'>,
  name: WifiName,
  passwords: readonly ExtraPassword[],
): { index: number; field: 'key' | 'net'; message: string }[] {
  const edited = new Set(passwordsOf(data.wireless, name).map((p) => p.section));
  // the name's own, and those of the stations made elsewhere
  const taken = data.wireless
    .filter(
      (s) =>
        name.ifaces.includes(s['.name']) ||
        (s['.type'] === 'wifi-station' && !edited.has(s['.name']) && overlaps(onIfaces(s, data.wireless), name.ifaces)),
    )
    .map((s) => str(s, 'key'));
  const keyWrong = (key: string, index: number): string | undefined => {
    // a password file holds one line per password, and phones type ASCII
    if (!/^[\x20-\x7e]*$/.test(key)) return tx('ppsk', 'error.characters');
    if (taken.includes(key) || passwords.some((o, i) => i !== index && o.key === key)) return tx('ppsk', 'error.used');
    return keyError('psk2', key);
  };
  return passwords.flatMap((p, index) => {
    const key = keyWrong(p.key, index);
    return [
      ...(key === undefined ? [] : [{ index, field: 'key' as const, message: key }]),
      ...(data.subnets.some((s) => s.id === p.net)
        ? []
        : [{ index, field: 'net' as const, message: tx('ppsk', 'error.subnet') }]),
    ];
  });
}

/**
 * Why a name can't take extra passwords, if it can't. An open network, or one
 * signing people in with a user name, can't just be turned into one with
 * passwords. A raw key (64 digits) is one hostapd loses when it reads the
 * passwords again, and a subnet's interface is named after the access point's.
 */
function nameError(wireless: readonly Section[], name: WifiName): string | undefined {
  const aps = wireless.filter((s) => name.ifaces.includes(s['.name']));
  const key = (ap: Section): string => str(ap, 'key') ?? '';
  if (!aps.every((ap) => /^(psk|sae)/.test(str(ap, 'encryption') ?? '') && keyError('psk2', key(ap)) === undefined))
    return tx('ppsk', 'error.open');
  if (aps.some((ap) => isRawKey(key(ap)))) return tx('ppsk', 'error.rawKey');
  const most = IFNAME_MAX - '-net1'.length;
  const long = aps.map((ap) => str(ap, 'ifname') ?? '').find((ifname) => ifname.length > most);
  return long === undefined ? undefined : tx('ppsk', 'error.ifname', { ifname: long, most });
}

/**
 * The sheet's form: a name's passwords, checked together. With WED on, or on
 * a name that can't take them, passwords can still be removed.
 */
export function passwordsSchema(
  data: PpskData,
  name: WifiName,
): z.ZodType<{ passwords: ExtraPassword[] }, { passwords: ExtraPassword[] }> {
  return z
    .object({ passwords: z.array(z.object({ section: z.string(), net: z.string(), key: z.string() })) })
    .superRefine(({ passwords }, ctx) => {
      for (const { index, field, message } of passwordErrors(data, name, passwords))
        ctx.addIssue({ code: 'custom', path: ['passwords', index, field], message });
      const saved = passwordsOf(data.wireless, name);
      if (passwords.every((p) => saved.some((s) => unchanged(s, p)))) return;
      const blocked = data.wed ? tx('ppsk', 'wed') : nameError(data.wireless, name);
      if (blocked !== undefined) ctx.addIssue({ code: 'custom', path: ['passwords'], message: blocked });
    });
}

/** The first free `ppsk_<net>_<n>`. */
function freeSection(taken: ReadonlySet<string>, net: string): string {
  let n = 1;
  while (taken.has(`ppsk_${net}_${String(n)}`)) n += 1;
  return `ppsk_${net}_${String(n)}`;
}

/** A VLAN ID nothing uses, from the subnet's number on (net2 → 2). */
function freeVlanId(used: ReadonlySet<string>, net: string): string {
  let n = VNET_IDS.findIndex((id) => id === net) + 1;
  while (used.has(String(n))) n += 1;
  return String(n);
}

/** Whether a subnet keeps its Wi-Fi devices apart: as its own Wi-Fi does, or with that off, as its password VLANs do. */
export function keepsApart(wireless: readonly Section[], net: string): boolean {
  const on = wireless.filter((s) => list(s, 'network').includes(net) && !bool(s, 'disabled'));
  const own = on.filter(isAp);
  return (own.length > 0 ? own : on.filter((s) => s['.type'] === 'wifi-vlan')).some((s) => bool(s, 'bridge_isolate'));
}

/**
 * Apply the subnet's isolation to each password VLAN. The bridge checks
 * this flag between ports and mac80211 checks it within the same radio.
 */
export function vlanIsolation(wireless: readonly Section[], net: string, isolate: boolean): Wanted[] {
  return wireless
    .filter((s) => s['.type'] === 'wifi-vlan' && list(s, 'network')[0] === net)
    .map((s) => ({
      config: 'wireless',
      type: 'wifi-vlan',
      name: s['.name'],
      values: { bridge_isolate: isolate ? '1' : undefined },
    }));
}

/** A subnet's wifi-vlan, as it is or as it'll be made. */
interface Vlan {
  net: string;
  suffix: string;
  section: string;
  vid: string;
  ifaces: string[];
  isNew: boolean;
}

/**
 * What saving a name's passwords writes. Each password lists its access
 * points, and each subnet's wifi-vlan is on every one of them; a wifi-vlan
 * made here goes when no password leads to it. A name with extra passwords is
 * set to WPA2-PSK. A password another name has too (one name split in two)
 * stays there as it was: changed or removed here, it's this name's alone.
 */
export function passwordChanges(wireless: readonly Section[], name: WifiName, passwords: readonly ExtraPassword[]): Change[] {
  const saved = savedPasswords(wireless, name);
  const wanted: Wanted[] = [];
  const owned: Owned[] = [];
  const want = (type: string, section: string, values: Values): void => {
    wanted.push({ config: 'wireless', type, name: section, values });
  };
  const sections = new Set(wireless.map((s) => s['.name']));
  const newSection = (net: string): string => {
    const section = freeSection(sections, net);
    sections.add(section);
    return section;
  };

  const vids = new Set(wireless.flatMap((s) => str(s, 'vid') ?? []));
  // netifd also uses the name in <access point>-<name>. Keep the suffix
  // within the four characters allowed for by nameError.
  const suffixes = new Set(
    wireless.filter((s) => s['.type'] === 'wifi-vlan' && overlaps(name.ifaces, onIfaces(s, wireless))).map((s) => str(s, 'name')),
  );
  const newSuffix = (net: string): string => {
    let suffix = net;
    for (let n = 1; suffixes.has(suffix); n++) suffix = 'v' + n.toString(36);
    return suffix;
  };
  // Track both the old and the chosen sections. A band added to a name
  // can force a new ID, in which case the old VLAN must shrink or go.
  const affected = new Map<string, Vlan>();
  const existing = (net: string, s: Section): Vlan => ({
    net,
    suffix: str(s, 'name') ?? '',
    section: s['.name'],
    vid: str(s, 'vid') ?? '',
    ifaces: onIfaces(s, wireless),
    isNew: false,
  });
  const chosen = new Map<string, Vlan>();
  const candidates = [...saved.map((p) => p.vlan), ...wireless];
  const vlanFor = (net: string): Vlan => {
    const known = chosen.get(net);
    if (known !== undefined) return known;
    // one with no VLAN ID or no name of its own does nothing: hostapd isn't told of it
    const s = candidates.find((v) => {
      const suffix = str(v, 'name');
      if (v['.type'] !== 'wifi-vlan' || list(v, 'network')[0] !== net || suffix === undefined || suffix === '') return false;
      const vid = str(v, 'vid');
      if (vid === undefined || vid === '') return false;
      if ([...chosen.values()].some((c) => c.vid === vid || c.suffix === suffix)) return false;
      // VLAN IDs are local to an access point. Extending this VLAN to a
      // new band mustn't take an ID that already has a use on that band.
      const added = name.ifaces.filter((i) => !onIfaces(v, wireless).includes(i));
      return !wireless.some(
        (other) =>
          (other['.type'] === 'wifi-vlan' || other['.type'] === 'wifi-station') &&
          (str(other, 'vid') === vid || (other['.type'] === 'wifi-vlan' && str(other, 'name') === suffix)) &&
          overlaps(added, onIfaces(other, wireless)),
      );
    });
    const vlan =
      s === undefined
        ? { net, suffix: newSuffix(net), section: newSection(net), vid: freeVlanId(vids, net), ifaces: [], isNew: true }
        : existing(net, s);
    vids.add(vlan.vid);
    suffixes.add(vlan.suffix);
    chosen.set(net, vlan);
    affected.set(vlan.section, vlan);
    return vlan;
  };

  const untouched = wireless.filter((s) => s['.type'] === 'wifi-station' && !saved.some((p) => p.section === s['.name']));
  const leads = new Map<string, string[]>();
  const station = (section: string, ifaces: string[], vlan: Vlan, key: string): void => {
    want('wifi-station', section, { iface: ifaces, vid: vlan.vid, key });
    leads.set(vlan.section, [...(leads.get(vlan.section) ?? []), ...ifaces]);
  };

  const elsewhere = (p: { ifaces: string[] }): string[] => p.ifaces.filter((i) => !name.ifaces.includes(i));
  const kept = new Set<string>();
  for (const p of passwords) {
    const vlan = vlanFor(p.net);
    const before = saved.find((s) => s.section === p.section);
    if (
      before !== undefined &&
      (elsewhere(before).length === 0 || (unchanged(before, p) && before.vlan['.name'] === vlan.section))
    ) {
      kept.add(p.section);
      station(p.section, [...new Set([...before.ifaces, ...name.ifaces])], vlan, p.key);
    } else {
      station(newSection(p.net), name.ifaces, vlan, p.key);
    }
  }
  for (const p of saved) {
    const vlan = existing(p.net, p.vlan);
    affected.set(vlan.section, vlan);
    if (kept.has(p.section)) continue;
    const rest = elsewhere(p);
    if (rest.length === 0) owned.push({ config: 'wireless', name: p.section });
    else station(p.section, rest, vlan, p.key);
  }

  for (const vlan of affected.values()) {
    const { net } = vlan;
    // A station we didn't edit keeps the VLAN only on the access points
    // where they already meet. The same ID elsewhere has no bearing on it.
    const used = new Set(leads.get(vlan.section));
    for (const s of untouched) {
      if (str(s, 'vid') !== vlan.vid) continue;
      for (const i of onIfaces(s, wireless)) if (vlan.ifaces.includes(i)) used.add(i);
    }
    // one made here is on exactly its passwords' access points; one made elsewhere only gains any
    const ours = vlan.section.startsWith('ppsk_');
    if (ours && used.size === 0) {
      owned.push({ config: 'wireless', name: vlan.section });
      continue;
    }
    want('wifi-vlan', vlan.section, {
      iface: [...new Set([...vlan.ifaces.filter((i) => !ours || used.has(i)), ...used])],
      ...(vlan.isNew && {
        name: vlan.suffix,
        vid: vlan.vid,
        network: [net],
        bridge_isolate: keepsApart(wireless, net) ? '1' : undefined,
      }),
    });
  }

  if (passwords.length > 0) {
    for (const id of name.ifaces) {
      const ap = find(wireless, id);
      if (isWpa2(str(ap, 'encryption') ?? 'none')) continue;
      // WPA3 has management frame protection by itself: keep it for the devices that can
      want('wifi-iface', id, { encryption: 'psk2+ccmp', ieee80211w: str(ap, 'ieee80211w') ?? '1' });
    }
  }
  return reconcile(wanted, owned, { wireless });
}

/** What removing a subnet writes: its passwords and their wifi-vlan go, and no other wifi-vlan names it. */
export function subnetPasswordRemoval(wireless: readonly Section[], net: string): Change[] {
  const remove = (s: Section): Change => ({ op: 'delete', config: 'wireless', section: s['.name'] });
  const leading = wireless.filter((s) => s['.type'] === 'wifi-vlan' && list(s, 'network')[0] === net);
  const naming = wireless.filter((s) => s['.type'] === 'wifi-vlan' && list(s, 'network').indexOf(net) > 0);
  const stations: Change[] = [];
  for (const s of wireless.filter(isType('wifi-station'))) {
    const matches = vlansOfStation(s, wireless);
    const removed = matches.filter((v) => leading.includes(v));
    if (removed.length === 0) continue;
    const rest = onIfaces(s, wireless).filter(
      (i) => !removed.some((v) => onIfaces(v, wireless).includes(i)) && matches.some((v) => onIfaces(v, wireless).includes(i)),
    );
    stations.push(
      rest.length === 0 ? remove(s) : { op: 'set', config: 'wireless', section: s['.name'], values: { iface: rest } },
    );
  }
  return [
    ...leading.map(remove),
    ...stations,
    ...naming.map((s): Change => ({
      op: 'set',
      config: 'wireless',
      section: s['.name'],
      values: { network: list(s, 'network').filter((n) => n !== net) },
    })),
  ];
}

/** The bands of these access points, as a sentence lists them. */
function bandNames(wireless: readonly Section[], aps: readonly Section[]): string {
  return listFormat().format([...new Set(aps.map((ap) => bandLabel(bandOf(wireless, ap))))].sort());
}

/** The bands of a name its passwords don't work on yet, having got the name since; undefined when there are none. */
export function bandsWithout(wireless: readonly Section[], name: WifiName): string | undefined {
  const saved = savedPasswords(wireless, name);
  const without = wireless.filter(
    (s) => name.ifaces.includes(s['.name']) && saved.some(({ ifaces }) => !ifaces.includes(s['.name'])),
  );
  return without.length === 0 ? undefined : bandNames(wireless, without);
}

/** What hostapd restarts a radio for, of an access point's: its security and its set of VLAN IDs. */
function restartsFor(wireless: readonly Section[], ap: string): string {
  const s = find(wireless, ap);
  const vids = wireless
    .filter((v) => v['.type'] === 'wifi-vlan' && onIfaces(v, wireless).includes(ap))
    .map((v) => str(v, 'vid') ?? '')
    .sort();
  return JSON.stringify([str(s, 'encryption'), str(s, 'ieee80211w'), vids]);
}

/** `wireless` with `changes` made to it, as far as restartsFor reads it. */
function after(wireless: readonly Section[], changes: readonly Change[]): Section[] {
  const out = new Map(wireless.map((s) => [s['.name'], s]));
  for (const c of changes) {
    if (c.op === 'delete') out.delete(c.section);
    else if (c.op === 'add' && c.name !== undefined) out.set(c.name, { '.type': c.type, '.name': c.name, ...c.values });
    else if (c.op === 'set') {
      const s = out.get(c.section);
      if (s !== undefined) out.set(c.section, { ...s, ...c.values });
    }
  }
  return [...out.values()];
}

/** What saving a name's passwords does to devices, a sentence each. */
export function passwordWarnings(wireless: readonly Section[], name: WifiName, passwords: readonly ExtraPassword[]): string[] {
  const changes = passwordChanges(wireless, name, passwords);
  if (changes.length === 0) return [];
  const out: string[] = [];
  const behind = bandsWithout(wireless, name);
  if (passwords.length > 0 && behind !== undefined) out.push(tx('ppsk', 'warning.behind', { bands: behind }));
  if (passwords.length > 0 && name.ifaces.some((i) => !isWpa2(str(find(wireless, i), 'encryption') ?? 'none')))
    out.push(tx('ppsk', 'warning.wpa2'));
  if (passwords.length === 0) out.push(tx('ppsk', 'warning.stays', { ssid: name.ssid }));

  const next = after(wireless, changes);
  const restarting = wireless.filter(
    (s) => isAp(s) && !bool(s, 'disabled') && restartsFor(wireless, s['.name']) !== restartsFor(next, s['.name']),
  );
  if (restarting.length > 0) return [...out, tx('ppsk', 'warning.restart', { bands: bandNames(wireless, restarting) })];

  const now = passwordsOf(wireless, name).map((saved) => ({ saved, edited: passwords.find((p) => p.section === saved.section) }));
  if (now.some(({ saved, edited }) => edited?.key !== saved.key)) out.push(tx('ppsk', 'warning.changed'));
  if (now.some(({ saved, edited }) => edited?.key === saved.key && edited.net !== saved.net))
    out.push(tx('ppsk', 'warning.moved'));
  return out;
}
