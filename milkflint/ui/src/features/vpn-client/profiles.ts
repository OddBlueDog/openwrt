import { tx } from '@/i18n/core';
// VPN profiles: named presets ("USA", "France") of a WireGuard tunnel's
// settings (its server and keys, who uses it, its protection), kept as
// milkflint vpn_profile sections. Any WireGuard tunnel can run one; the
// pointer (milkflint.vpn_profiles: active for wg_out, active_<tunnel> for the
// others) says which one each runs, and a profile runs in one tunnel at most.
// A tunnel's sheet switches to another profile; saving a tunnel that runs one
// writes that profile too, so it never differs from what runs.
import { awgOptions, readAwg } from '@/lib/api/amneziawg';
import { type Change, list, type Section, str } from '@/lib/api/uci';
import { blankTunnel, type ClientData, serverText, toChanges, type TunnelForm, whoSummary, type Who, withTunnel } from './model';
import { pointerOption, PROFILE_PREFIX, PROFILE_TYPE, PROFILES_POINTER, PROFILES_POINTER_TYPE } from './sections';

const PROFILE_KEYS = [
  'awg',
  'privateKey',
  'addresses',
  'mtu',
  'publicKey',
  'presharedKey',
  'endpointHost',
  'endpointPort',
  'keepalive',
  'who',
  'macs',
  'guests',
  'killSwitch',
  'useVpnDns',
  'dns',
  'shaper',
  'downMbit',
  'upMbit',
] as const satisfies readonly (keyof TunnelForm)[];

export type ProfileForm = Pick<TunnelForm, (typeof PROFILE_KEYS)[number]>;
export interface Profile {
  id: string;
  name: string;
  form: ProfileForm;
}

type Values = Record<string, string | string[]>;

const WHO: readonly Who[] = ['all', 'only', 'except', 'none'];
const flag = (b: boolean): string => (b ? '1' : '0');
const isOn = (v: string | undefined, fallback: boolean): boolean =>
  v === undefined ? fallback : ['1', 'true', 'yes', 'on', 'enabled'].includes(v);

/** What of a tunnel a profile keeps. */
export function formOf(t: TunnelForm): ProfileForm {
  return Object.fromEntries(PROFILE_KEYS.map((k) => [k, t[k]])) as ProfileForm;
}

/** A tunnel switched to a profile: its settings, the tunnel's name, slot, label and switch as they were. */
export function withProfile(t: TunnelForm, p: Profile): TunnelForm {
  return { ...t, ...p.form };
}

/** The section's options for a form; an option without a value (uci can't keep an empty one) is left out. */
export function profileToSection(name: string, f: ProfileForm): Values {
  const all: Record<string, string | string[]> = {
    name,
    ...(f.awg !== undefined ? { proto: 'amneziawg', ...awgOptions(f.awg) } : {}),
    private_key: f.privateKey,
    addresses: f.addresses.map((a) => a.trim()).filter((a) => a !== ''),
    mtu: f.mtu,
    public_key: f.publicKey,
    preshared_key: f.presharedKey,
    endpoint_host: f.endpointHost.trim(),
    endpoint_port: f.endpointPort,
    keepalive: f.keepalive,
    who: f.who,
    macs: f.macs,
    guests: f.guests,
    kill_switch: flag(f.killSwitch),
    use_vpn_dns: flag(f.useVpnDns),
    dns: f.dns.map((a) => a.trim()).filter((a) => a !== ''),
    shaper: flag(f.shaper),
    down_mbit: f.downMbit,
    up_mbit: f.upMbit,
  };
  return Object.fromEntries(Object.entries(all).filter(([, v]) => v !== '' && !(Array.isArray(v) && v.length === 0)));
}

/** A stored section as a profile: options it lacks take a blank tunnel's values, networks that are gone are dropped. */
export function sectionToProfile(s: Section, d: Pick<ClientData, 'guestZones' | 'wanRates' | 'sqm'>): Profile {
  const b = formOf(blankTunnel('wireguard', 'wg_out', 1, d));
  const who = str(s, 'who');
  const known = d.guestZones.map((g) => g.id);
  return {
    id: s['.name'],
    name: str(s, 'name') ?? s['.name'],
    form: {
      awg: readAwg(s),
      privateKey: str(s, 'private_key') ?? b.privateKey,
      addresses: list(s, 'addresses'),
      mtu: str(s, 'mtu') ?? b.mtu,
      publicKey: str(s, 'public_key') ?? b.publicKey,
      presharedKey: str(s, 'preshared_key') ?? b.presharedKey,
      endpointHost: str(s, 'endpoint_host') ?? b.endpointHost,
      endpointPort: str(s, 'endpoint_port') ?? b.endpointPort,
      keepalive: str(s, 'keepalive') ?? b.keepalive,
      who: WHO.find((w) => w === who) ?? b.who,
      macs: list(s, 'macs').map((m) => m.toLowerCase()),
      guests: list(s, 'guests').filter((g): g is TunnelForm['guests'][number] => known.some((k) => k === g)),
      killSwitch: isOn(str(s, 'kill_switch'), b.killSwitch),
      useVpnDns: isOn(str(s, 'use_vpn_dns'), b.useVpnDns),
      dns: list(s, 'dns'),
      shaper: isOn(str(s, 'shaper'), b.shaper),
      downMbit: str(s, 'down_mbit') ?? b.downMbit,
      upMbit: str(s, 'up_mbit') ?? b.upMbit,
    },
  };
}

