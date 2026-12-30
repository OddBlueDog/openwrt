import { tx } from '@/i18n/core';
// The Subnets tab's list: every network the router hands addresses out on,
// a box each. The main network first (VLAN 1, its
// addresses the LAN's), then the guest networks (they appear here once Guest
// Wi-Fi makes them), the subnets made here, and those made in LuCI. Each row
// says how a device gets on it: its Wi-Fi names, the ports devices plug
// into, and the ports that carry it tagged to a switch or access point.
// Plain functions, so the tests check them.
import { inSubnet } from '@/lib/api/network';
import { formErrors } from '@/lib/form/errors';
import { listText } from '@/lib/format';
import { namesLeadingTo } from '../ppsk/model';
import { type LanForm, lanSchema } from '../lan/model';
import { EXTRA_IDS, type ExtraId } from '../networks';
import { isGuestNetwork } from '../wifi-guest/guest';
import { mainVlan, type PortInfo, vlanOf, type VlanEntry } from './bridge';
import { mainRangeText, pluggedPorts, rangesBesides, taggedPorts, type VlanData, vlanFor, type VlanForm } from './model';
import type { Access, VnetForm } from './vnet';

/** What a row opens. */
export type SubnetTarget =
  | { kind: 'main' }
  | { kind: 'net'; id: ExtraId }
  /** a LuCI network on one of the LAN bridge's VLANs: its VLAN's sheet */
  | { kind: 'vlan'; key: string }
  /** a LuCI network elsewhere: shown as it is */
  | { kind: 'luci'; name: string };

export interface SubnetRow {
  key: string;
  title: string;
  /** what it is, when its name doesn't say: "Your devices", "Guest Wi-Fi", "Set up in LuCI" */
  role: string | undefined;
  ipaddr: string | undefined;
  prefix: number | undefined;
  /** "100–249" (a /24's host numbers), the addresses in full otherwise; undefined: no DHCP */
  pool: string | undefined;
  wifi: string[];
  /** the ports devices plug into to join it, as labels */
  plugged: string[];
  /** the ports that carry it tagged */
  tagged: string[];
  vid: string | undefined;
  /** its VLAN's key in the form, when it has one there */
  vkey: string | undefined;
  /** the main network's: VLAN 1 here, changed only on the VLANs tab */
  vidLocked: boolean;
  /** a port carries its VLAN (a Wi-Fi-only subnet's ID waits for one) */
  vidInUse: boolean;
  /** the main network finds its speakers, TVs and printers */
  discovery: boolean;
  /** what it may reach, in a few words; undefined where the firewall is set in LuCI */
  reach: string | undefined;
  /** whether it has the internet; undefined where the firewall is set in LuCI */
  internet: boolean | undefined;
  /** added in a sheet but not saved yet */
  unsaved: boolean;
  target: SubnetTarget;
}

/** What the firewall lets a network reach, in a few words: "Internet only", "No internet · your devices reach it". */
export function reachText(a: Pick<Access, 'internet' | 'toLan' | 'fromLan'>): string {
  const internet =
    a.internet === 'full'
      ? tx('vlans', 'subnetSheet.internet')
      : a.internet === 'no-upstream'
        ? tx('vlans', 'subnets.internetNotTheModemsNetwork')
        : tx('vlans', 'subnets.noInternet');
  const lan =
    a.toLan && a.fromLan
      ? tx('vlans', 'subnets.yourDevicesBothWays')
      : a.toLan
        ? tx('vlans', 'subnets.reachesYourDevices')
        : a.fromLan
          ? tx('vlans', 'subnets.yourDevicesReachIt')
          : undefined;
  if (lan === undefined) return a.internet === 'full' ? tx('vlans', 'subnets.internetOnly') : internet;
  return `${internet} · ${lan}`;
}

/** "LAN 1–3 and LAN 5": a run of LAN ports said once; other ports by name. */
export function portsText(labels: readonly string[]): string {
  const nums: number[] = [];
  const others: string[] = [];
  for (const l of labels) {
    const m = /^LAN (\d+)$/.exec(l);
    if (m === null) others.push(l);
    else nums.push(Number(m[1]));
  }
  nums.sort((a, b) => a - b);
  const items: string[] = [];
  for (let i = 0; i < nums.length;) {
    let j = i;
    while (j + 1 < nums.length && nums[j + 1] === (nums[j] ?? 0) + 1) j++;
    // three or more in a row as a range; two are said each
    if (j - i >= 2) items.push(tx('vlans', 'subnets.lAN', { value: String(nums[i]), value2: String(nums[j]) }));
    else for (let k = i; k <= j; k++) items.push(`LAN ${String(nums[k])}`);
    i = j + 1;
  }
  return listText([...items, ...others]);
}

