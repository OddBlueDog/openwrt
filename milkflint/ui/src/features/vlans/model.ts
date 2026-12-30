import { tx } from '@/i18n/core';
// Subnets & VLANs' form and what a save does. The form holds two things: the
// VLANs (each with its ID, who it's for and its ports, bridge.ts) and the VLAN
// networks' settings (vnet.ts). A save asks each part for the sections it
// needs, merges them (a new network's bridge is both its own and the switch
// side's) and makes one set of changes, so the network restarts once.
// Plain functions, so the tests check them.
import { evaluate } from '@tanstack/react-form';
import { z } from 'zod';
import { type Owned, reconcile, type Wanted } from '@/lib/api/owned';
import { ipToInt } from '@/lib/api/network';
import { listText } from '@/lib/format';
import { type Change, list, type Section } from '@/lib/api/uci';
import { guestRulesForZones } from '../device-control/model';
import { type ExtraId, extraBridge } from '../networks';
import { namesLeadingTo, subnetPasswordRemoval, vlanIsolation } from '../ppsk/model';
import { extraForward, OVPN, ovpnPushRoute } from '../remote-access/sections';
import { lostTargets, subnetTargets } from '../subnet-targets';
import { type GuestId, isGuestNetwork } from '../wifi-guest/guest';
import type { VnetId } from './ids';
import {
  type ExtraBridge,
  type L2Data,
  l2Wanted,
  mainVlan,
  needsFiltering,
  netKey,
  type Owner,
  type PortInfo,
  type VlanEntry,
  vlanOf,
} from './bridge';
import type { Discovery } from './discovery';
import { type PortView, portView, withPortView, withRole } from './ports';
import {
  blankVnet,
  type Range,
  type VnetContext,
  type VnetData,
  vnetErrors,
  vnetFields,
  type VnetForm,
  vnetRemoval,
  vnetWanted,
} from './vnet';

/** The main network (LAN): its VLAN, ports and addresses (the same as LAN & DHCP's). */
export interface MainInfo {
  ipaddr: string | undefined;
  prefix: number | undefined;
  pool: string | undefined;
  /** its Wi-Fi names */
  ssids: string[];
}

/** A subnet made in LuCI: shown as it is, with its ports when it's on a VLAN of the LAN's bridge. */
export interface LuciSubnet {
  /** its interface's name */
  name: string;
  ipaddr: string;
  prefix: number;
  pool: string | undefined;
  ssids: string[];
  /** its device: br-lan.30, br-iot… */
  device: string;
  /** its VLAN's key, when it's on one of the LAN bridge's VLANs */
  vlanKey: string | undefined;
  /** its own bridge's ports, besides the LAN bridge's VLAN */
  ports: string[];
}

/** The main network's name among the ranges others must stay clear of. */
export const mainRangeText = (): string => tx('vlans', 'model.yourMainNetwork');

export interface VlanData {
  l2: L2Data;
  nets: VnetData[];
  main: MainInfo;
  /** Discovery between subnets, as saved. */
  discovery: Discovery;
  /** Subnets set up in LuCI. */
  luci: LuciSubnet[];
  /** LAN ports another bridge has (a LuCI subnet's, say), by port: what has it. */
  elsewhere: Record<string, string>;
  ctx: VnetContext;
  /** There's Wi-Fi, and no radio has a country (a fresh install): none is turned on until one is chosen. */
  noCountry: boolean;
  /** Networks' address ranges besides the VLAN networks': the LAN, guests, the internet port's, a VPN's. */
  used: (Range & { name: string })[];
  /** Ids a new VLAN network may take: no section of the page's or LuCI's has them. */
  freeIds: VnetId[];
  /** Guest network ids a new guest network may take: guest, guest2, guest3 (Home and Device control know them). */
  freeGuestIds: GuestId[];
  /** What the pages call each extra network. */
  labels: Record<ExtraId, string>;
  /** The configs as loaded, for the save. */
  present: {
    network: Section[];
    dhcp: Section[];
    firewall: Section[];
    wireless: Section[];
    milkflint: Section[];
    sqm?: Section[] | undefined;
    openvpn?: Section[] | undefined;
  };
}

