// The switch side of VLANs: the LAN's bridge (br-lan, the Flint 2's five LAN
// ports) and the VLANs it carries, as OpenWrt's DSA guide sets them up and
// LuCI's bridge VLAN filtering shows them. With no VLAN in use the bridge is
// plain and the LAN is on br-lan itself. Once a port needs one, every VLAN is
// a bridge-vlan section (VLAN ID, ports with flags) and the LAN moves to its
// VLAN's device, br-lan.1. Each other network keeps a bridge of its own and
// takes its VLAN's device as a port (br-guest gets br-lan.9), so its Wi-Fi,
// its speed limit and every page that knows it stay as they were. A VLAN no
// network uses only passes frames between ports (LuCI's Local off).
// Plain functions over UCI sections, so the tests check every case.
import type { Owned, Wanted } from '@/lib/api/owned';
import { bool, list, type Section, str } from '@/lib/api/uci';
import { type ExtraId, isExtraNetwork } from '../networks';
import { VLAN_META_TYPE } from './ids';
import { type KeyedMembers, type Member, type Members, membersOf, specsOf } from './ports';

/** Who a VLAN is for. */
export type Owner =
  /** the main network (LAN) */
  | { kind: 'lan' }
  /** a guest or VLAN network: its bridge has the VLAN's device as a port */
  | { kind: 'extra'; id: ExtraId }
  /** a network set up in LuCI on the VLAN's device (br-lan.30): kept, its VLAN ID followed */
  | { kind: 'iface'; name: string }
  /** no network here: frames only pass between its ports */
  | { kind: 'none' };

export interface VlanEntry extends KeyedMembers {
  /** Its bridge-vlan section's name, or a key of the page's own for one not saved yet. */
  key: string;
  /** 1 to 4094, as typed. */
  vid: string;
  owner: Owner;
  /** The router has a device on it (br-lan.20), so a network can use it; LuCI's "Local". */
  local: boolean;
  /** A pass-through VLAN's label (milkflint.vlan<vid>); others are named by their network. */
  label: string;
}

/** The LAN's bridge as configured. */
export interface Bridge {
  /** its device section */
  section: string;
  /** its device name: br-lan */
  name: string;
  /** its `ports` option */
  ports: string[];
  /** VLAN filtering is on: it has VLANs (or LuCI's switch is set) */
  filtering: boolean;
}

/** An extra network's own bridge, as configured. */
export interface ExtraBridge {
  section: string;
  name: string;
  ports: string[];
}

/** A port the page sets: the board's LAN ports, then any other the bridge has. */
export interface PortInfo {
  device: string;
  /** "LAN 1", or the device's own name */
  label: string;
}

/** What the page reads of the switch side. */
export interface L2Data {
  /** undefined: the LAN isn't on a bridge (set up by hand), so there's nothing to split */
  bridge: Bridge | undefined;
  ports: PortInfo[];
  /** each extra network's bridge that's set up, by its id */
  extraBridges: Partial<Record<ExtraId, ExtraBridge>>;
  /** the bridge-vlan sections of the LAN's bridge, by name */
  sections: string[];
  /** the VLANs as loaded */
  vlans: VlanEntry[];
}

/** The page's key for the main network's VLAN while there are no VLAN sections. */
export const MAIN_KEY = 'main';

/** The page's key for a network's VLAN that has no section (yet). */
export function netKey(id: ExtraId): string {
  return `net:${id}`;
}

/** "br-lan.20" -> ["br-lan", "20"] when `bridge` is the part before the dot. */
function vlanDevice(device: string | undefined, bridge: string): string | undefined {
  if (device?.startsWith(`${bridge}.`) !== true) return undefined;
  const vid = device.slice(bridge.length + 1);
  return /^\d{1,4}$/.test(vid) ? vid : undefined;
}

function portLabel(device: string): string {
  const lan = /^lan(\d+)$/.exec(device);
  return lan === null ? device : `LAN ${lan[1] ?? ''}`;
}

