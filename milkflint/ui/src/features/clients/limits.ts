// Each device's speed limit, set in its sheet on All devices: a section of
// MilkFlint's own (milkflint.sl_<mac>, type speed_limit) with the device's
// MAC and its download and upload limits in kbit/s, as OpenWrt has nowhere
// for one. The router's speed-limits tool puts them in place with tc on the
// local networks' ports (Wi-Fi and wired), so a limit holds whichever way
// the device's traffic goes on: out of the internet port, or into a VPN.
// What it sends to the router and the local networks isn't limited.
//
// And what the page says about them: a limit in a few words, the speed limit
// of the subnet a device is on (its own sits inside it), and what a save
// changes besides: hardware offloading forwards past every queue, so a
// limit turns it off, WED as for a subnet's limit and the firewall's
// hardware flow offloading as Smart Queue does.
import { inSubnet, prefixLength } from '@/lib/api/network';
import { bool, type Change, type Section, str } from '@/lib/api/uci';
import { EXTRA_IDS, type ExtraId, extraBridge, extraLabels } from '../networks';

export const LIMIT_TYPE = 'speed_limit';

/** A device's limits in kbit/s, 0 for none that way, and its section. */
export interface DeviceLimit {
  section: string;
  down: number;
  up: number;
}

/** The section the page names after a device: sl_ and its MAC's twelve digits. */
export function limitSection(mac: string): string {
  return `sl_${mac.toLowerCase().replace(/[^0-9a-f]/g, '')}`;
}

/** A limit as the router reads it: a whole number of kbit/s from 100 to 10,000,000; 0 otherwise. */
function kbitOption(s: Section, option: string): number {
  const v = str(s, option)?.trim() ?? '';
  if (!/^\d+$/.test(v)) return 0;
  const n = Number(v);
  return n >= 100 && n <= 10_000_000 ? n : 0;
}

/** The devices' limits by MAC (lower case). As on the router, the first section for a device counts and one limiting neither way is none. */
export function readLimits(milkflint: readonly Section[]): Map<string, DeviceLimit> {
  const out = new Map<string, DeviceLimit>();
  for (const s of milkflint) {
    if (s['.type'] !== LIMIT_TYPE) continue;
    const mac = str(s, 'mac')?.trim().toLowerCase().replace(/-/g, ':');
    if (mac === undefined || !/^([0-9a-f]{2}:){5}[0-9a-f]{2}$/.test(mac) || out.has(mac)) continue;
    const limit = { section: s['.name'], down: kbitOption(s, 'download'), up: kbitOption(s, 'upload') };
    if (limit.down > 0 || limit.up > 0) out.set(mac, limit);
  }
  return out;
}

/** kbit/s as the sheet's boxes show them: Mbit/s to a tenth, '' for none. */
export function mbitText(kbit: number): string {
  return kbit > 0 ? String(Math.round(kbit / 100) / 10) : '';
}

/** What a box holds ('' or Mbit/s) in kbit/s; 0 for none. */
export function kbitOf(mbit: string): number {
  return mbit === '' ? 0 : Math.round(Number(mbit) * 1000);
}

/** "↓ 20 · ↑ 5 Mbit/s", "↓ 20 Mbit/s", "↑ 5 Mbit/s"; '' with neither. */
export function limitText(l: { down: number; up: number }): string {
  const parts = [...(l.down > 0 ? [`↓ ${mbitText(l.down)}`] : []), ...(l.up > 0 ? [`↑ ${mbitText(l.up)}`] : [])];
  return parts.length === 0 ? '' : `${parts.join(' · ')} Mbit/s`;
}

/**
 * The changes that save a device's limit from the sheet's boxes ('' is none
 * that way): its section added, set, or deleted once neither way is limited.
 * A box still showing the router's limit keeps it as it is (one set by hand
 * between the boxes' tenths: 1234 kbit/s shows as 1.2).
 */
export function limitChanges(mac: string, was: DeviceLimit | undefined, downMbit: string, upMbit: string): Change[] {
  const kept = (box: string, kbit: number): number => (box === mbitText(kbit) ? kbit : kbitOf(box));
  const down = kept(downMbit, was?.down ?? 0);
  const up = kept(upMbit, was?.up ?? 0);
  if (down === 0 && up === 0) return was === undefined ? [] : [{ op: 'delete', config: 'milkflint', section: was.section }];
  const values: Record<string, string> = {
    ...(down > 0 ? { download: String(down) } : {}),
    ...(up > 0 ? { upload: String(up) } : {}),
  };
  if (was === undefined)
    return [{ op: 'add', config: 'milkflint', type: LIMIT_TYPE, name: limitSection(mac), values: { mac, ...values } }];
  const changes: Change[] = [];
  const set = Object.fromEntries(
    Object.entries(values).filter(([option, v]) => String(option === 'download' ? was.down : was.up) !== v),
  );
  if (Object.keys(set).length > 0) changes.push({ op: 'set', config: 'milkflint', section: was.section, values: set });
  const unset = [...(down === 0 && was.down > 0 ? ['download'] : []), ...(up === 0 && was.up > 0 ? ['upload'] : [])];
  if (unset.length > 0) changes.push({ op: 'unset', config: 'milkflint', section: was.section, options: unset });
  return changes;
}

/** A subnet's own speed limit, for all its devices together, kbit/s (0: none that way). */
export interface SubnetLimit {
  id: ExtraId;
  label: string;
  down: number;
  up: number;
}

/**
 * The subnet an IPv4 address is on, if that subnet has a speed limit: an
 * SQM queue on its bridge, where the queue's upload is what its devices
 * download.
 */
export function subnetLimitOf(
  ip: string | undefined,
  cfg: { network: readonly Section[]; sqm: readonly Section[]; milkflint: readonly Section[] },
): SubnetLimit | undefined {
  if (ip === undefined) return undefined;
  const labels = extraLabels(cfg.milkflint);
  for (const id of EXTRA_IDS) {
    const iface = cfg.network.find((s) => s['.type'] === 'interface' && s['.name'] === id);
    const [addr, cidr] = (str(iface, 'ipaddr') ?? '').split('/');
    if (addr === undefined || addr === '') continue;
    const prefix = cidr === undefined ? prefixLength(str(iface, 'netmask')) : Number(cidr);
    if (!inSubnet(ip, addr, prefix)) continue;
    const q = cfg.sqm.find((s) => s['.type'] === 'queue' && str(s, 'interface') === extraBridge(id));
    if (q === undefined || !bool(q, 'enabled')) return undefined;
    const kbit = (option: string): number => {
      const n = Number(str(q, option) ?? '0');
      return Number.isFinite(n) && n > 0 ? n : 0;
    };
    const limit = { id, label: labels[id], down: kbit('upload'), up: kbit('download') };
    return limit.down > 0 || limit.up > 0 ? limit : undefined;
  }
  return undefined;
}

/** The firewall's hardware flow offloading is on. */
export function hwOffloadOn(firewall: readonly Section[]): boolean {
  return (
    str(
      firewall.find((s) => s['.type'] === 'defaults'),
      'flow_offloading_hw',
    ) === '1'
  );
}

/** The change that turns the firewall's hardware flow offloading off (software offloading stays: the limits see what it forwards). */
export function hwOffloadOffChanges(firewall: readonly Section[]): Change[] {
  const d = firewall.find((s) => s['.type'] === 'defaults');
  return d === undefined ? [] : [{ op: 'set', config: 'firewall', section: d['.name'], values: { flow_offloading_hw: '0' } }];
}