const member = z.object({ tagged: z.boolean(), pvid: z.boolean() });
const owner = z.discriminatedUnion('kind', [
  z.object({ kind: z.literal('lan') }),
  z.object({ kind: z.literal('extra'), id: z.string() as z.ZodType<ExtraId> }),
  z.object({ kind: z.literal('iface'), name: z.string() }),
  z.object({ kind: z.literal('none') }),
]) as z.ZodType<Owner, Owner>;
export const vlanEntryFields = z.object({
  key: z.string(),
  vid: z.string(),
  owner,
  local: z.boolean(),
  label: z.string(),
  members: z.record(z.string(), member),
});

export interface VlanForm {
  vlans: VlanEntry[];
  nets: VnetForm[];
}

/** The form as loaded. */
export function toForm(d: VlanData): VlanForm {
  return { vlans: d.l2.vlans, nets: d.nets.map((n) => n.form) };
}

/** A network's parts on the router, or none yet. */
export function netOf(d: VlanData, f: VnetForm): VnetData {
  return d.nets.find((n) => n.id === f.id) ?? blankVnet(f);
}

/** The ranges each VLAN network must stay clear of: the rest of the router's, and the other VLAN networks'. */
export function rangesBesides(d: VlanData, nets: readonly VnetForm[], id: ExtraId | undefined): (Range & { name: string })[] {
  return [
    ...d.used,
    ...nets.flatMap((o) => {
      const ip = ipToInt(o.ipaddr);
      const name = o.label.trim() === '' ? o.id : o.label.trim();
      return o.id === id || ip === undefined ? [] : [{ ip, prefix: Number(o.prefix), name }];
    }),
  ];
}

/** "VLAN 20" or what the VLAN is for: its network's name, or a pass-through's label. */
export function vlanName(v: VlanEntry, d: Pick<VlanData, 'labels'>, nets: readonly VnetForm[]): string {
  switch (v.owner.kind) {
    case 'lan':
      return tx('vlans', 'mainSheet.mainNetwork');
    case 'extra': {
      const id = v.owner.id;
      const label = nets.find((n) => n.id === id)?.label.trim() ?? '';
      return label === '' ? d.labels[id] : label;
    }
    case 'iface':
      return `${v.owner.name} (LuCI)`;
    case 'none':
      return v.label.trim() === '' ? `VLAN ${v.vid}` : v.label.trim();
  }
}

/** Why a network's Wi-Fi can't go on yet. */
export const noCountryText = (): string => tx('vlans', 'model.chooseTheCountryTheRouterIsIn');

/**
 * The form's checks against the router as loaded: VLAN IDs (1 to 4094, one
 * VLAN each), the main network keeping a way in, and each VLAN network's
 * settings against the others as they'll be, its Wi-Fi waiting for a country.
 */