/** Why a name can't be used, or undefined. `self` is the profile being renamed (its own name stays allowed). */
export function nameError(name: string, others: readonly Profile[], self?: string): string | undefined {
  const n = name.trim();
  if (n === '') return tx('vpn-client', 'profiles.giveTheProfileAName');
  if (n.length > 32) return tx('vpn-client', 'profiles.use32CharactersOrFewer');
  // eslint-disable-next-line no-control-regex
  if (/[\u0000-\u001f\u007f]/.test(n)) return tx('vpn-client', 'profiles.useLettersNumbersAndPunctuationOnly');
  if (others.some((p) => p.id !== self && p.name.trim().toLowerCase() === n.toLowerCase()))
    return tx('vpn-client', 'profiles.anotherProfileAlreadyHasThisName');
  return undefined;
}

/** Every id a pointer names, whether or not a profile has it. */
function pointedIds(d: Pick<ClientData, 'present'>): string[] {
  const pointer = d.present.milkflint.find((s) => s['.name'] === PROFILES_POINTER);
  return Object.entries(pointer ?? {})
    .filter(([k, v]) => (k === 'active' || k.startsWith('active_')) && typeof v === 'string')
    .map(([, v]) => v as string);
}

/** The id the tunnel's pointer names, whether or not a profile has it. */
export function pointedId(d: Pick<ClientData, 'present'>, tunnel: string): string | undefined {
  return str(
    d.present.milkflint.find((s) => s['.name'] === PROFILES_POINTER),
    pointerOption(tunnel),
  );
}

/**
 * vpnp_<n> with the smallest n that isn't taken, nor named by a pointer (a
 * stale one would make the new profile the active one without a word).
 */
export function nextProfileId(existing: readonly Profile[], avoid: readonly string[] = []): string {
  const used = new Set([...existing.map((p) => p.id), ...avoid]);
  let n = 1;
  while (used.has(`${PROFILE_PREFIX}${String(n)}`)) n++;
  return `${PROFILE_PREFIX}${String(n)}`;
}

/** The id a new profile gets. */
export const newProfileId = (d: Pick<ClientData, 'profiles' | 'present'>): string => nextProfileId(d.profiles, pointedIds(d));

export function createChanges(name: string, f: ProfileForm, d: Pick<ClientData, 'profiles' | 'present'>): Change[] {
  return [
    { op: 'add', config: 'milkflint', type: PROFILE_TYPE, name: newProfileId(d), values: profileToSection(name.trim(), f) },
  ];
}

export function renameChanges(p: Profile, name: string): Change[] {
  return name.trim() === p.name ? [] : [{ op: 'set', config: 'milkflint', section: p.id, values: { name: name.trim() } }];
}

/** Rewrites the section's form options: only those that differ from what `p` holds; empty ones are unset. */
export function updateChanges(p: Profile, f: ProfileForm): Change[] {
  const before = profileToSection(p.name, p.form);
  const after = profileToSection(p.name, f);
  const same = (a: string | string[] | undefined, b: string | string[]): boolean => JSON.stringify(a) === JSON.stringify(b);
  const set = Object.fromEntries(Object.entries(after).filter(([k, v]) => !same(before[k], v)));
  const unset = Object.keys(before).filter((k) => !(k in after));
  const out: Change[] = [];
  if (Object.keys(set).length > 0) out.push({ op: 'set', config: 'milkflint', section: p.id, values: set });
  if (unset.length > 0) out.push({ op: 'unset', config: 'milkflint', section: p.id, options: unset });
  return out;
}

/** The tunnel whose pointer names the profile: the one it runs in. */
export function runsIn(p: Profile, d: Pick<ClientData, 'present' | 'tunnels'>): string | undefined {
  return d.tunnels.find((t) => pointedId(d, t.name) === p.id)?.name;
}

