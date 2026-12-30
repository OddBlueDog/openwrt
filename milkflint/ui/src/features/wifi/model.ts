import { listFormat } from '@/i18n/intl';
import { tx } from '@/i18n/core';
// The Wi-Fi settings both Wi-Fi pages edit, as one form per band: what's read
// from the wireless config (and milkflint.wifi), what each choice may be, and
// what a save writes. Networks & radios (page.tsx) edits a band's network and
// radio; the Wi-Fi driver page (features/wifi-driver) its driver settings.
// Each page writes only its own part, so one never rewrites the other's.
import { z } from 'zod';
import type { Change, Section } from '@/lib/api/uci';
import type { Country, Frequency, MuruStatus, RegRule, SpatialReuse } from '@/lib/api/wireless';
import {
  type AirtimeBandKey,
  type AirtimeBands,
  airtimeBandsErrors,
  airtimeBandValues,
  airtimeOption,
  airtimeValue,
} from './airtime';
import { formErrors } from '@/lib/form/errors';
import { blockOf } from './channels';
import { type HoldBack, holdBackValues } from './hold-back';
import { type MuruSetting, muruDriverOptions } from './muru';
import type { NetStandard } from './net-standard';
import { isRawKey, isWpa2, keyError } from './security';
import { type SprSetting, sprDriverMode, sprOption, sprRadioOptions } from './spatial-reuse';
import { type TwtSetting, twtDriverOptions, twtRadioOptions, twtRestarts } from './twt';

export const noFaster = (): string => tx('wifi', 'cipher.noFaster');

// LuCI's "Cipher": the part of OpenWrt's `encryption` after its first '+'
// (sae-mixed+gcmp). Auto leaves it off, which is CCMP for every mode above.
// The MT7986 takes all four AES ciphers into hardware (mt7915_set_key), so
// none costs the router CPU or mac80211's 802.3 offload. A forced cipher is
// the group cipher too (broadcasts and multicasts, to every device). WPA
// (v1) has no GCMP or 256-bit ciphers; TKIP is only offered where WPA is.
export const cipherOptions = [
  {
    value: 'ccmp',
    get label(): string {
      return tx('wifi', 'model.cCMPAES');
    },
    modes: ['sae-mixed', 'sae', 'psk2', 'psk-mixed'],
    warning: undefined,
  },
  {
    value: 'gcmp',
    label: 'GCMP',
    modes: ['sae-mixed', 'sae', 'psk2'],
    get warning(): string {
      return tx('wifi', 'cipher.gcmp.warning');
    },
  },
  {
    value: 'ccmp256',
    label: 'CCMP-256',
    modes: ['sae-mixed', 'sae', 'psk2'],
    get warning(): string {
      return tx('wifi', 'cipher.ccmp256.warning');
    },
  },
  {
    value: 'gcmp256',
    label: 'GCMP-256',
    modes: ['sae-mixed', 'sae', 'psk2'],
    get warning(): string {
      return tx('wifi', 'cipher.gcmp256.warning');
    },
  },
  {
    value: 'tkip+ccmp',
    get label(): string {
      return tx('wifi', 'cipher.tkipCcmp.label');
    },
    modes: ['psk-mixed'],
    get warning(): string {
      return tx('wifi', 'cipher.tkipCcmp.warning');
    },
  },
] as const;

/** Other spellings OpenWrt takes for the same ciphers (LuCI may have saved one). */
const cipherAliases: Record<string, string> = {
  aes: 'ccmp',
  'tkip+aes': 'tkip+ccmp',
  'aes+tkip': 'tkip+ccmp',
  'ccmp+tkip': 'tkip+ccmp',
};

export function cipherOption(cipher: string): (typeof cipherOptions)[number] | undefined {
  const value = cipherAliases[cipher] ?? cipher;
  return cipherOptions.find((c) => c.value === value);
}

/** Whether a security mode can have a saved cipher, under any of its spellings. */
export function cipherFits(cipher: string, security: string): boolean {
  return (cipherOption(cipher)?.modes as readonly string[] | undefined)?.includes(security) === true;
}

/** The cipher a band keeps when its security changes: one the new mode, or its extra passwords (CCMP alone), can't use would keep the network from starting. */
export function cipherAfter(cipher: string, security: string, extraPasswords: boolean): string {
  return cipherFits(cipher, security) && !(extraPasswords && cipherOption(cipher)?.value !== 'ccmp') ? cipher : '';
}

/**
 * The security modes in plain words, for the select on the surface; the
 * standard's own names (WPA2-PSK/WPA3-SAE) stay in its "Why?".
 */
export const SECURITY_PLAIN: Record<string, string> = {
  get 'sae-mixed'(): string {
    return tx('wifi', 'security.plain.saeMixed');
  },
  get sae(): string {
    return tx('wifi', 'security.plain.sae');
  },
  get psk2(): string {
    return tx('wifi', 'security.plain.psk2');
  },
  get 'psk-mixed'(): string {
    return tx('wifi', 'security.plain.pskMixed');
  },
  get none(): string {
    return tx('wifi', 'model.openNoPassword');
  },
};