export function vlanFormSchema(d: VlanData): z.ZodType<VlanForm, VlanForm> {
  return z.object({ vlans: z.array(vlanEntryFields), nets: z.array(vnetFields) }).superRefine(({ vlans, nets }, ctx) => {
    vlans.forEach((v, i) => {
      const n = Number(v.vid);
      // no leading zero: 030 would be VLAN 30 written twice (vlan030, br-lan.030), or octal to some readers
      if (!/^[1-9]\d{0,3}$/.test(v.vid) || n > 4094)
        ctx.addIssue({
          code: 'custom',
          path: ['vlans', i, 'vid'],
          message: /^0+\d/.test(v.vid)
            ? tx('vlans', 'model.withoutTheLeadingZero', { n: String(n) })
            : tx('vlans', 'model.aNumberFrom1To4094'),
        });
      else if (vlans.some((o, j) => j !== i && o.vid === v.vid))
        ctx.addIssue({
          code: 'custom',
          path: ['vlans', i, 'vid'],
          message: tx('vlans', 'model.vLANIsTakenPickAnother', { vid: v.vid }),
        });
      if (new TextEncoder().encode(v.label).length > 32)
        ctx.addIssue({ code: 'custom', path: ['vlans', i, 'label'], message: tx('vlans', 'model.useUpTo32Characters') });
      if (v.owner.kind === 'lan' && Object.keys(v.members).length === 0 && d.main.ssids.length === 0)
        ctx.addIssue({
          code: 'custom',
          path: ['vlans', i, 'members'],
          message: tx('vlans', 'model.keepAtLeastOnePortOnThe'),
        });
    });
    nets.forEach((f, i) => {
      // a part unchanged from the router isn't checked: LuCI may allow what these pages don't offer
      const e = vnetErrors(f, netOf(d, f), rangesBesides(d, nets, f.id), d.nets.find((n) => n.id === f.id)?.form, d.ctx.radios);
      for (const [at, message] of Object.entries(e))
        ctx.addIssue({ code: 'custom', path: ['nets', i, ...at.split('.')], message });
      if (d.noCountry && f.wifi.enabled && d.nets.find((n) => n.id === f.id)?.form.wifi.enabled !== true)
        ctx.addIssue({ code: 'custom', path: ['nets', i, 'wifi', 'enabled'], message: noCountryText() });
    });
  });
}

/** The VLANs as they decide the switch: by ID, owner, local and ports (the page's own keys aside). */
function l2Of(vlans: readonly VlanEntry[]): unknown[] {
  return vlans
    .map((v) => ({ vid: v.vid, owner: v.owner, local: v.local, label: v.label, members: v.members }))
    .sort((a, b) => Number(a.vid) - Number(b.vid));
}

/** Whether the switch side changes. */
export function l2Changed(form: VlanForm, saved: VlanForm): boolean {
  return !evaluate(l2Of(form.vlans), l2Of(saved.vlans));
}

/** Merge sections two parts want: their options together, the later part's where both set one. */
export function mergeWanted(all: readonly Wanted[]): Wanted[] {
  const out: Wanted[] = [];
  for (const w of all) {
    const same = out.find((o) => o.config === w.config && o.name === w.name);
    if (same === undefined) out.push({ ...w, values: { ...w.values } });
    else same.values = { ...same.values, ...w.values };
  }
  return out;
}

function targetsOff(form: VlanForm, saved: VlanForm, d: VlanData): Change[] {
  return form.nets.flatMap((f) => {
    const before = saved.nets.find((s) => s.id === f.id);
    if (!before || (before.ipaddr === f.ipaddr && before.prefix === f.prefix)) return [];
    return lostTargets(subnetTargets(f.id, d.present.network, d.present.firewall), before, f);
  });
}

