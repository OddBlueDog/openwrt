import { tx } from '@/i18n/core';
// Wi-Fi roaming model: 802.11r (Fast Transition), 802.11k (neighbour reports),
// 802.11v (BSS transition) on home AP interfaces in /etc/config/wireless, plus
// OpenWrt's usteer daemon (/etc/config/usteer, option enabled).
import { z } from 'zod';
import { bool, type Change, list, type Section, str } from '@/lib/api/uci';
import { isExtraIface } from '../networks';

export interface ApIface {
  name: string;
  ssid: string;
  device: string;
  band: string;
  encryption: string;
  /** OpenWrt's hostapd.sh fails 802.11r setup on open / OWE networks without a key. */
  supportsFt: boolean;
  disabled: boolean;
}

export interface RoamingNeighbor {
  node: string;
  bssid: string | null;
  ssid: string | null;
  freq: number | null;
  n_assoc: number | null;
  load: number | null;
  noise: number | null;
}

export interface RoamingStatus {
  wpad_full: boolean | null;
  usteer_installed: boolean;
  usteer_running: boolean;
  ft_ifaces: readonly string[];
  local_nodes: number;
  neighbors: readonly RoamingNeighbor[];
}

export function bandLabel(band: string): string {
  if (band === '2g') return '2.4 GHz';
  if (band === '5g') return '5 GHz';
  if (band === '6g') return '6 GHz';
  return band;
}

/** Whether a wireless encryption mode carries a key that OpenWrt can derive 802.11r keys from. */
export function encryptionSupportsFt(encryption: string): boolean {
  const mode = encryption.trim().toLowerCase().split('+')[0] ?? '';
  return mode !== '' && mode !== 'none' && mode !== 'owe';
}

/** Non-guest AP interfaces from /etc/config/wireless, with each radio's band. */
export function listApIfaces(wireless: readonly Section[]): ApIface[] {
  const bands = new Map<string, string>();
  for (const s of wireless) {
    if (s['.type'] === 'wifi-device') bands.set(s['.name'], str(s, 'band') ?? '');
  }
  return wireless
    .filter((s) => s['.type'] === 'wifi-iface' && (str(s, 'mode') ?? 'ap') === 'ap')
    .filter((s) => !isExtraIface(s))
    .map((s) => {
      const device = str(s, 'device') ?? '';
      const encryption = str(s, 'encryption') ?? 'none';
      return {
        name: s['.name'],
        ssid: str(s, 'ssid') ?? s['.name'],
        device,
        band: bands.get(device) ?? '',
        encryption,
        supportsFt: encryptionSupportsFt(encryption),
        disabled: bool(s, 'disabled'),
      };
    });
}

function roamingMeta(milkflint: readonly Section[]): Section | undefined {
  return milkflint.find((s) => s['.name'] === 'roaming' || s['.type'] === 'roaming');
}

/** Upstream /etc/init.d/usteer reads usteer.@usteer[-1] (the last usteer section). */
function activeUsteerSection(usteer: readonly Section[]): Section | undefined {
  const listSecs = usteer.filter((s) => s['.type'] === 'usteer');
  return listSecs.at(-1) ?? usteer.find((s) => s['.name'] === 'usteer');
}

/** Upstream /etc/init.d/usteer reads option enabled (default 1 when unset), never disabled. */
function isUsteerEnabled(usteer: readonly Section[]): boolean {
  const sec = activeUsteerSection(usteer);
  if (sec === undefined) return false;
  const enabled = str(sec, 'enabled');
  if (enabled !== undefined) return bool(sec, 'enabled', false);
  // Migrate older configs that only wrote disabled='1'.
  if (str(sec, 'disabled') !== undefined) return !bool(sec, 'disabled', true);
  return false;
}

function sampleIface(
  wireless: readonly Section[],
  aps: readonly ApIface[],
  applyAll: boolean,
  selected: readonly string[],
): Section | undefined {
  const prefer = !applyAll && selected.length > 0 ? selected : aps.map((a) => a.name);
  // Prefer a key-protected AP when sampling so 802.11r isn't hidden by an open AP.
  const ordered = [
    ...prefer.filter((name) => aps.find((a) => a.name === name)?.supportsFt === true),
    ...prefer.filter((name) => aps.find((a) => a.name === name)?.supportsFt !== true),
  ];
  for (const name of ordered) {
    const s = wireless.find((sec) => sec['.name'] === name);
    if (s !== undefined) return s;
  }
  return undefined;
}