// Wi-Fi mode is the first part of OpenWrt's htmode (HE80 = 802.11ax at
// 80 MHz); NOHT is legacy 802.11a/g (no 802.11b: OpenWrt leaves its rates
// out), which has no width to choose. require is OpenWrt's require_mode,
// keeping out devices older than the mode: there's none for Wi-Fi 7.
const modes = [
  { prefix: 'EHT', name: 'BE', wifi: 'Wi-Fi 7', require: undefined, bands: ['2g', '5g', '6g'] },
  { prefix: 'HE', name: 'AX', wifi: 'Wi-Fi 6', require: 'ax', bands: ['2g', '5g', '6g'] },
  { prefix: 'VHT', name: 'AC', wifi: 'Wi-Fi 5', require: 'ac', bands: ['5g'] },
  { prefix: 'HT', name: 'N', wifi: 'Wi-Fi 4', require: 'n', bands: ['2g', '5g'] },
  { prefix: 'NOHT', name: '', wifi: '', require: undefined, bands: ['2g', '5g'] },
] as const;

const bandWidths: Record<string, string[]> = {
  '2g': ['20', '40'],
  '5g': ['20', '40', '80', '160'],
  '6g': ['20', '40', '80', '160', '320'],
};

/** Modes this radio can use on its band, each with its widths, from what the radio reports (htmodes). */
export function modesFor(band: string, htmodes: readonly string[] | undefined): { prefix: string; widths: string[] }[] {
  return modes
    .filter((m) => (m.bands as readonly string[]).includes(band))
    .map((m) => {
      const all = m.prefix === 'NOHT' ? [] : m.prefix === 'HT' ? ['20', '40'] : (bandWidths[band] ?? ['20']);
      const widths = htmodes === undefined ? all : all.filter((w) => htmodes.includes(`${m.prefix}${w}`));
      return { prefix: m.prefix, widths };
    })
    .filter((m) => m.prefix === 'NOHT' || m.widths.length > 0)
    .filter((m) => m.prefix !== 'EHT' || htmodes?.some((h) => h.startsWith('EHT')) === true);
}

export interface Standards {
  /** `${prefix}:${requireMode}`, the select's value. */
  value: string;
  prefix: string;
  requireMode: string;
  label: string;
  hint: string;
}

/**
 * The networks a radio can offer, newest first: for each of its modes, the
 * standards that may join, from that mode alone down to every older one
 * (AX only, AX / AC, AX / AC / N, AX / AC / N / A on 5 GHz).
 */
export function standardsFor(band: string, available: readonly { prefix: string }[]): Standards[] {
  const legacy = band === '2g' ? 'G' : 'A';
  const list = available.flatMap((a) => modes.filter((m) => m.prefix === a.prefix));
  const name = (m: (typeof list)[number]): string => (m.prefix === 'NOHT' ? legacy : m.name);
  return list.flatMap((top, i): Standards[] => {
    if (top.prefix === 'NOHT')
      return [
        {
          value: 'NOHT:',
          prefix: 'NOHT',
          requireMode: '',
          label: tx('wifi', 'model.onlyLegacy', { legacy }),
          hint: tx('wifi', 'standards.legacy.hint'),
        },
      ];
    return list.slice(i).flatMap((oldest, k): Standards[] => {
      const joins = list.slice(i, i + k + 1);
      const everyone = i + k === list.length - 1;
      // every 6 GHz device is Wi-Fi 6 or newer: nothing to keep out
      if (!everyone && (band === '6g' || oldest.require === undefined)) return [];
      const requireMode = everyone ? '' : (oldest.require ?? '');
      const wifi = joins.filter((m) => m.prefix !== 'NOHT').map((m) => m.wifi.replace('Wi-Fi ', ''));
      const older = joins.some((m) => m.prefix === 'NOHT') ? tx('wifi', 'model.andOlder') : '';
      return [
        {
          value: `${top.prefix}:${requireMode}`,
          prefix: top.prefix,
          requireMode,
          label: tx('wifi', 'model.wiFi', {
            value: joins.length === 1 ? tx('wifi', 'security.only', { name: name(top) }) : joins.map(name).join(' / '),
            value2: wifi.join(', '),
            older,
          }),
          hint: everyone
            ? tx('wifi', 'standards.hint.everyone')
            : joins.length === 1
              ? tx('wifi', 'model.only80211DevicesCanJoin', { wifi: top.wifi, value: top.name.toLowerCase() })
              : tx('wifi', 'model.devicesOlderThan80211CantJoin', { wifi: oldest.wifi, value: oldest.name.toLowerCase() }),
        },
      ];
    });
  });
}