/** Everything a save writes: the networks that changed, the ones removed, and the switch side when it changed. */
export function saveChanges(form: VlanForm, saved: VlanForm, d: VlanData): Change[] {
  const wanted: Wanted[] = [];
  const owned: Owned[] = [];
  const deleted: { config: string; section: string }[] = [];
  const vidOf = (vlans: readonly VlanEntry[], id: ExtraId): string | undefined => vlanOf(vlans, id)?.vid;

  // a network an earlier version made with no bridge section of its own, going on a port now: its bridge is
  // made in the same save (with its name and type, and its interface on it), or the port would lead nowhere
  const bridgeless = (id: ExtraId): boolean => {
    const n = d.nets.find((x) => x.id === id);
    return n !== undefined && !n.deviceFixed && d.l2.extraBridges[id] === undefined;
  };
  const onPorts = (id: ExtraId): boolean => Object.keys(vlanOf(form.vlans, id)?.members ?? {}).length > 0;

  for (const f of form.nets) {
    const before = saved.nets.find((s) => s.id === f.id);
    const vid = vidOf(form.vlans, f.id) ?? '';
    const unchanged = before !== undefined && evaluate(f, before) && vid === vidOf(saved.vlans, f.id);
    if (unchanged && !(bridgeless(f.id) && onPorts(f.id))) continue;
    const part = vnetWanted(f, netOf(d, f), vid, d.ctx);
    // devices on its extra passwords are kept from its own Wi-Fi's as those are from each other
    const hasPpsk = namesLeadingTo(d.present.wireless, f.id).length > 0;
    wanted.push(...part.wanted, ...vlanIsolation(d.present.wireless, f.id, (f.wifi.enabled || hasPpsk) && f.wifi.isolate));
    owned.push(...part.owned);
    deleted.push(...part.deleted);
  }
  const removed = d.nets.filter((n) => !form.nets.some((f) => f.id === n.id));
  const changes = targetsOff(form, saved, d);
  for (const n of removed) {
    const part = vnetRemoval(n, d.ctx.radios, d.present);
    owned.push(...part.owned);
    deleted.push(...part.deleted);
    changes.push(...part.changes);
  }
  const added = form.nets.filter((f) => !d.nets.some((n) => n.id === f.id));
  const addedGuests = added.filter((f) => isGuestNetwork(f.id)).map((f) => f.id);
  if (addedGuests.length > 0) {
    const allGuests = form.nets.filter((f) => isGuestNetwork(f.id)).map((f) => f.id);
    wanted.push(...guestRulesForZones(addedGuests, allGuests, d.present.firewall, d.present.milkflint));
  }

  if (l2Changed(form, saved) || removed.length > 0 || added.length > 0) {
    // the networks' bridges as they'll be: new ones with no ports yet, removed ones gone
    const bridges: Partial<Record<ExtraId, ExtraBridge>> = Object.fromEntries(
      Object.entries(d.l2.extraBridges).filter(([id]) => !removed.some((n) => n.id === id)),
    );
    // a new subnet's bridge, and one a network made by an earlier version never had once it goes on a port: this
    // save makes it (above). One LuCI put on another device has none to give a port
    for (const f of form.nets) {
      const isNew = added.some((a) => a.id === f.id);
      if (isNew || (bridgeless(f.id) && onPorts(f.id)))
        bridges[f.id] ??= { section: `${f.id}_dev`, name: extraBridge(f.id), ports: [] };
    }
    const part = l2Wanted(d.l2, form.vlans, bridges, d.present.network, d.present.milkflint);
    wanted.push(...part.wanted);
    owned.push(...part.owned);
  }

  // a section of another type under a wanted name (made in LuCI) is left alone, rather than overwritten
  const present: Record<string, readonly Section[]> = {
    network: d.present.network,
    dhcp: d.present.dhcp,
    firewall: d.present.firewall,
    wireless: d.present.wireless,
    milkflint: d.present.milkflint,
    ...(d.present.sqm === undefined ? {} : { sqm: d.present.sqm }),
    ...(d.present.openvpn === undefined ? {} : { openvpn: d.present.openvpn }),
  };
  const merged = mergeWanted(wanted);
  const clash = (w: Wanted): boolean => {
    const s = present[w.config]?.find((x) => x['.name'] === w.name);
    return s !== undefined && s['.type'] !== w.type;
  };
  const ok = merged.filter((w) => !clash(w));
  // ... and not deleted either, as a section of ours it isn't
  const clashed = merged.filter(clash);
  const mine = owned.filter((o) => !clashed.some((w) => w.config === o.config && w.name === o.name));
  changes.push(...reconcile(ok, mine, present));
  const gone = new Set(changes.filter((c) => c.op === 'delete').map((c) => `${c.config}.${c.section}`));
  for (const x of deleted) {
    const key = `${x.config}.${x.section}`;
    if (gone.has(key) || ok.some((w) => w.config === x.config && w.name === x.section)) continue;
    if (present[x.config]?.some((s) => s['.name'] === x.section) !== true) continue;
    gone.add(key);
    changes.push({ op: 'delete', config: x.config, section: x.section });
  }
  // Keep OpenVPN Remote Access's pushed routes in step when a subnet it can reach is removed or changes range.
  const ovpnIn = d.present.openvpn?.find((s) => s['.type'] === 'openvpn' && s['.name'] === OVPN);
  if (ovpnIn !== undefined) {
    const curPush = list(ovpnIn, 'push');
    let nextPush = [...curPush];
    for (const n of removed) {
      if (!d.present.firewall.some((s) => s['.name'] === extraForward(OVPN, n.id))) continue;
      const oldRoute = ovpnPushRoute(n.form.ipaddr, Number(n.form.prefix));
      if (oldRoute !== undefined) nextPush = nextPush.filter((p) => p !== oldRoute);
    }
    for (const f of form.nets) {
      const before = saved.nets.find((s) => s.id === f.id);
      if (before === undefined || (f.ipaddr === before.ipaddr && f.prefix === before.prefix)) continue;
      if (!d.present.firewall.some((s) => s['.name'] === extraForward(OVPN, f.id))) continue;
      const oldRoute = ovpnPushRoute(before.ipaddr, Number(before.prefix));
      const newRoute = ovpnPushRoute(f.ipaddr, Number(f.prefix));
      if (oldRoute !== undefined && newRoute !== undefined && oldRoute !== newRoute) {
        nextPush = nextPush.map((p) => (p === oldRoute ? newRoute : p));
      }
    }
    if (nextPush.length !== curPush.length || nextPush.some((p, i) => p !== curPush[i])) {
      changes.push({ op: 'set', config: 'openvpn', section: OVPN, values: { push: nextPush } });
    }
  }
  return changes;
}