/** A pool as the rows show it: ".100–.249" for a /24's host numbers, the addresses in full otherwise. */
export function poolLabel(pool: string): string {
  const m = /^(\d+)–(\d+)$/.exec(pool);
  return m === null ? pool : `.${m[1] ?? ''}–.${m[2] ?? ''}`;
}

/** The Wi-Fi names a subnet broadcasts: one, or each band's own. */
export function wifiNames(f: Pick<VnetForm, 'wifi'>): string[] {
  if (!f.wifi.enabled) return [];
  if (f.wifi.same) return [f.wifi.creds.ssid];
  const on = Object.entries(f.wifi.bands).flatMap(([radio, yes]) => (yes ? [f.wifi.own[radio]?.ssid ?? f.wifi.creds.ssid] : []));
  return [...new Set(on)];
}

/** "100–249" for a /24, the addresses in full otherwise; undefined without DHCP. */
export function vnetPool(f: Pick<VnetForm, 'dhcp' | 'prefix' | 'dhcpFrom' | 'dhcpTo'>): string | undefined {
  if (!f.dhcp) return undefined;
  if (f.prefix !== '24') return `${f.dhcpFrom}–${f.dhcpTo}`;
  const last = (ip: string): string => ip.split('.').at(-1) ?? ip;
  return `${last(f.dhcpFrom)}–${last(f.dhcpTo)}`;
}

function labelsOf(ports: readonly PortInfo[], devices: readonly string[]): string[] {
  return devices.map((d) => ports.find((p) => p.device === d)?.label ?? d);
}

/** Every subnet as the form has it now: main, guests, this page's, LuCI's. */
export function subnetRows(d: VlanData, form: VlanForm): SubnetRow[] {
  const order = d.l2.ports.map((p) => p.device);
  const on = (v: VlanEntry | undefined): Pick<SubnetRow, 'plugged' | 'tagged' | 'vidInUse'> => {
    if (v === undefined) return { plugged: [], tagged: [], vidInUse: false };
    const plugged = labelsOf(d.l2.ports, pluggedPorts(form.vlans, v.key, order));
    const tagged = labelsOf(d.l2.ports, taggedPorts(form.vlans, v.key, order));
    return { plugged, tagged, vidInUse: plugged.length + tagged.length > 0 };
  };
  const main = mainVlan(form.vlans);
  const rows: SubnetRow[] = [
    {
      key: 'main',
      title: tx('vlans', 'mainSheet.mainNetwork'),
      role: tx('vlans', 'subnets.yourDevices'),
      ipaddr: d.main.ipaddr,
      prefix: d.main.prefix,
      pool: d.main.pool,
      wifi: d.main.ssids,
      ...on(main),
      // with no bridge to put VLANs on there's no VLAN to show
      vid: d.l2.bridge === undefined ? undefined : (main?.vid ?? '1'),
      vkey: main?.key,
      vidLocked: true,
      reach: tx('vlans', 'subnets.internetTheRoutersPages'),
      internet: true,
      discovery: false,
      unsaved: false,
      target: { kind: 'main' },
    },
  ];
  // the guest networks first, then the others, as EXTRA_IDS orders them
  const nets = [...form.nets].sort((a, b) => EXTRA_IDS.indexOf(a.id) - EXTRA_IDS.indexOf(b.id));
  for (const f of nets) {
    // one LuCI put on a VLAN of the LAN's bridge (br-lan.3) is on that VLAN, which LuCI's own row has
    const fixed = d.nets.find((n) => n.id === f.id)?.deviceFixed === true;
    const v = vlanOf(form.vlans, f.id) ?? form.vlans.find((x) => x.owner.kind === 'iface' && x.owner.name === f.id);
    rows.push({
      key: f.id,
      title: f.label.trim() === '' ? f.id : f.label.trim(),
      role: isGuestNetwork(f.id) ? tx('vlans', 'subnetSheet.guestWiFi') : undefined,
      ipaddr: f.ipaddr,
      prefix: Number(f.prefix),
      pool: vnetPool(f),
      wifi: [...new Set([...wifiNames(f), ...namesLeadingTo(d.present.wireless, f.id)])],
      ...on(v),
      // a guest network with no VLAN yet: the one its first port gives it (9, 10 or 11)
      vid: v?.vid ?? (fixed ? undefined : vlanFor(f.id, form.vlans).vid),
      vkey: v?.key,
      vidLocked: false,
      reach: reachText(f),
      internet: f.internet !== 'none',
      // saving a new pair turns discovery on
      discovery: f.mdns && (d.discovery.on || d.nets.find((n) => n.id === f.id)?.form.mdns !== true),
      unsaved: !d.nets.some((n) => n.id === f.id),
      target: { kind: 'net', id: f.id },
    });
  }
  for (const l of d.luci) {
    const v = l.vlanKey === undefined ? undefined : form.vlans.find((x) => x.key === l.vlanKey);
    // its VLAN's ports, and any its own bridge has beside that
    const vlan = on(v);
    const ports = { ...vlan, plugged: [...vlan.plugged, ...labelsOf(d.l2.ports, l.ports)] };
    rows.push({
      key: `luci:${l.name}`,
      title: l.name,
      role: tx('vlans', 'subnets.inLuci'),
      ipaddr: l.ipaddr,
      prefix: l.prefix,
      pool: l.pool,
      wifi: l.ssids,
      ...ports,
      vid: v?.vid,
      vkey: v?.key,
      vidLocked: false,
      reach: undefined,
      internet: undefined,
      discovery: false,
      unsaved: false,
      target: v === undefined ? { kind: 'luci', name: l.name } : { kind: 'vlan', key: v.key },
    });
  }
  return rows;
}