export interface RadioForm {
  radio: string;
  band: string;
  enabled: boolean;
  channel: string;
  modePrefix: string;
  width: string;
  /** The oldest standard a device needs to join (require_mode: n, ac or ax); '' lets every one join. */
  requireMode: string;
  /**
   * 2.4 GHz at 40 MHz: stays at 40 MHz beside other networks (OpenWrt's noscan, LuCI's "Force 40MHz mode").
   * Without it hostapd scans at start and drops to 20 MHz on finding any nearby, as 802.11's 20/40 MHz
   * coexistence rules say, and again whenever a device asks it to.
   */
  force40: boolean;
  txpower: string;
  /** 5 GHz: automatic channel selection may use DFS channels (OpenWrt's acs_exclude_dfs off). */
  allowDfs: boolean;
  iface: string | undefined;
  ssid: string;
  /** The security mode: OpenWrt's `encryption` up to its first '+'. */
  encryption: string;
  /** A forced cipher, the rest of `encryption` as saved (gcmp, tkip+ccmp); '' is Auto. */
  cipher: string;
  key: string;
  /** The extra passwords on its network (../ppsk), which need WPA2 and a password of their own here */
  extraKeys?: string[];
  hidden: boolean;
  /** A new random BSSID each time the network starts (macaddr 'random'). */
  randomBssid: boolean;
  /** Beamforming aimed at one device at a time (su_beamformer, he_su_beamformer); OpenWrt's default is on. */
  beamforming: boolean;
  /**
   * MU-MIMO, beamforming to several devices at once (mu_beamformer,
   * he_mu_beamformer); OpenWrt's default is on. Off also turns off
   * mu_beamformee, which the MT7915 driver takes as MU-MIMO allowed too.
   */
  muMimo: boolean;
  /** Spatial reuse: sending while another network is heard only weakly */
  spr: SprSetting;
  /** qos_map_set as set; '' is the image's default */
  qosMap: string;
  /** Target Wake Time: whether the radio offers it, and the limits of what it agrees to */
  twt: TwtSetting;
  /** Wi-Fi 6: how long a device the router scheduled holds back before it sends on its own again (the MU EDCA timers) */
  holdBack: HoldBack;
  /** Airtime fairness: devices with a poor link get a smaller share of the air (the airtime service's policy for the band) */
  airtime: boolean;
  /** The policy's settings for the band, as typed: the rates that part the link classes and each paced class's airtime goal */
  airtimeBands: AirtimeBands;
  /** multicast_to_unicast: mac80211 sends multicast to each device on its own */
  multicastToUnicast: boolean;
  /** Per-band multi-user (MU-MIMO & OFDMA) flags, applied live to the Wi-Fi driver */
  muru: MuruSetting;
}

/** What the Networks & radios page edits of a band; the rest is the Wi-Fi driver page's. */
export const NETWORK_FIELDS = [
  'enabled',
  'channel',
  'modePrefix',
  'width',
  'requireMode',
  'force40',
  'txpower',
  'allowDfs',
  'ssid',
  'encryption',
  'cipher',
  'key',
  'hidden',
  'randomBssid',
  'beamforming',
  'muMimo',
] as const satisfies readonly (keyof RadioForm)[];

export const DRIVER_FIELDS = [
  'spr',
  'qosMap',
  'twt',
  'holdBack',
  'airtime',
  'airtimeBands',
  'multicastToUnicast',
  'muru',
] as const satisfies readonly (keyof RadioForm)[];

export interface RadioOptions {
  channels: Frequency[];
  txpowers: number[];
  htmodes: string[] | undefined;
  /** MHz of the channels that need radar detection. */
  dfs: number[];
  /** How long each of those channels' radar check takes, ms by MHz (the kernel's; 60 s if it doesn't say). */
  cacMs: Record<number, number>;
  /**
   * Each of those channels' radar state now, by MHz (the kernel's: usable,
   * available once checked, unavailable after radar); empty when unknown.
   */
  dfsState: Record<number, string>;
  /** Spatial reuse on the radio now */
  spr: SpatialReuse | undefined;
  /** The Wi-Fi driver has TWT limits (only a radio's own switch otherwise) */
  twtLimits: boolean;
  /** Multi-user (MU-MIMO / OFDMA) flags on the radio now */
  muru: MuruStatus | undefined;
  /** Its networks that show an older standard than Wi-Fi 6 (a subnet's Wi-Fi standard), which its Wi-Fi mode may shut out */
  olderNets?: { ssid: string; standard: NetStandard }[];
}

export interface WifiData {
  forms: RadioForm[];
  milkflint: Section[];
  options: Record<string, RadioOptions>;
  /** Every radio section, used or not: the country goes on all of them. */
  radios: string[];
  /** The radios' country when they agree on a real one; '' when it isn't set (or is "00", the world rules). */
  country: string;
  /** What the page fills in while `country` is '' (see radiosCountry). */
  fill: string;
  /** Each radio's own country when they differ (see radiosCountry); empty when they don't. */
  mixed: RadioCountry[];
  countries: Country[];
}

export interface RadioCountry {
  band: string;
  /** '' for none (or "00", the world rules) */
  code: string;
}

/**
 * The country of the radios, which OpenWrt keeps on each radio although
 * the kernel has one for the whole router (the last radio to start sets
 * it). `country` is the one they all have; otherwise '' and the page fills
 * in `fill`: the country the radios that have one agree on (a radio added
 * since, or one LuCI left out). Nothing when none has one (a fresh
 * install): the page asks, as nobody has said where the router is; and
 * nothing when they differ (LuCI sets each radio's apart), as any choice
 * could undo one made on purpose. `mixed` lists each radio's country when
 * they differ, for the page to say so.
 */
export function radiosCountry(radios: readonly RadioCountry[]): { country: string; fill: string; mixed: RadioCountry[] } {
  const norm = radios.map((r) => {
    const code = r.code.toUpperCase();
    return { band: r.band, code: code === '00' ? '' : code };
  });
  const codes = [...new Set(norm.map((r) => r.code).filter((c) => c !== ''))];
  const all = codes.length === 1 && norm.every((r) => r.code === codes[0]);
  if (all) return { country: codes[0] ?? '', fill: '', mixed: [] };
  if (codes.length === 0) return { country: '', fill: '', mixed: [] };
  if (codes.length === 1) return { country: '', fill: codes[0] ?? '', mixed: [] };
  // each band and country once (two radios on one band with the same one are one line)
  const seen = new Set<string>();
  const mixed = norm
    .filter((r) => {
      const k = `${r.band} ${r.code}`;
      if (seen.has(k)) return false;
      seen.add(k);
      return true;
    })
    .sort((a, b) => bandOrder(a.band) - bandOrder(b.band));
  return { country: '', fill: '', mixed };
}