/** What a port does now, by name: "Main network", "Trunk: Main untagged, 2 tagged"… */
export function portText(view: PortView, name: (key: string) => string): string {
  switch (view.mode) {
    case 'off':
      return tx('vlans', 'model.notUsed');
    case 'access':
      return name(view.vlan);
    case 'trunk': {
      const tagged = view.tagged.length;
      const t = tx('vlans', 'model.taggedCount', { count: tagged });
      return view.native === undefined
        ? tx('vlans', 'model.trunk', { t })
        : tx('vlans', 'model.trunk2', { value: name(view.native), t });
    }
    case 'custom':
      return tx('vlans', 'model.setInLuCI');
  }
}

/** Each port's view across the VLANs. */
export function portViews(vlans: readonly VlanEntry[], ports: readonly string[]): Record<string, PortView> {
  return Object.fromEntries(ports.map((p) => [p, portView(p, vlans)]));
}

/** The first free VLAN ID from `wish` (counting up), none of `vlans` has. */
export function freeVid(vlans: readonly VlanEntry[], wish: number): string {
  const taken = new Set(vlans.map((v) => v.vid));
  for (let n = wish; n <= 4094; n++) if (!taken.has(String(n))) return String(n);
  for (let n = 2; n < wish; n++) if (!taken.has(String(n))) return String(n);
  return String(wish);
}

/** The guest networks' VLAN IDs: the first guest network 9, then 10, then 11. */
const GUEST_VIDS: Record<GuestId, number> = { guest: 9, guest2: 10, guest3: 11 };

/** A network's VLAN, made when it first gets a port: a guest network's from GUEST_VIDS. */
export function vlanFor(id: ExtraId, vlans: readonly VlanEntry[]): VlanEntry {
  const wish = id in GUEST_VIDS ? GUEST_VIDS[id as GuestId] : 20;
  return { key: netKey(id), vid: freeVid(vlans, wish), owner: { kind: 'extra', id }, local: true, label: '', members: {} };
}

/** A new pass-through VLAN: frames between ports only. Its key is one no other VLAN has, also after a delete. */
export function passThrough(vlans: readonly VlanEntry[]): VlanEntry {
  const taken = vlans
    .map((v) => /^new:(\d+)$/.exec(v.key)?.[1])
    .map(Number)
    .filter((n) => !Number.isNaN(n));
  const n = Math.max(0, ...taken) + 1;
  return { key: `new:${String(n)}`, vid: freeVid(vlans, 100), owner: { kind: 'none' }, local: false, label: '', members: {} };
}