/**
 * The section of a bridge by its name: a typeless section with the same name
 * (a VLAN device's own MTU or MAC address, set in LuCI or on Interfaces &
 * devices) isn't the bridge.
 */
function bridgeNamed(network: readonly Section[], name: string | undefined): Section | undefined {
  return name === undefined
    ? undefined
    : network.find((s) => s['.type'] === 'device' && str(s, 'type') === 'bridge' && str(s, 'name') === name);
}

/**
 * The switch side as configured: the LAN's bridge, its ports and VLANs, and
 * which network each VLAN is for. `builtin` is the board's port list
 * (`luci getBuiltinEthernetPorts`); `extraDevices` each extra network's
 * bridge name (br-guest, br-net1).
 */
export function readL2(
  network: readonly Section[],
  milkflint: readonly Section[],
  builtin: readonly { role: string; device: string }[],
  extraDevices: Readonly<Partial<Record<ExtraId, string>>>,
): L2Data {
  const lan = network.find((s) => s['.type'] === 'interface' && s['.name'] === 'lan');
  const lanDevice = str(lan, 'device');
  let bridgeSection = bridgeNamed(network, lanDevice);
  let mainVid: string | undefined;
  if (bridgeSection === undefined && lanDevice !== undefined) {
    // br-lan.1: the LAN on its VLAN's device
    const dot = lanDevice.lastIndexOf('.');
    const base = dot < 0 ? undefined : lanDevice.slice(0, dot);
    const s = bridgeNamed(network, base);
    if (base !== undefined && s !== undefined && vlanDevice(lanDevice, base) !== undefined) {
      bridgeSection = s;
      mainVid = vlanDevice(lanDevice, base);
    }
  }
  const extraBridges: Partial<Record<ExtraId, ExtraBridge>> = {};
  for (const [id, name] of Object.entries(extraDevices) as [ExtraId, string | undefined][]) {
    const s = bridgeNamed(network, name);
    if (s !== undefined && name !== undefined) extraBridges[id] = { section: s['.name'], name, ports: list(s, 'ports') };
  }
  if (bridgeSection === undefined) {
    return { bridge: undefined, ports: [], extraBridges, sections: [], vlans: [] };
  }
  const name = str(bridgeSection, 'name') ?? '';
  const bridgePorts = list(bridgeSection, 'ports');
  const vlanSections = network.filter((s) => s['.type'] === 'bridge-vlan' && str(s, 'device') === name);
  // LuCI's VLAN filtering box ticked with no VLANs in it is still one network: the kernel puts
  // every port untagged on VLAN 1 (its default PVID), so it reads as plain
  const filtering = vlanSections.length > 0;
  const ports: PortInfo[] = [
    ...builtin.filter((p) => p.role !== 'wan').map((p) => p.device),
    ...bridgePorts.filter((p) => !builtin.some((b) => b.device === p)),
  ].map((device) => ({ device, label: portLabel(device) }));
  const bridge: Bridge = { section: bridgeSection['.name'], name, ports: bridgePorts, filtering };

  const ownerOf = (vid: string): Owner => {
    if (vid === (mainVid ?? '1')) return { kind: 'lan' };
    const device = `${name}.${vid}`;
    const extra = (Object.entries(extraBridges) as [ExtraId, ExtraBridge][]).find(([, b]) => b.ports.includes(device));
    if (extra !== undefined) return { kind: 'extra', id: extra[0] };
    const iface = network.find((s) => s['.type'] === 'interface' && s['.name'] !== 'lan' && str(s, 'device') === device);
    return iface === undefined ? { kind: 'none' } : { kind: 'iface', name: iface['.name'] };
  };
  const labelOf = (vid: string): string =>
    str(
      milkflint.find((s) => s['.type'] === VLAN_META_TYPE && s['.name'] === `vlan${vid}`),
      'label',
    ) ?? '';

  let vlans: VlanEntry[];
  if (!filtering) {
    // plain: every port of the bridge is the LAN's, untagged
    const members: Members = Object.fromEntries(bridgePorts.map((p) => [p, { tagged: false, pvid: true }]));
    vlans = [{ key: MAIN_KEY, vid: '1', owner: { kind: 'lan' }, local: true, label: '', members }];
  } else {
    vlans = vlanSections.map((s): VlanEntry => {
      const vid = str(s, 'vlan') ?? '';
      return {
        key: s['.name'],
        vid,
        owner: ownerOf(vid),
        local: bool(s, 'local', true),
        label: labelOf(vid),
        members: membersOf(list(s, 'ports')),
      };
    });
    if (!vlans.some((v) => v.owner.kind === 'lan')) {
      vlans.unshift({ key: MAIN_KEY, vid: mainVid ?? '1', owner: { kind: 'lan' }, local: true, label: '', members: {} });
    }
  }
  // a network whose bridge has a VLAN device the bridge has no section for: its VLAN, with no ports yet
  for (const [id, b] of Object.entries(extraBridges) as [ExtraId, ExtraBridge][]) {
    if (vlans.some((v) => v.owner.kind === 'extra' && v.owner.id === id)) continue;
    const vid = b.ports.map((p) => vlanDevice(p, name)).find((x) => x !== undefined);
    if (vid !== undefined)
      vlans.push({ key: netKey(id), vid, owner: { kind: 'extra', id }, local: true, label: '', members: {} });
  }
  return { bridge, ports, extraBridges, sections: vlanSections.map((s) => s['.name']), vlans };
}