/** Whether a band is being turned on while no radio has a country and none is chosen: that waits for one. */
export function needsCountry(
  country: string,
  mixed: readonly RadioCountry[],
  forms: readonly RadioForm[],
  saved: readonly RadioForm[],
): boolean {
  return country === '' && mixed.length === 0 && forms.some((f, i) => f.enabled && saved[i]?.enabled !== true);
}

/**
 * The country this browser's time zone is in, to offer and never to fill
 * in: undefined where the browser can't say, or the zone is no country's
 * (UTC) or several's.
 */
export function countryHere(
  countries: readonly Country[],
  zone: string = Intl.DateTimeFormat().resolvedOptions().timeZone,
): Country | undefined {
  const here = countries.filter(({ code }) => {
    if (!/^[A-Z]{2}$/.test(code)) return false;
    // a method in the standard now, a property in browsers from before that
    const place = new Intl.Locale('und', { region: code }) as { getTimeZones?: () => string[]; timeZones?: string[] };
    return (place.getTimeZones?.() ?? place.timeZones ?? []).includes(zone);
  });
  return here.length === 1 ? here[0] : undefined;
}

/** Radios can list channels of every band they support; keep this radio's band. */
export function inBand(mhz: number, band: string): boolean {
  if (band === '2g') return mhz < 3000;
  if (band === '5g') return mhz >= 5000 && mhz < 5925;
  if (band === '6g') return mhz >= 5925 && mhz < 7200;
  return true;
}

/** The country's rule a 20 MHz channel falls in. */
function channelRule(rules: readonly RegRule[], mhz: number): RegRule | undefined {
  return rules.find((r) => mhz - 10 >= r.start && mhz + 10 <= r.end);
}

/** The most a 20 MHz channel may transmit under the country's rules (dBm). */
export function channelLimit(rules: readonly RegRule[], mhz: number): number | undefined {
  return channelRule(rules, mhz)?.eirp;
}

/**
 * How wide a channel in this rule may be. An AUTO-BW rule spans the rules
 * it touches, as the kernel counts it: GB's 5150–5250 and 5250–5350 are
 * 80 MHz each but together allow 160 MHz on 36–64.
 */
function ruleWidth(rules: readonly RegRule[], rule: RegRule): number {
  if (!rule.auto_bw) return rule.max_bw;
  let { start, end } = rule;
  for (let grew = true; grew;) {
    grew = false;
    for (const r of rules) {
      if (r.end === start) {
        start = r.start;
        grew = true;
      }
      if (r.start === end) {
        end = r.end;
        grew = true;
      }
    }
  }
  return end - start;
}

/**
 * Whether the radio may start a network on a channel. By the country's
 * rules once they're loaded: iwinfo's own "restricted" marks some channels
 * the kernel allows (3, 6, 44 and 56 on the Flint 2 in GB).
 */
export function usable(c: Frequency, rules: readonly RegRule[] | undefined): boolean {
  if (rules === undefined) return c.restricted !== true;
  const rule = channelRule(rules, c.mhz);
  return rule !== undefined && !rule.no_ir;
}

/**
 * Whether a channel may be `width` MHz wide in the country: every 20 MHz
 * channel of its block must be one the radio has, in a rule that allows
 * that width. Otherwise the kernel refuses it and the network doesn't start.
 */
export function widthAllowed(
  band: string,
  channel: number,
  width: number,
  all: readonly Frequency[],
  rules: readonly RegRule[],
): boolean {
  return blockOf(band, channel, width).every((ch) => {
    const c = all.find((f) => f.channel === ch);
    const rule = c === undefined ? undefined : channelRule(rules, c.mhz);
    return c !== undefined && rule !== undefined && !rule.no_ir && ruleWidth(rules, rule) >= width;
  });
}

/**
 * The radar channels (MHz) the radio may start on with these settings: its
 * block's, or with automatic channel and radar channels allowed, all of them.
 */
function radarMhz(f: RadioForm, o: Pick<RadioOptions, 'dfs'>): number[] {
  if (f.band !== '5g' || !f.enabled) return [];
  if (f.channel === 'auto') return f.allowDfs ? [...o.dfs] : [];
  const width = Number(f.width);
  return blockOf(f.band, Number(f.channel), width > 0 ? width : 20)
    .map((ch) => 5000 + 5 * ch)
    .filter((mhz) => o.dfs.includes(mhz));
}

/**
 * Seconds a radar check takes when this radio starts with these settings on
 * channels not yet checked: its block's longest check if any of the block
 * needs one (with automatic channel and radar channels allowed, the longest
 * any channel needs), else 0.
 */
export function radarCheckSeconds(f: RadioForm, o: Pick<RadioOptions, 'dfs' | 'cacMs'> | undefined): number {
  if (o === undefined) return 0;
  const needs = radarMhz(f, o);
  return needs.length === 0 ? 0 : Math.max(...needs.map((mhz) => (o.cacMs[mhz] ?? 60_000) / 1000));
}