/** "LAN 3 leaves the main network…": the ports a save takes off it, said on their own so a lockout can say it instead. */
export function leavingMainText(form: VlanForm, saved: VlanForm, d: VlanData): string | undefined {
  const leaving = portsLeavingMain(form, saved, d);
  if (leaving.length === 0) return undefined;
  return tx('vlans', 'model.leavingMain', { value: listText(leaving.map((p) => p.label)), count: leaving.length });
}

function portsLeavingMain(form: VlanForm, saved: VlanForm, d: VlanData): PortInfo[] {
  const was = mainVlan(saved.vlans);
  const now = mainVlan(form.vlans);
  return d.l2.ports.filter((p) => was?.members[p.device]?.pvid === true && now?.members[p.device]?.pvid !== true);
}

/**
 * What saving does to devices, a sentence each, for the warning above the
 * save bar: the main network moving onto a VLAN (or off one), ports whose
 * network changes, networks going.
 */
export function saveWarnings(form: VlanForm, saved: VlanForm, d: VlanData): string[] {
  const out: string[] = [];
  if (targetsOff(form, saved, d).length > 0) out.push(tx('lan', 'move.targets'));
  // pairing a subnet turns discovery on, for the pairs that were waiting too
  const paired = form.nets.some((f) => f.mdns && saved.nets.find((s) => s.id === f.id)?.mdns !== true);
  if (paired && !d.discovery.on && d.discovery.links.length > 0) out.push(tx('vlans', 'discovery.savingTurnsItOnForEveryPair'));
  if (d.l2.bridge === undefined) return out;
  const before = needsFiltering(saved.vlans);
  const after = needsFiltering(form.vlans);
  const main = mainVlan(form.vlans);
  if (!before && after && main !== undefined)
    out.push(
      tx('vlans', 'model.yourMainNetworkMovesOntoVLANEverything', { vid: main.vid, name: d.l2.bridge.name, vid2: main.vid }),
    );
  if (before && !after) out.push(tx('vlans', 'model.noPortNeedsAVLANAnyMore'));
  const savedMain = mainVlan(saved.vlans);
  if (before && after && main !== undefined && savedMain !== undefined && main.vid !== savedMain.vid)
    out.push(tx('vlans', 'model.yourMainNetworkMovesFromVLANTo', { vid: savedMain.vid, vid2: main.vid }));
  const changedPorts = d.l2.ports.filter((p) => !evaluate(portView(p.device, form.vlans), portView(p.device, saved.vlans)));
  const leaving = portsLeavingMain(form, saved, d);
  const leavingText = leavingMainText(form, saved, d);
  if (leavingText !== undefined) out.push(leavingText);
  const others = changedPorts.filter((p) => !leaving.includes(p));
  if (others.length > 0) out.push(tx('vlans', 'model.devicesOnReconnect', { value: listText(others.map((p) => p.label)) }));
  for (const n of d.nets) {
    if (form.nets.some((f) => f.id === n.id)) continue;
    out.push(tx('vlans', 'model.goesWithItsAddressesWiFiAnd', { label: n.form.label }));
    if (subnetPasswordRemoval(d.present.wireless, n.id).length > 0)
      out.push(tx('ppsk', 'warning.removed', { label: n.form.label }));
  }
  return out;
}

/**
 * The form without VLAN `key` (a network's or a pass-through's): the ports it
 * was the only network of go back to the main network; a trunk just stops
 * carrying it.
 */
export function withoutVlan(form: VlanForm, key: string): VlanForm {
  const main = mainVlan(form.vlans);
  const ports = [...new Set(form.vlans.flatMap((v) => Object.keys(v.members)))];
  let vlans = form.vlans.filter((v) => v.key !== key);
  for (const p of ports) {
    const before = portView(p, form.vlans);
    const lost = before.mode === 'access' && before.vlan === key;
    if (lost && main !== undefined && main.key !== key) vlans = withPortView(vlans, p, { mode: 'access', vlan: main.key });
  }
  return { ...form, vlans };
}