export const roamingFormSchema = z
  .object({
    applyAll: z.boolean(),
    selected: z.array(z.string()),
    ieee80211r: z.boolean(),
    mobilityDomain: z.string(),
    ftOverDs: z.boolean(),
    ieee80211k: z.boolean(),
    bssTransition: z.boolean(),
    usteer: z.boolean(),
  })
  .superRefine((f, ctx) => {
    if (f.ieee80211r && !/^[0-9a-fA-F]{4}$/.test(f.mobilityDomain.trim())) {
      ctx.addIssue({
        code: 'custom',
        path: ['mobilityDomain'],
        message: tx('wifi-roaming', 'model.use4HexCharacters09A'),
      });
    }
    const anyStandard = f.ieee80211r || f.ieee80211k || f.bssTransition;
    if (!f.applyAll && anyStandard && f.selected.length === 0) {
      ctx.addIssue({
        code: 'custom',
        path: ['applyAll'],
        message: tx('wifi-roaming', 'model.chooseAtLeastOneNetworkOrApply'),
      });
    }
  });

export type RoamingForm = z.infer<typeof roamingFormSchema>;

export function toForm(
  wireless: readonly Section[],
  usteer: readonly Section[],
  milkflint: readonly Section[] = [],
): RoamingForm {
  const aps = listApIfaces(wireless);
  const meta = roamingMeta(milkflint);
  const applyAll = meta === undefined ? true : bool(meta, 'apply_all', true);
  const saved = list(meta, 'iface').filter((n) => aps.some((a) => a.name === n));
  const selected = applyAll ? aps.map((a) => a.name) : saved;
  const sample = sampleIface(wireless, aps, applyAll, selected);
  const rawMd = (str(sample, 'mobility_domain') ?? '4f57').trim().slice(0, 4).toLowerCase();
  return {
    applyAll,
    selected,
    ieee80211r: bool(sample, 'ieee80211r'),
    mobilityDomain: /^[0-9a-f]{4}$/.test(rawMd) ? rawMd : '4f57',
    // OpenWrt's hostapd.sh defaults ft_over_ds to 0 (over the air), which is more reliable across clients.
    ftOverDs: bool(sample, 'ft_over_ds', false),
    ieee80211k: bool(sample, 'ieee80211k'),
    bssTransition: bool(sample, 'bss_transition'),
    usteer: isUsteerEnabled(usteer),
  };
}

function hadRoaming(s: Section | undefined): boolean {
  return bool(s, 'ieee80211r') || bool(s, 'ieee80211k') || bool(s, 'bss_transition');
}

function diffSet(config: string, section: Section, desired: Readonly<Record<string, string>>): Change | undefined {
  const values: Record<string, string> = {};
  for (const [k, v] of Object.entries(desired)) {
    if (str(section, k) !== v) values[k] = v;
  }
  return Object.keys(values).length === 0 ? undefined : { op: 'set', config, section: section['.name'], values };
}

/**
 * Minimal UCI changes across wireless, usteer and milkflint. wnm: whether
 * the router's hostapd has 802.11v (the full wpad): wpad-basic is built
 * without it, and its hostapd refuses an access point whose config has
 * bss_transition, so it's never turned on there.
 */