/** Whether the kernel counts every radar channel the radio may start on as checked ('available'). */
export function radarCleared(f: RadioForm, o: Pick<RadioOptions, 'dfs' | 'dfsState'>): boolean {
  return radarMhz(f, o).every((mhz) => o.dfsState[mhz] === 'available');
}

/**
 * Whether a check stays valid while the radio restarts: under ETSI rules
 * the kernel keeps a channel checked until radar is heard there; elsewhere
 * it drops the check 2 s after the radio stops, which a restart can take.
 */
export function keepsRadarChecks(dfsRegion: string | undefined): boolean {
  return dfsRegion === 'ETSI';
}

/**
 * What a save does to a band's radio. 'radio': it changes the radio's part
 * of hostapd's config, so hostapd restarts the radio. 'network': it changes
 * only a network's part, which hostapd reloads on air (that network's
 * devices drop and reconnect, the radio stays on). 'none': nothing restarts
 * (the transmit power is set on the driver directly).
 */
export type Restart = 'radio' | 'network' | 'none';

/** Networks & radios' fields in the radio's part, and in the network's (txpower is in neither). */
export const RADIO_RESTART_FIELDS = [
  'enabled',
  'channel',
  'modePrefix',
  'width',
  'requireMode',
  'force40',
  'allowDfs',
  'beamforming',
  'muMimo',
  // the first network's address can't change on air: hostapd may restart the radio for it
  'randomBssid',
] as const satisfies readonly (typeof NETWORK_FIELDS)[number][];
export const NETWORK_RELOAD_FIELDS = [
  'ssid',
  'encryption',
  'cipher',
  'key',
  'hidden',
] as const satisfies readonly (typeof NETWORK_FIELDS)[number][];

/** What a Networks & radios save does to a band's radio (see Restart). */
export function networkRestart(f: RadioForm, before: RadioForm): Restart {
  if (RADIO_RESTART_FIELDS.some((k) => f[k] !== before[k])) return 'radio';
  if (NETWORK_RELOAD_FIELDS.some((k) => f[k] !== before[k])) return 'network';
  return 'none';
}

/** What a Wi-Fi driver save does to a band's radio: by the wireless options it writes (see Restart). */
export function driverRestart(f: RadioForm, before: RadioForm): Restart {
  const changes = driverChanges(f, before);
  if (changes.some((c) => 'section' in c && c.section === f.radio)) return 'radio';
  return changes.length > 0 ? 'network' : 'none';
}

/**
 * Seconds a save keeps a band off for a radar check, 0 for none. A radio
 * that restarts checks again the channels the kernel no longer counts as
 * checked, or all of them when the check doesn't outlast a restart
 * (`keepsChecks` false: not ETSI, or a new country). A network reloaded on
 * air needs none, unless the radio is in its check now: hostapd then
 * restarts it and the check starts over.
 */
export function saveRadarSeconds(
  f: RadioForm,
  restart: Restart,
  o: Pick<RadioOptions, 'dfs' | 'cacMs' | 'dfsState'> | undefined,
  keepsChecks: boolean,
): number {
  if (o === undefined || restart === 'none') return 0;
  const checksAgain = !radarCleared(f, o) || (restart === 'radio' && !keepsChecks);
  return checksAgain ? radarCheckSeconds(f, o) : 0;
}

/** "about a minute", "about 10 minutes": how long a radar check keeps 5 GHz off */
export function radarWait(seconds: number): string {
  return seconds <= 60
    ? tx('wifi', 'model.aboutAMinute')
    : tx('wifi', 'model.aboutMinutes', { value: String(Math.ceil(seconds / 60)) });
}

/** What the save's result says when a radar check follows (0: nothing). */
export function radarNote(seconds: number): string | undefined {
  if (seconds <= 0) return undefined;
  return tx('wifi', 'model.the5GHzNetworkGoesOffFor', { value: radarWait(seconds) });
}

export function bandLabel(band: string): string {
  return band === '2g' ? '2.4 GHz' : band === '5g' ? '5 GHz' : band === '6g' ? '6 GHz' : band;
}

/** Bands in the order the pages show them. */
export function bandOrder(band: string): number {
  const i = ['2g', '5g', '6g'].indexOf(band);
  return i === -1 ? 9 : i;
}

type NetworkErrors = Partial<Record<'ssid' | 'encryption' | 'key', string>>;
type DriverErrors = Partial<Record<AirtimeBandKey, string>>;

function networkChecks(f: RadioForm): NetworkErrors {
  const errors: NetworkErrors = {};
  const bytes = new TextEncoder().encode(f.ssid).length;
  if (f.iface !== undefined && (bytes < 1 || bytes > 32)) errors.ssid = tx('wifi', 'network.ssid.error');
  const keyBad = f.iface === undefined ? undefined : keyError(f.encryption, f.key);
  if (keyBad !== undefined) errors.key = keyBad;
  const extra = f.iface === undefined ? [] : (f.extraKeys ?? []);
  if (extra.length > 0) {
    if (!isWpa2(f.cipher === '' ? f.encryption : `${f.encryption}+${f.cipher}`)) errors.encryption = tx('ppsk', 'error.security');
    if (extra.includes(f.key)) errors.key = tx('ppsk', 'error.used');
    else if (isRawKey(f.key)) errors.key = tx('ppsk', 'error.rawKey');
  }
  return errors;
}