/**
 * The form with VLAN `key` on no port, its VLAN ID kept for when it has one
 * again: each port it was the only network of goes back to the main network.
 */
export function withoutPorts(form: VlanForm, key: string): VlanForm {
  let vlans = form.vlans;
  const members = vlans.find((v) => v.key === key)?.members ?? {};
  for (const [port, m] of Object.entries(members))
    vlans = m.tagged ? withTagged(vlans, key, port, false) : withPlugged(vlans, key, port, false);
  return { ...form, vlans: vlans.map((v) => (v.key === key ? { ...v, members: {} } : v)) };
}

/** The form without VLAN network `id`: its settings and its VLAN (its own, or the one LuCI put its interface on). */
export function withoutNetwork(form: VlanForm, id: ExtraId): VlanForm {
  const v = vlanOf(form.vlans, id) ?? form.vlans.find((x) => x.owner.kind === 'iface' && x.owner.name === id);
  const rest = v === undefined ? form : withoutVlan(form, v.key);
  return { ...rest, nets: rest.nets.filter((n) => n.id !== id) };
}

/** The form with network `id` given its VLAN if it has none yet (a guest network getting its first port). */
export function withEntry(form: VlanForm, id: ExtraId): VlanForm {
  if (vlanOf(form.vlans, id) !== undefined) return form;
  return { ...form, vlans: [...form.vlans, vlanFor(id, form.vlans)] };
}

/** Whether devices plugged into `port` are on VLAN `key`: it's the port's untagged, primary VLAN. */
export function isPlugged(vlans: readonly VlanEntry[], key: string, port: string): boolean {
  const m = vlans.find((x) => x.key === key)?.members[port];
  return m !== undefined && !m.tagged && m.pvid;
}

/** The ports devices plug into to be on VLAN `key`, in the board's order. */
export function pluggedPorts(vlans: readonly VlanEntry[], key: string, order: readonly string[]): string[] {
  return order.filter((p) => isPlugged(vlans, key, p));
}

/** The ports that carry VLAN `key` tagged, for a managed switch or access point. */
export function taggedPorts(vlans: readonly VlanEntry[], key: string, order: readonly string[]): string[] {
  const v = vlans.find((x) => x.key === key);
  return v === undefined ? [] : order.filter((p) => v.members[p]?.tagged === true);
}

/**
 * `vlans` with devices plugged into `port` joining VLAN `key` (on) or not.
 * Taken off, a port goes back to the main network (untagged beside what it
 * carries tagged, unless the main network is one of those); the main
 * network's own port is left unused instead.
 */
export function withPlugged<T extends VlanEntry>(vlans: readonly T[], key: string, port: string, on: boolean): T[] {
  if (on && portView(port, vlans).mode === 'custom') {
    // set up in LuCI's own way (untagged in two VLANs, say): now its one untagged VLAN, what it has tagged kept
    const tagged = vlans.filter((v) => v.key !== key && v.members[port]?.tagged === true && !v.members[port].pvid);
    const keys = tagged.map((v) => v.key);
    return withPortView(
      vlans,
      port,
      keys.length > 0 ? { mode: 'trunk', native: key, tagged: keys } : { mode: 'access', vlan: key },
    );
  }
  if (on) return withRole(vlans, key, port, 'untagged');
  const next = withRole(vlans, key, port, 'off');
  const main = mainVlan(next);
  if (main === undefined || main.key === key) return next;
  const view = portView(port, next);
  const bare = view.mode === 'off' || (view.mode === 'trunk' && view.native === undefined && !view.tagged.includes(main.key));
  return bare ? withRole(next, main.key, port, 'untagged') : next;
}

/** `vlans` with `port` carrying VLAN `key` tagged (on) or not, what else it carries kept. */
export function withTagged<T extends VlanEntry>(vlans: readonly T[], key: string, port: string, on: boolean): T[] {
  return withRole(vlans, key, port, on ? 'tagged' : 'off');
}