/** A profile deleted, and a pointer to it with it. */
export function deleteChanges(p: Profile, d: Pick<ClientData, 'present' | 'tunnels'>): Change[] {
  const out: Change[] = [{ op: 'delete', config: 'milkflint', section: p.id }];
  const tunnel = runsIn(p, d);
  if (tunnel !== undefined)
    out.push({ op: 'unset', config: 'milkflint', section: PROFILES_POINTER, options: [pointerOption(tunnel)] });
  return out;
}

/** The tunnel's pointer set to `id`: added when there's none yet, nothing when it names `id` already. */
export function pointerChanges(id: string, tunnel: string, d: Pick<ClientData, 'present'>): Change[] {
  const option = pointerOption(tunnel);
  const pointer = d.present.milkflint.find((s) => s['.name'] === PROFILES_POINTER);
  if (pointer === undefined)
    return [{ op: 'add', config: 'milkflint', type: PROFILES_POINTER_TYPE, name: PROFILES_POINTER, values: { [option]: id } }];
  return str(pointer, option) === id
    ? []
    : [{ op: 'set', config: 'milkflint', section: PROFILES_POINTER, values: { [option]: id } }];
}

/**
 * "Save as a profile": a new profile of the tunnel `t` (as it will be
 * saved), made the one it runs. The tunnel's own save goes before these in
 * the same apply.
 */
export function saveAsChanges(name: string, t: TunnelForm, d: ClientData): Change[] {
  return [...createChanges(name, formOf(t), d), ...pointerChanges(newProfileId(d), t.name, d)];
}

/**
 * A tunnel's save, with the profile it runs (one it switched to, or the one
 * it ran) pointed at and kept in step with it; none: only the tunnel.
 */
export function saveWithProfile(t: TunnelForm, d: ClientData, profile: Profile | undefined): Change[] {
  const changes: Change[] = toChanges(withTunnel(d.tunnels, t), d.direct, d);
  if (profile === undefined) return changes;
  return [...changes, ...pointerChanges(profile.id, t.name, d), ...updateChanges(profile, formOf(t))];
}

/** The devices that matter: only "only" and "except" use the list, the readback leaves it empty otherwise. */
export const macsOf = (f: Pick<TunnelForm, 'who' | 'macs'>): string[] =>
  f.who === 'only' || f.who === 'except' ? f.macs.map((m) => m.toLowerCase()) : [];

/** Whether the tunnel isn't what the profile holds, compared as the config reads back. */
export function differs(p: Profile, live: TunnelForm, d: Pick<ClientData, 'sqm'>): boolean {
  return JSON.stringify(canonical(p.form, d)) !== JSON.stringify(canonical(formOf(live), d));
}

/** A form as the page reads it back after a save: what a setting leaves unused isn't there. */
function canonical(f: ProfileForm, d: Pick<ClientData, 'sqm'>): [string, string | string[]][] {
  // the queue is written only while it's on, and without Smart Queue installed it can't be
  const queue = f.shaper && d.sqm;
  const rate = (v: string): string => (Number.isFinite(Number(v)) && v.trim() !== '' ? String(Number(v)) : v.trim());
  const s = profileToSection('', {
    ...f,
    macs: macsOf(f),
    shaper: queue,
    downMbit: queue ? rate(f.downMbit) : '',
    upMbit: queue ? rate(f.upMbit) : '',
  });
  for (const k of ['macs', 'guests']) {
    const v = s[k];
    if (Array.isArray(v)) s[k] = [...v].sort();
  }
  if (typeof s['private_key'] === 'string') s['private_key'] = s['private_key'].trim();
  return Object.entries(s).sort(([a], [b]) => a.localeCompare(b));
}

/** Whether a profile has no server yet: no keys, or nowhere to connect to (a blank one). */
export function needsServer(p: Profile): boolean {
  return p.form.privateKey === '' || p.form.publicKey === '' || p.form.endpointHost.trim() === '';
}

/** "vpn.example.com:51820 · Every home device · Kill switch on", or "Needs a server". */
export function profileSummary(p: Profile, d: Pick<ClientData, 'guestZones' | 'wanRates' | 'sqm'>): string {
  if (needsServer(p)) return tx('vpn-client', 'profiles.needsAServer');
  const t = withProfile(blankTunnel('wireguard', 'wg_out', 1, d), p);
  return [
    serverText(t),
    whoSummary(t, d),
    t.killSwitch ? tx('vpn-client', 'profiles.killSwitchOn') : tx('vpn-client', 'profiles.killSwitchOff'),
  ].join(' · ');
}
