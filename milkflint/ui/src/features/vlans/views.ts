// What the Subnets boxes, the port table and the map draw, from the same
// rows and VLANs: each VLAN's colour, how each port carries a subnet, and the
// map's lines. Plain functions, so the tests check them.
import { mainVlan, type PortInfo, type VlanEntry } from './bridge';
import type { Role } from './ports';
import { networkText, type SubnetRow, type SubnetTarget } from './subnets';

/** One of the theme's six series colours, or none: past six a VLAN is told by its number and name alone. */
export type Tint = 1 | 2 | 3 | 4 | 5 | 6 | undefined;

/** The networks with a colour of their own, so one keeps it whatever is added or removed beside it. */
const OWN_TINT: Readonly<Record<string, Tint>> = { guest: 2, net1: 3, net2: 4, net3: 5, net4: 6 };

/** Each VLAN's colour, by its key. The main network and the first subnets have their own; the rest take what's free, by VLAN ID. */
export function vlanTints(vlans: readonly VlanEntry[]): Readonly<Record<string, Tint>> {
  const out: Record<string, Tint> = {};
  const main = mainVlan(vlans);
  for (const v of vlans) {
    if (v === main) out[v.key] = 1;
    else if (v.owner.kind === 'extra') out[v.key] = OWN_TINT[v.owner.id];
  }
  const taken = new Set(Object.values(out));
  const free = ([1, 2, 3, 4, 5, 6] as const).filter((t) => !taken.has(t));
  const rest = vlans.filter((v) => out[v.key] === undefined).sort((a, b) => Number(a.vid) - Number(b.vid));
  for (const v of rest) out[v.key] = free.shift();
  return out;
}

/** A port as a box shows it: its label and how it carries the subnet. */
export interface PortMark {
  label: string;
  role: Role;
}

/** Every LAN port and how it carries the subnet, then any other port the subnet has (a LuCI bridge's own). */
export function portMarks(ports: readonly PortInfo[], r: Pick<SubnetRow, 'plugged' | 'tagged'>): PortMark[] {
  const board = ports.map((p) => p.label);
  return [...new Set([...board, ...r.plugged, ...r.tagged])].map((label) => ({
    label,
    role: r.plugged.includes(label) ? 'untagged' : r.tagged.includes(label) ? 'tagged' : 'off',
  }));
}

/** A line of the map: a subnet, or a VLAN the router isn't on. */
export interface MapLine {
  key: string;
  title: string;
  vid: string | undefined;
  tint: Tint;
  /** "192.168.20.0/24" */
  network: string | undefined;
  /** the router's address on it; undefined: the router isn't on it */
  gateway: string | undefined;
  wifi: readonly string[];
  /** the ports it's on, in the board's order */
  ports: readonly PortMark[];
  reach: string | undefined;
  internet: boolean | undefined;
  /** the main network finds its devices (discovery between subnets) */
  discovery: boolean;
  target: SubnetTarget;
}

/** The map's lines: every subnet as the list has them, then the VLANs that only pass between ports. */
export function mapLines(
  rows: readonly SubnetRow[],
  vlans: readonly VlanEntry[],
  ports: readonly PortInfo[],
  name: (key: string) => string,
): MapLine[] {
  const tints = vlanTints(vlans);
  const on = (r: Pick<SubnetRow, 'plugged' | 'tagged'>): PortMark[] => portMarks(ports, r).filter((p) => p.role !== 'off');
  return [
    ...rows.map((r): MapLine => ({
      key: r.key,
      title: r.title,
      vid: r.vid,
      tint: r.vkey === undefined ? undefined : tints[r.vkey],
      network: networkText(r.ipaddr, r.prefix),
      gateway: r.ipaddr,
      wifi: r.wifi,
      ports: on(r),
      reach: r.reach,
      internet: r.internet,
      discovery: r.discovery,
      target: r.target,
    })),
    ...vlans
      .filter((v) => v.owner.kind === 'none')
      .sort((a, b) => Number(a.vid) - Number(b.vid))
      .map((v): MapLine => {
        const labels = (tagged: boolean): string[] =>
          ports.flatMap((p) => (v.members[p.device]?.tagged === tagged ? [p.label] : []));
        return {
          key: v.key,
          title: name(v.key),
          vid: v.vid,
          tint: tints[v.key],
          network: undefined,
          gateway: undefined,
          wifi: [],
          ports: on({ plugged: labels(false), tagged: labels(true) }),
          reach: undefined,
          internet: undefined,
          discovery: false,
          target: { kind: 'vlan', key: v.key },
        };
      }),
  ];
}