/** A band's network as the Networks & radios form holds it, with its name's and password's checks. */
const radioNetwork = z
  .custom<RadioForm>((v) => typeof v === 'object' && v !== null && 'radio' in v)
  .superRefine((f, ctx) => {
    for (const [path, message] of Object.entries(networkChecks(f))) ctx.addIssue({ code: 'custom', path: [path], message });
  });

/** Networks & radios' form: the country every radio gets, and each band's network and radio. */
export const wifiFormSchema = z.object({ country: z.string(), radios: z.array(radioNetwork) });

export type WifiForm = z.infer<typeof wifiFormSchema>;

/** A band's network's errors (its name, its password), from the schema. */
export function networkErrors(f: RadioForm): NetworkErrors {
  const found = formErrors(radioNetwork, f);
  const errors: NetworkErrors = {};
  if (found['ssid'] !== undefined) errors.ssid = found['ssid'];
  if (found['encryption'] !== undefined) errors.encryption = found['encryption'];
  if (found['key'] !== undefined) errors.key = found['key'];
  return errors;
}

export function validateDriver(f: RadioForm): DriverErrors {
  // the policy's settings only show, and are only saved, with the policy on
  return f.airtime ? airtimeBandsErrors(f.airtimeBands) : {};
}

function pick<K extends keyof RadioForm>(f: RadioForm, keys: readonly K[]): Pick<RadioForm, K> {
  return Object.fromEntries(keys.map((k) => [k, f[k]])) as Pick<RadioForm, K>;
}

/** Whether the band's network or radio settings were changed (Networks & radios' part). */
export function networkChanged(f: RadioForm, before: RadioForm | undefined): boolean {
  return before === undefined || JSON.stringify(pick(f, NETWORK_FIELDS)) !== JSON.stringify(pick(before, NETWORK_FIELDS));
}

/** Whether the band's driver settings were changed (the Wi-Fi driver page's part). */
export function driverChanged(f: RadioForm, before: RadioForm | undefined): boolean {
  return before === undefined || JSON.stringify(pick(f, DRIVER_FIELDS)) !== JSON.stringify(pick(before, DRIVER_FIELDS));
}

/** A change's set and unset parts, from options where undefined means unset. */
function setAndUnset(config: string, section: string, options: Record<string, string | undefined>): Change[] {
  const values = Object.fromEntries(Object.entries(options).filter((e): e is [string, string] => e[1] !== undefined));
  const unset = Object.keys(options).filter((k) => options[k] === undefined);
  const changes: Change[] = [];
  if (Object.keys(values).length > 0) changes.push({ op: 'set', config, section, values });
  if (unset.length > 0) changes.push({ op: 'unset', config, section, options: unset });
  return changes;
}

/**
 * What saving a band's network and radio settings writes: its on/off,
 * channel and mode always (so the network starts as shown), the rest only
 * where it changed, so options set in LuCI stay as they are.
 */
export function networkChanges(f: RadioForm, before: RadioForm): Change[] {
  const changes: Change[] = [];
  changes.push({
    op: 'set',
    config: 'wireless',
    section: f.radio,
    values: {
      disabled: f.enabled ? '0' : '1',
      channel: f.channel,
      htmode: f.modePrefix === 'NOHT' ? 'NOHT' : `${f.modePrefix}${f.width}`,
    },
  });
  if (f.requireMode !== before.requireMode) {
    changes.push(
      f.requireMode === ''
        ? { op: 'unset', config: 'wireless', section: f.radio, options: ['require_mode'] }
        : { op: 'set', config: 'wireless', section: f.radio, values: { require_mode: f.requireMode } },
    );
  }
  if (f.force40 !== before.force40) {
    changes.push(
      f.force40
        ? { op: 'set', config: 'wireless', section: f.radio, values: { noscan: '1' } }
        : { op: 'unset', config: 'wireless', section: f.radio, options: ['noscan'] },
    );
  }
  if (f.allowDfs !== before.allowDfs) {
    changes.push(
      f.allowDfs
        ? { op: 'unset', config: 'wireless', section: f.radio, options: ['acs_exclude_dfs'] }
        : { op: 'set', config: 'wireless', section: f.radio, values: { acs_exclude_dfs: '1' } },
    );
  }
  if (f.txpower === '') {
    if (before.txpower !== '') changes.push({ op: 'unset', config: 'wireless', section: f.radio, options: ['txpower'] });
  } else {
    changes.push({ op: 'set', config: 'wireless', section: f.radio, values: { txpower: f.txpower } });
  }
  // only when switched: on is OpenWrt's default, so it's left unset
  if (f.beamforming !== before.beamforming) {
    changes.push(
      f.beamforming
        ? { op: 'unset', config: 'wireless', section: f.radio, options: ['su_beamformer', 'he_su_beamformer'] }
        : { op: 'set', config: 'wireless', section: f.radio, values: { su_beamformer: '0', he_su_beamformer: '0' } },
    );
  }
  if (f.muMimo !== before.muMimo) {
    changes.push(
      f.muMimo
        ? { op: 'unset', config: 'wireless', section: f.radio, options: ['mu_beamformer', 'he_mu_beamformer', 'mu_beamformee'] }
        : {
            op: 'set',
            config: 'wireless',
            section: f.radio,
            values: { mu_beamformer: '0', he_mu_beamformer: '0', mu_beamformee: '0' },
          },
    );
  }
  if (f.iface !== undefined) {
    changes.push({
      op: 'set',
      config: 'wireless',
      section: f.iface,
      values: {
        disabled: f.enabled ? '0' : '1',
        ssid: f.ssid,
        encryption: f.cipher === '' ? f.encryption : `${f.encryption}+${f.cipher}`,
        hidden: f.hidden ? '1' : '0',
        ...(f.encryption === 'none' ? {} : { key: f.key }),
      },
    });
    if (f.encryption === 'none' && before.key !== '') {
      changes.push({ op: 'unset', config: 'wireless', section: f.iface, options: ['key'] });
    }
    // only when switched: a fixed address set elsewhere stays as it is
    if (f.randomBssid !== before.randomBssid) {
      changes.push(
        f.randomBssid
          ? { op: 'set', config: 'wireless', section: f.iface, values: { macaddr: 'random' } }
          : { op: 'unset', config: 'wireless', section: f.iface, options: ['macaddr'] },
      );
    }
  }
  return changes;
}

