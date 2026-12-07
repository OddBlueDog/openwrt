// The newest Wi-Fi standard one network shows. A radio runs one mode for
// all its networks, but hostapd can leave a standard out of a single
// network (disable_11ax, disable_11ac in its own section of the config):
// its beacons then carry no Wi-Fi 6 (or 5) parts, which some older devices
// (cameras, printers, smart plugs) won't join beside, and devices that can
// do more join it at the older standard. OpenWrt has no option for it, so
// it goes in the network's raw hostapd lines (hostapd_bss_options), beside
// whatever else is there.

/** The newest standard a network shows: 'ax' Wi-Fi 6 (as the radio runs), 'ac' Wi-Fi 5, 'n' Wi-Fi 4. */
export type NetStandard = 'ax' | 'ac' | 'n';

export const NET_STANDARDS: readonly NetStandard[] = ['ax', 'ac', 'n'];

/** hostapd's per-network switches this setting owns; other raw lines are left as they are. */
const OWNED = /^\s*disable_11(?:n|ac|ax|be)\s*=/;

/** Whether a raw line turns `name` on, as hostapd reads it (a number, not 0). */
function on(raw: readonly string[], name: string): boolean {
  return raw.some((l) => {
    const m = /^\s*(\w+)\s*=\s*(\d+)/.exec(l);
    return m?.[1] === name && Number(m[2]) !== 0;
  });
}

/** A network's standard, from its raw hostapd lines. */
export function standardOf(raw: readonly string[]): NetStandard {
  if (on(raw, 'disable_11ac') || on(raw, 'disable_11n')) return 'n';
  if (on(raw, 'disable_11ax')) return 'ac';
  return 'ax';
}

/** Its raw hostapd lines with the standard set: the others kept, in their order. */
export function withStandard(raw: readonly string[], s: NetStandard): string[] {
  const rest = raw.filter((l) => !OWNED.test(l));
  if (s === 'ac') return [...rest, 'disable_11ax=1'];
  if (s === 'n') return [...rest, 'disable_11ax=1', 'disable_11ac=1'];
  return rest;
}

const rank: Record<string, number> = { n: 4, ac: 5, ax: 6 };

/** What a standard is on a band: 2.4 GHz has no Wi-Fi 5, so Wi-Fi 5 there is Wi-Fi 4. */
export function onBand(s: NetStandard, band: string): NetStandard {
  return band === '2g' && s === 'ac' ? 'n' : s;
}

export function standardLabel(s: NetStandard): string {
  return `Wi-Fi ${String(rank[s] ?? 6)}`;
}

/**
 * Why a network can't show this standard on a band whose radio keeps out
 * devices older than `requireMode` (OpenWrt's require_mode: radio-wide, and
 * hostapd still announces it and turns devices away on a network that
 * leaves that standard out, so no device could join it); undefined if it can.
 */
export function standardBlocked(s: NetStandard, band: string, requireMode: string | undefined): string | undefined {
  const need = rank[requireMode ?? ''];
  if (need === undefined || (rank[onBand(s, band)] ?? 6) >= need) return undefined;
  return `Only Wi-Fi ${String(need)} and newer devices may join ${band === '2g' ? '2.4 GHz' : band === '5g' ? '5 GHz' : band} (its Wi-Fi mode, on Networks & radios), so no device could join a ${standardLabel(onBand(s, band))} network there.`;
}