/** What each network is called, by its logical name. */
export function networkNames(rows: readonly Pick<SubnetRow, 'key' | 'title' | 'target'>[]): Map<string, string> {
  return new Map(
    rows.map((r) => [
      r.target.kind === 'main' ? 'lan' : r.target.kind === 'net' ? r.target.id : r.key.replace(/^luci:/, ''),
      r.title,
    ]),
  );
}

/** How many devices hold an address in each row's subnet now, by its key. */
export function devicesOn(
  rows: readonly Pick<SubnetRow, 'key' | 'ipaddr' | 'prefix'>[],
  leases: readonly { ipaddr?: string | undefined }[],
): Record<string, number> {
  return Object.fromEntries(
    rows.map((r) => [
      r.key,
      r.ipaddr === undefined || r.prefix === undefined
        ? 0
        : leases.filter((l) => l.ipaddr !== undefined && inSubnet(l.ipaddr, r.ipaddr ?? '', r.prefix ?? 24)).length,
    ]),
  );
}

/** Whether a device can get on it at all: a Wi-Fi name, a port, or a tagged port. */
export function reachable(r: Pick<SubnetRow, 'wifi' | 'plugged' | 'tagged'>): boolean {
  return r.wifi.length + r.plugged.length + r.tagged.length > 0;
}

/** The network address and size: "192.168.20.0/24". */
export function networkText(ipaddr: string | undefined, prefix: number | undefined): string | undefined {
  if (ipaddr === undefined || prefix === undefined) return undefined;
  const parts = ipaddr.split('.').map(Number);
  if (parts.length !== 4 || parts.some((n) => Number.isNaN(n))) return undefined;
  const n = parts.reduce((a, b) => a * 256 + b, 0);
  const size = 2 ** (32 - prefix);
  const base = Math.floor(n / size) * size;
  return `${[24, 16, 8, 0].map((s) => String(Math.floor(base / 2 ** s) % 256)).join('.')}/${String(prefix)}`;
}

/**
 * The LAN's settings checked as LAN & DHCP checks them, and a new address or
 * size kept clear of every other network's range (one already set is left
 * to the page that set it, so it doesn't block a DHCP or port change).
 */
export function mainErrors(
  lan: LanForm,
  saved: LanForm,
  d: VlanData,
  nets: readonly VnetForm[],
): Partial<Record<string, string>> {
  const taken = rangesBesides(d, nets, undefined).filter((u) => u.name !== mainRangeText());
  return formErrors(lanSchema(saved, taken), lan);
}

/** The fold's line: "VLAN 20 · tagged on LAN 5", "VLAN 20 · not on a tagged port". */
export function trunkSummary(vid: string, tagged: readonly string[]): string {
  return tagged.length === 0
    ? tx('vlans', 'subnets.vLANNotOnATaggedPort', { vid })
    : tx('vlans', 'subnets.vLANTaggedOn', { vid, value: portsText(tagged) });
}