/**
 * What saving a band's driver settings writes to the wireless config (the
 * milkflint.wifi part is driverSection's): only what changed, so periods,
 * thresholds and maps set elsewhere stay as they are.
 */
export function driverChanges(f: RadioForm, before: RadioForm): Change[] {
  const changes: Change[] = [];
  if (JSON.stringify(sprRadioOptions(f.spr)) !== JSON.stringify(sprRadioOptions(before.spr))) {
    changes.push(...setAndUnset('wireless', f.radio, sprRadioOptions(f.spr)));
  }
  // only when chosen: periods set elsewhere stay as they are
  const holdBack = f.holdBack === before.holdBack ? undefined : holdBackValues(f.holdBack);
  if (holdBack !== undefined) changes.push(...setAndUnset('wireless', f.radio, holdBack));
  if (twtRestarts(f.twt, before.twt)) {
    changes.push(
      twtRadioOptions(f.twt).he_twt_responder === undefined
        ? { op: 'unset', config: 'wireless', section: f.radio, options: ['he_twt_responder'] }
        : { op: 'set', config: 'wireless', section: f.radio, values: { he_twt_responder: '0' } },
    );
  }
  if (f.iface !== undefined) {
    if (f.multicastToUnicast !== before.multicastToUnicast) {
      changes.push(
        f.multicastToUnicast
          ? { op: 'set', config: 'wireless', section: f.iface, values: { multicast_to_unicast: '1' } }
          : { op: 'unset', config: 'wireless', section: f.iface, options: ['multicast_to_unicast'] },
      );
    }
    if (f.qosMap !== before.qosMap) {
      changes.push(
        f.qosMap === ''
          ? { op: 'unset', config: 'wireless', section: f.iface, options: ['qos_map_set'] }
          : { op: 'set', config: 'wireless', section: f.iface, values: { qos_map_set: f.qosMap } },
      );
    }
  }
  return changes;
}

/**
 * milkflint.wifi's options for every band (undefined: unset): the driver's
 * spatial reuse mode, TWT limits and the airtime policy, which the router's
 * services read for themselves, without restarting Wi-Fi.
 */
export function driverSection(forms: readonly RadioForm[]): Record<string, string | undefined> {
  return Object.fromEntries(
    forms.flatMap((f) => [
      [sprOption(f.band), sprDriverMode(f.spr)],
      ...Object.entries(twtDriverOptions(f.band, f.twt)),
      ...Object.entries(muruDriverOptions(f.band, f.muru)),
      [airtimeOption(f.band), airtimeValue(f.airtime)],
      // off, the band's settings are left as they are
      ...(f.airtime ? Object.entries(airtimeBandValues(f.band, f.airtimeBands)) : []),
    ]),
  );
}

/**
 * What a save does to the devices on a band: it turns the band off, its
 * devices have to join again (a new name or password, or new security), its
 * radio restarts, or its network reloads on air; in the last two its devices
 * reconnect by themselves. radarS: how long a radar check then keeps it off.
 */
export interface Impact {
  band: string;
  kind: 'off' | 'rejoin' | 'restart' | 'reconnect';
  /** For 'rejoin': what changed that devices must know */
  changed: ('name' | 'password' | 'security')[];
  radarS: number;
}

/** Each band's radar channels, their checks and their state now, by radio */
type RadarOptions = Readonly<Record<string, Pick<RadioOptions, 'dfs' | 'cacMs' | 'dfsState'>>>;

/** What a Networks & radios save does to a band's radio: a new country restarts every band. */
function networkSaveRestart(f: RadioForm, before: RadioForm | undefined, countryChanged: boolean): Restart {
  return countryChanged || before === undefined ? 'radio' : networkRestart(f, before);
}

/**
 * The bands a Networks & radios save drops devices from. A change to a
 * band's radio restarts it, and a new country restarts every band; a new
 * name, password or security, or a hidden name, reloads the network alone;
 * a new transmit power drops nobody. A band that was off has no devices to
 * drop. `keepsChecks`: see saveRadarSeconds.
 */