/** The main network's VLAN. */
export function mainVlan<T extends VlanEntry>(vlans: readonly T[]): T | undefined {
  return vlans.find((v) => v.owner.kind === 'lan');
}

/** A network's VLAN, if it has one. */
export function vlanOf<T extends VlanEntry>(vlans: readonly T[], id: ExtraId): T | undefined {
  return vlans.find((v) => v.owner.kind === 'extra' && v.owner.id === id);
}

function hasPorts(v: VlanEntry): boolean {
  return Object.keys(v.members).length > 0;
}

/**
 * Whether the bridge needs VLAN filtering: something other than every port
 * on the main network, untagged, on VLAN 1. Without it the bridge goes back
 * to plain, as OpenWrt sets it up.
 */
export function needsFiltering(vlans: readonly VlanEntry[]): boolean {
  const main = mainVlan(vlans);
  if (main?.vid !== '1') return true;
  if (Object.values(main.members).some((m) => m.tagged || !m.pvid)) return true;
  return vlans.some((v) => v !== main && (hasPorts(v) || v.owner.kind === 'iface'));
}

/** The VLAN device a network's bridge takes as a port, while its VLAN has ports. */
export function attachment(vlans: readonly VlanEntry[], id: ExtraId, bridge: string): string | undefined {
  const v = vlanOf(vlans, id);
  return v !== undefined && hasPorts(v) ? `${bridge}.${v.vid}` : undefined;
}

/** A free section name for a VLAN: vlan20, else vlan20_2… */
function sectionName(vid: string, taken: ReadonlySet<string>): string {
  let name = `vlan${vid}`;
  for (let n = 2; taken.has(name); n++) name = `vlan${vid}_${String(n)}`;
  return name;
}

/**
 * The sections the switch side needs for `vlans`, and those it keeps (so one
 * no longer wanted is deleted). `bridges` are the extra networks' bridges as
 * they'll be after this save: one being added is there with no ports, one
 * being removed isn't. The caller merges these with the networks' own
 * (plan.ts), as a new network's bridge is both.
 */