export function toChanges(
  form: RoamingForm,
  wireless: readonly Section[],
  usteer: readonly Section[],
  milkflint: readonly Section[] = [],
  wnm = true,
): Change[] {
  const changes: Change[] = [];
  const aps = listApIfaces(wireless);
  const targets = form.applyAll ? aps : aps.filter((a) => form.selected.includes(a.name));
  const targetNames = new Set(targets.map((a) => a.name));
  const md = form.mobilityDomain.trim().toLowerCase();

  for (const ap of targets) {
    const existing = wireless.find((s) => s['.name'] === ap.name);
    if (existing === undefined) continue;
    // Never write ieee80211r='1' onto an open/OWE AP (hostapd.sh fails with FT_KEY_CANT_BE_DERIVED).
    const enableFt = form.ieee80211r && ap.supportsFt;
    const desired: Record<string, string> = {
      ieee80211r: enableFt ? '1' : '0',
      ieee80211k: form.ieee80211k ? '1' : '0',
      bss_transition: form.bssTransition && wnm ? '1' : '0',
    };
    if (enableFt) {
      desired['mobility_domain'] = md;
      desired['ft_over_ds'] = form.ftOverDs ? '1' : '0';
    }
    const set = diffSet('wireless', existing, desired);
    if (set !== undefined) changes.push(set);

    // Clear a shared mobility-domain nasid if present: NAS ID must stay unique per AP (BSSID default).
    if (enableFt && str(existing, 'nasid')?.toLowerCase() === md) {
      changes.push({ op: 'unset', config: 'wireless', section: ap.name, options: ['nasid'] });
    }
  }

  // Turn roaming off on deselected home APs that previously had it enabled.
  if (!form.applyAll) {
    for (const ap of aps) {
      if (targetNames.has(ap.name)) continue;
      const existing = wireless.find((s) => s['.name'] === ap.name);
      if (existing === undefined || !hadRoaming(existing)) continue;
      const set = diffSet('wireless', existing, { ieee80211r: '0', ieee80211k: '0', bss_transition: '0' });
      if (set !== undefined) changes.push(set);
    }
  }

  // usteer: upstream init script reads option enabled on the last usteer section.
  const usteerSec = activeUsteerSection(usteer);
  const wantEnabled = form.usteer ? '1' : '0';
  if (usteerSec !== undefined) {
    if (str(usteerSec, 'enabled') !== wantEnabled) {
      changes.push({ op: 'set', config: 'usteer', section: usteerSec['.name'], values: { enabled: wantEnabled } });
    }
    if (str(usteerSec, 'disabled') !== undefined) {
      changes.push({ op: 'unset', config: 'usteer', section: usteerSec['.name'], options: ['disabled'] });
    }
  } else if (form.usteer) {
    changes.push({
      op: 'add',
      config: 'usteer',
      type: 'usteer',
      name: 'usteer',
      values: { network: 'lan', enabled: '1' },
    });
  }

  // Persist apply_all / selected networks in milkflint.roaming when changed.
  const meta = roamingMeta(milkflint);
  const wantApplyAll = form.applyAll ? '1' : '0';
  const targetList = targets.map((a) => a.name);
  if (meta === undefined) {
    const values: Record<string, string | string[]> = { apply_all: wantApplyAll };
    if (!form.applyAll && targetList.length > 0) values['iface'] = targetList;
    changes.push({ op: 'add', config: 'milkflint', type: 'roaming', name: 'roaming', values });
  } else {
    const setVals: Record<string, string | string[]> = {};
    if (str(meta, 'apply_all') !== wantApplyAll) setVals['apply_all'] = wantApplyAll;
    const prevIfaces = list(meta, 'iface');
    if (!form.applyAll) {
      if (targetList.length > 0 && prevIfaces.join('\0') !== targetList.join('\0')) {
        setVals['iface'] = targetList;
      } else if (targetList.length === 0 && prevIfaces.length > 0) {
        changes.push({ op: 'unset', config: 'milkflint', section: meta['.name'], options: ['iface'] });
      }
    } else if (prevIfaces.length > 0) {
      changes.push({ op: 'unset', config: 'milkflint', section: meta['.name'], options: ['iface'] });
    }
    if (Object.keys(setVals).length > 0) {
      changes.push({ op: 'set', config: 'milkflint', section: meta['.name'], values: setVals });
    }
  }

  return changes;
}

export function enabledStandards(form: Pick<RoamingForm, 'ieee80211r' | 'ieee80211k' | 'bssTransition'>): string[] {
  const out: string[] = [];
  if (form.ieee80211r) out.push('802.11r');
  if (form.ieee80211k) out.push('802.11k');
  if (form.bssTransition) out.push('802.11v');
  return out;
}

export function moreSettingsSummary(form: RoamingForm, apCount: number): string {
  const parts: string[] = [];
  if (form.ieee80211r && form.ftOverDs) parts.push(tx('wifi-roaming', 'model.fTOverLAN'));
  if (!form.applyAll) {
    parts.push(tx('wifi-roaming', 'model.ofNetworks', { length: String(form.selected.length), apCount: String(apCount) }));
  }
  return parts.length > 0 ? parts.join(' · ') : tx('wifi-roaming', 'model.overTheAirAllHomeNetworks');
}

export function formatFreq(freq: number | null): string {
  if (freq === null || freq <= 0) return '—';
  if (freq >= 5925) return tx('wifi-roaming', 'model.6GHzMHz', { freq: String(freq) });
  if (freq >= 4900) return tx('wifi-roaming', 'model.5GHzMHz', { freq: String(freq) });
  if (freq >= 2400) return tx('wifi-roaming', 'model.24GHzMHz', { freq: String(freq) });
  return `${String(freq)} MHz`;
}