export function networkImpacts(
  forms: readonly RadioForm[],
  saved: readonly RadioForm[],
  countryChanged: boolean,
  options: RadarOptions,
  keepsChecks: boolean,
): Impact[] {
  return forms.flatMap((f, i): Impact[] => {
    const before = saved[i];
    if (before?.enabled !== true) return [];
    if (!f.enabled) return [{ band: f.band, kind: 'off', changed: [], radarS: 0 }];
    const restart = networkSaveRestart(f, before, countryChanged);
    if (restart === 'none') return [];
    const changed: Impact['changed'] = [];
    if (f.iface !== undefined) {
      if (f.ssid !== before.ssid) changed.push('name');
      if (f.encryption !== 'none' && f.key !== before.key) changed.push('password');
      if (f.encryption !== before.encryption || f.cipher !== before.cipher) changed.push('security');
    }
    const radarS = saveRadarSeconds(f, restart, options[f.radio], keepsChecks && !countryChanged);
    const kind = changed.length > 0 ? 'rejoin' : restart === 'radio' ? 'restart' : 'reconnect';
    return [{ band: f.band, kind, changed, radarS }];
  });
}

/** The longest radar check a Networks & radios save leads to, a band it turns on included (0: none). */
export function networkRadarSeconds(
  forms: readonly RadioForm[],
  saved: readonly RadioForm[],
  countryChanged: boolean,
  options: RadarOptions,
  keepsChecks: boolean,
): number {
  return Math.max(
    0,
    ...forms.map((f, i) =>
      saveRadarSeconds(f, networkSaveRestart(f, saved[i], countryChanged), options[f.radio], keepsChecks && !countryChanged),
    ),
  );
}

/**
 * The bands a Wi-Fi driver save drops devices from: those whose wireless
 * config it changes, restarting the radio (radio options) or reloading the
 * network (its own options).
 */
export function driverImpacts(
  forms: readonly RadioForm[],
  saved: readonly RadioForm[],
  options: RadarOptions,
  keepsChecks: boolean,
): Impact[] {
  return forms.flatMap((f, i): Impact[] => {
    const before = saved[i];
    if (before?.enabled !== true) return [];
    const restart = driverRestart(f, before);
    if (restart === 'none') return [];
    return [
      {
        band: f.band,
        kind: restart === 'radio' ? 'restart' : 'reconnect',
        changed: [],
        radarS: saveRadarSeconds(f, restart, options[f.radio], keepsChecks),
      },
    ];
  });
}

/** The longest radar check a Wi-Fi driver save leads to (0: none). */
export function driverRadarSeconds(
  forms: readonly RadioForm[],
  saved: readonly RadioForm[],
  options: RadarOptions,
  keepsChecks: boolean,
): number {
  return Math.max(
    0,
    ...forms.map((f, i) => {
      const before = saved[i];
      return before === undefined ? 0 : saveRadarSeconds(f, driverRestart(f, before), options[f.radio], keepsChecks);
    }),
  );
}

function list(items: readonly string[]): string {
  return items.length <= 1 ? (items[0] ?? '') : listFormat().format(items);
}

/**
 * The warning beside Save, a line per kind of effect: which band's devices
 * lose Wi-Fi, must join again or reconnect, with the viewer's own device
 * among them if it's on that band (the page can't tell which band, if any,
 * the browser is on). `allOff`: every band is off after the save.
 */
export function impactLines(impacts: readonly Impact[], allOff = false): string[] {
  const groups = new Map<string, Impact[]>();
  for (const im of impacts) {
    const key = `${im.kind}:${im.changed.join('+')}`;
    groups.set(key, [...(groups.get(key) ?? []), im]);
  }
  const lines: string[] = [];
  for (const group of groups.values()) {
    const first = group[0];
    if (first === undefined) continue;
    const bands = list(group.map((g) => bandLabel(g.band)));
    const one = group.length === 1;
    const thisOne = one ? tx('wifi', 'model.thisOneTooIfItsConnectedThere') : tx('wifi', 'model.thisOneTooIfItsConnectedTo');
    // only the bands on radar channels wait for a radar check
    const waiting = group.filter((g) => g.radarS > 0);
    const radar =
      waiting.length === 0
        ? ''
        : tx('wifi', 'model.thenOffForWhileTheRouterListens', {
            bands: list(waiting.map((g) => bandLabel(g.band))),
            count: waiting.length,
            duration: radarWait(Math.max(...waiting.map((g) => g.radarS))),
          });
    switch (first.kind) {
      case 'off':
        lines.push(
          allOff
            ? tx('wifi', 'impact.off.all')
            : tx('wifi', 'model.offDevicesLoseWiFi', {
                bands,
                count: group.length,
                thisOne,
              }),
        );
        break;
      case 'rejoin': {
        const what = first.changed.filter((c) => c !== 'security');
        lines.push(
          what.length > 0
            ? tx('wifi', 'model.devicesOnDisconnectAndMustJoinAgain', {
                bands,
                changed: what.length > 1 ? 'both' : (what[0] ?? 'name'),
                thisOne,
                radar,
              })
            : tx('wifi', 'model.devicesOnDisconnectAndReconnectWithThe', { bands, thisOne, radar }),
        );
        break;
      }
      case 'restart':
        lines.push(tx('wifi', 'model.savingRestartsDevicesOnDropAndReconnect', { bands, count: group.length, thisOne, radar }));
        break;
      case 'reconnect':
        lines.push(tx('wifi', 'model.devicesOnDropAndReconnectByThemselves', { bands, thisOne, radar }));
        break;
    }
  }
  return lines;
}