export function l2Wanted(
  d: Pick<L2Data, 'bridge' | 'ports' | 'sections'>,
  vlans: readonly VlanEntry[],
  bridges: Readonly<Partial<Record<ExtraId, ExtraBridge>>>,
  network: readonly Section[],
  milkflint: readonly Section[],
): { wanted: Wanted[]; owned: Owned[] } {
  const bridge = d.bridge;
  if (bridge === undefined) return { wanted: [], owned: [] };
  const order = d.ports.map((p) => p.device);
  const wanted: Wanted[] = [];
  const filtering = needsFiltering(vlans);
  const main = mainVlan(vlans);

  // the bridge's ports: every port in some VLAN, in the board's order; ports the page doesn't set stay
  const used = new Set(vlans.flatMap((v) => Object.keys(v.members)));
  wanted.push({
    config: 'network',
    type: 'device',
    name: bridge.section,
    values: {
      ports: [...order.filter((p) => used.has(p)), ...bridge.ports.filter((p) => !order.includes(p))],
      vlan_filtering: filtering ? '1' : undefined,
    },
  });

  // each network's bridge: its VLAN's device, or none
  for (const [id, b] of Object.entries(bridges) as [ExtraId, ExtraBridge][]) {
    if (!isExtraNetwork(id)) continue;
    const want = filtering ? attachment(vlans, id, bridge.name) : undefined;
    const kept = b.ports.filter((p) => vlanDevice(p, bridge.name) === undefined);
    wanted.push({
      config: 'network',
      type: 'device',
      name: b.section,
      values: { ports: want === undefined ? kept : [...kept, want] },
    });
  }

  // the LAN onto its VLAN's device (or back), and any other network on the same device with it (a LuCI alias, a lan6)
  const lanDevice = str(
    network.find((s) => s['.type'] === 'interface' && s['.name'] === 'lan'),
    'device',
  );
  const lanNext = filtering && main !== undefined ? `${bridge.name}.${main.vid}` : bridge.name;
  wanted.push({ config: 'network', type: 'interface', name: 'lan', values: { device: lanNext } });
  for (const s of network) {
    if (s['.type'] === 'interface' && s['.name'] !== 'lan' && lanDevice !== undefined && str(s, 'device') === lanDevice)
      wanted.push({ config: 'network', type: 'interface', name: s['.name'], values: { device: lanNext } });
  }

  const owned: Owned[] = d.sections.map((name) => ({ config: 'network', name }));
  if (filtering) {
    const taken = new Set(network.map((s) => s['.name']));
    for (const v of vlans) {
      // a VLAN nothing uses goes: one with no ports, unless it's the LAN's or a LuCI network's
      if (!hasPorts(v) && v.owner.kind !== 'lan' && v.owner.kind !== 'iface') continue;
      const name = d.sections.includes(v.key) ? v.key : sectionName(v.vid, taken);
      taken.add(name);
      wanted.push({
        config: 'network',
        type: 'bridge-vlan',
        name,
        values: { device: bridge.name, vlan: v.vid, ports: specsOf(v.members, order), local: v.local ? undefined : '0' },
      });
      // a LuCI network on a VLAN follows its VLAN ID
      if (v.owner.kind === 'iface')
        wanted.push({ config: 'network', type: 'interface', name: v.owner.name, values: { device: `${bridge.name}.${v.vid}` } });
    }
  }

  // pass-through VLANs' labels
  for (const v of filtering ? vlans : []) {
    if (v.owner.kind === 'none' && hasPorts(v) && v.label.trim() !== '')
      wanted.push({ config: 'milkflint', type: VLAN_META_TYPE, name: `vlan${v.vid}`, values: { label: v.label.trim() } });
  }
  for (const s of milkflint) if (s['.type'] === VLAN_META_TYPE) owned.push({ config: 'milkflint', name: s['.name'] });

  return { wanted, owned };
}

/** A membership's flags in LuCI's words: "Untagged, primary", "Tagged". */
export function memberText(m: Member | undefined): string {
  if (m === undefined) return 'Not a member';
  return `${m.tagged ? 'Tagged' : 'Untagged'}${m.pvid ? ', primary' : ''}`;
}
