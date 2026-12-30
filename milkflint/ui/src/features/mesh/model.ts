import { tx } from '@/i18n/core';
// 802.11s wireless mesh model: OpenWrt's mesh11sd (/etc/config/mesh11sd) plus
// UI role intent in /etc/config/milkflint. Off by default (enabled='0',
// auto_config='0') so nothing runs in the background until opted in.
import { z } from 'zod';
import { bool, type Change, type Section, str } from '@/lib/api/uci';
import { isExtraIface } from '../networks';

export const MESH_ROLES = ['main-auto', 'main-fixed', 'peer'] as const;
export type MeshRole = (typeof MESH_ROLES)[number];

export const MESH_BANDS = ['2g', '5g', '6g'] as const;
export type MeshBand = (typeof MESH_BANDS)[number];

export const GATE_ENCRYPTIONS = ['2', '1', '3', '4', '0'] as const;
export type GateEncryption = (typeof GATE_ENCRYPTIONS)[number];

export interface MeshPeer {
  mac: string;
  iface: string;
  next_hop: string | null;
  hop_count: number | null;
  metric: number | null;
  signal: number | null;
}

export interface MeshLocalStatus {
  version: string | null;
  node_type: string | null;
  portal_detect: string;
  auto_config: string;
  mesh_id: string | null;
  band: string | null;
  iface: string | null;
  channel: string | null;
  active_portal: string | null;
}

export interface MeshStatus {
  installed: boolean;
  running: boolean;
  wpad_mesh: boolean | null;
  local: MeshLocalStatus;
  peers: readonly MeshPeer[];
}

const ENC_LABELS: Record<GateEncryption, string> = {
  get '2'(): string {
    return tx('mesh', 'model.wPA2WPA3Mixed');
  },
  '1': 'WPA3 SAE',
  '3': 'WPA2 PSK',
  get '4'(): string {
    return tx('mesh', 'model.oWEEncryptedOpen');
  },
  get '0'(): string {
    return tx('mesh', 'model.openOWETransition');
  },
};

const BAND_LABELS: Record<MeshBand, string> = {
  '2g': '2.4 GHz',
  '5g': '5 GHz',
  '6g': '6 GHz',
};

export function encryptionLabel(v: GateEncryption): string {
  return ENC_LABELS[v];
}

export function bandLabel(v: MeshBand): string {
  return BAND_LABELS[v];
}

const NODE_TYPE_LABELS: Readonly<Record<string, string>> = {
  get MRP(): string {
    return tx('mesh', 'model.portal');
  },
  get MPE(): string {
    return tx('mesh', 'model.peer');
  },
  get MBP(): string {
    return tx('mesh', 'model.bridgePortal');
  },
  CPE: 'CPE',
  get TPE(): string {
    return tx('mesh', 'model.tunnelPeer');
  },
  get portal(): string {
    return tx('mesh', 'model.portal');
  },
  get peer(): string {
    return tx('mesh', 'model.peer');
  },
};

/** Human-readable label for mesh11sd v7's setup.node_type code (hides N/A). */
export function nodeTypeLabel(code: string | null | undefined): string | null {
  if (code === null || code === undefined) return null;
  const trimmed = code.trim();
  if (trimmed === '' || trimmed.toUpperCase() === 'N/A') return null;
  return NODE_TYPE_LABELS[trimmed] ?? trimmed;
}

export function gateNeedsKey(enc: GateEncryption): boolean {
  return enc !== '0' && enc !== '4';
}

/** Radio bands present in /etc/config/wireless (5 GHz first on dual-band routers). */
export function availableBands(wireless: readonly Section[]): MeshBand[] {
  const found = new Set<MeshBand>();
  for (const s of wireless) {
    if (s['.type'] !== 'wifi-device') continue;
    const b = str(s, 'band');
    if (b === '2g' || b === '5g' || b === '6g') found.add(b);
  }
  if (found.size === 0) return ['5g', '2g'];
  const order: readonly MeshBand[] = ['5g', '2g', '6g'];
  return order.filter((b) => found.has(b));
}

export function roleFromPortalDetect(v: string | undefined): MeshRole {
  if (v === '0') return 'main-fixed';
  if (v === '5' || v === '2') return 'peer';
  return 'main-auto';
}

/**
 * Ordinary home mesh: portal_detect=1 for both Main · auto and Access point
 * (WAN up -> portal, WAN down -> peer); fixed portal is 0. Code 5 is a
 * specialised VXLAN trunk peer, not a normal home access point.
 */
export function portalDetectFor(role: MeshRole): string {
  return role === 'main-fixed' ? '0' : '1';
}

export function setupSection(mesh: readonly Section[]): Section | undefined {
  return mesh.find((s) => s['.name'] === 'setup' || s['.type'] === 'mesh11sd');
}

function parseRole(v: string | undefined): MeshRole | undefined {
  return MESH_ROLES.includes(v as MeshRole) ? (v as MeshRole) : undefined;
}

function normaliseBand(raw: string | undefined, bands: readonly MeshBand[]): MeshBand {
  if (raw === '2g' || raw === '2g40') return bands.includes('2g') ? '2g' : (bands[0] ?? '5g');
  if (raw === '5g') return bands.includes('5g') ? '5g' : (bands[0] ?? '5g');
  if (raw === '6g') return bands.includes('6g') ? '6g' : (bands[0] ?? '5g');
  return bands.includes('5g') ? '5g' : (bands[0] ?? '2g');
}

export const meshFormSchema = z
  .object({
    enabled: z.boolean(),
    autoConfig: z.boolean(),
    role: z.enum(MESH_ROLES),
    autoMeshId: z.string(),
    autoMeshKey: z.string(),
    band: z.enum(MESH_BANDS),
    gateSsid: z.string(),
    gateEncryption: z.enum(GATE_ENCRYPTIONS),
    gateKey: z.string(),
    ssidSuffix: z.boolean(),
  })
  .superRefine((f, ctx) => {
    const issue = (path: keyof typeof f, message: string): void => {
      ctx.addIssue({ code: 'custom', path: [path], message });
    };
    const id = f.autoMeshId.trim();
    if (id === '') issue('autoMeshId', tx('mesh', 'model.enterASharedMeshID'));
    else if (id.length > 32) issue('autoMeshId', tx('mesh', 'model.keepTheMeshIDTo32Characters'));

    // mesh11sd makes up a key of its own from the Mesh ID when none is set:
    // a mesh that's on gets one of the user's
    const mkey = f.autoMeshKey.trim();
    if (f.enabled && mkey === '') issue('autoMeshKey', tx('mesh', 'model.enterAMeshKey8OrMore'));
    else if (mkey !== '' && mkey.length < 8) issue('autoMeshKey', tx('mesh', 'model.useAtLeast8Characters'));

    const maxSsid = f.ssidSuffix ? 22 : 30;
    const ssid = f.gateSsid.replace(/\s+/g, '');
    if (ssid.length > maxSsid) {
      issue('gateSsid', tx('mesh', 'model.keepTheGateSSIDToCharactersOr', { maxSsid: String(maxSsid) }));
    }

    if (gateNeedsKey(f.gateEncryption)) {
      const gkey = f.gateKey.trim();
      if (f.enabled || gkey !== '') {
        if (gkey === '') issue('gateKey', tx('mesh', 'model.enterAPasswordForThisGateEncryption'));
        else if (gkey.length < 8 || gkey.length > 63) issue('gateKey', tx('mesh', 'model.useBetween8And63Characters'));
      }
    }
  });

export type MeshForm = z.infer<typeof meshFormSchema>;

/** mesh11sd's gate encryption code for a wireless encryption value, if it has one. */
export function gateEncryptionOf(encryption: string | undefined): GateEncryption | undefined {
  const mode = (encryption ?? '').trim().toLowerCase().split('+')[0];
  if (mode === 'sae') return '1';
  if (mode === 'sae-mixed') return '2';
  if (mode === 'psk2' || mode === 'psk-mixed') return '3';
  if (mode === 'owe') return '4';
  if (mode === 'none') return '0';
  return undefined;
}

/**
 * The home network (the first access point that isn't a guest network's):
 * with auto-config, mesh11sd gives every access point the gate's name,
 * encryption and password, so the gate starts from the network the
 * household already uses.
 */
export function homeAp(wireless: readonly Section[]): Section | undefined {
  const aps = wireless.filter((s) => s['.type'] === 'wifi-iface' && (str(s, 'mode') ?? 'ap') === 'ap' && !isExtraIface(s));
  return aps.find((s) => !bool(s, 'disabled')) ?? aps[0];
}

export function toForm(
  mesh: readonly Section[],
  wireless: readonly Section[] = [],
  milkflint: readonly Section[] = [],
): MeshForm {
  const s = setupSection(mesh);
  const meta = milkflint.find((x) => x['.name'] === 'mesh');
  const bands = availableBands(wireless);
  const home = homeAp(wireless);
  const homeEnc = gateEncryptionOf(str(home, 'encryption'));
  const rawEnc = str(s, 'mesh_gate_encryption');
  const gateEncryption: GateEncryption =
    rawEnc !== undefined && GATE_ENCRYPTIONS.includes(rawEnc as GateEncryption) ? (rawEnc as GateEncryption) : (homeEnc ?? '2');
  // mesh11sd strips spaces from the gate's name
  const homeSsid = str(home, 'ssid')?.replace(/\s+/g, '');
  const portal = str(s, 'portal_detect');
  return {
    // Off by default unless explicitly enabled in /etc/config/mesh11sd.
    enabled: s !== undefined && bool(s, 'enabled', false),
    autoConfig: s !== undefined && bool(s, 'auto_config', false),
    role: parseRole(str(meta, 'role')) ?? roleFromPortalDetect(portal),
    autoMeshId: str(s, 'auto_mesh_id') ?? 'MilkFlintMesh',
    autoMeshKey: str(s, 'auto_mesh_key') ?? '',
    band: normaliseBand(str(s, 'auto_mesh_band'), bands),
    gateSsid: str(s, 'mesh_gate_base_ssid') ?? (homeSsid !== undefined && homeSsid !== '' ? homeSsid : 'MilkFlint'),
    gateEncryption,
    gateKey: str(s, 'mesh_gate_key') ?? (rawEnc === undefined && homeEnc !== undefined ? (str(home, 'key') ?? '') : ''),
    ssidSuffix: bool(s, 'ssid_suffix_enable', false),
  };
}

/** Minimal UCI changes for mesh11sd.setup and milkflint.mesh. */
export function toChanges(form: MeshForm, mesh: readonly Section[], milkflint: readonly Section[] = []): Change[] {
  const gateSsid = form.gateSsid.replace(/\s+/g, '');
  const desired: Record<string, string | undefined> = {
    enabled: form.enabled ? '1' : '0',
    auto_config: form.enabled && form.autoConfig ? '1' : '0',
    portal_detect: portalDetectFor(form.role),
    auto_mesh_id: form.autoMeshId.trim(),
    auto_mesh_key: form.autoMeshKey.trim() === '' ? undefined : form.autoMeshKey.trim(),
    auto_mesh_band: form.band,
    mesh_gate_base_ssid: gateSsid === '' ? undefined : gateSsid,
    mesh_gate_encryption: form.gateEncryption,
    mesh_gate_key: gateNeedsKey(form.gateEncryption) && form.gateKey.trim() !== '' ? form.gateKey.trim() : undefined,
    ssid_suffix_enable: form.ssidSuffix ? '1' : '0',
    mesh_gate_enable: '1',
  };

  const changes: Change[] = [];
  const existing = setupSection(mesh);
  if (existing === undefined) {
    const values: Record<string, string> = {};
    for (const [k, v] of Object.entries(desired)) {
      if (v !== undefined) values[k] = v;
    }
    changes.push({ op: 'add', config: 'mesh11sd', type: 'mesh11sd', name: 'setup', values });
  } else {
    const values: Record<string, string> = {};
    const unset: string[] = [];
    for (const [k, v] of Object.entries(desired)) {
      if (v === undefined) {
        if (existing[k] !== undefined) unset.push(k);
      } else if (str(existing, k) !== v) {
        values[k] = v;
      }
    }
    if (Object.keys(values).length > 0) {
      changes.push({ op: 'set', config: 'mesh11sd', section: existing['.name'], values });
    }
    if (unset.length > 0) {
      changes.push({ op: 'unset', config: 'mesh11sd', section: existing['.name'], options: unset });
    }
  }

  const meta = milkflint.find((x) => x['.name'] === 'mesh');
  if (meta === undefined) {
    changes.push({ op: 'add', config: 'milkflint', type: 'mesh', name: 'mesh', values: { role: form.role } });
  } else if (str(meta, 'role') !== form.role) {
    changes.push({ op: 'set', config: 'milkflint', section: meta['.name'], values: { role: form.role } });
  }

  return changes;
}

function escapeUci(v: string): string {
  return v.replace(/\\/g, '\\\\').replace(/'/g, `'\\''`);
}

/**
 * First-boot uci-defaults script for an additional OpenWrt 25.12+ peer AP.
 * Starts with auto_config='0' (confidence test) and portal_detect='1' so leaving
 * WAN unplugged makes the node join as an L2 mesh peer.
 */
export function firstBootScript(form: MeshForm): string {
  const ssid = form.gateSsid.replace(/\s+/g, '');
  const lines = [
    '# MilkFlint 802.11s mesh peer — paste into OpenWrt Firmware Selector "Script to run on first boot"',
    '# Packages: -wpad-basic-mbedtls wpad-mbedtls mesh11sd ip-full vxlan kmod-nft-bridge',
    '# Leave WAN unplugged on peer APs. Starts with auto_config=0 so you can verify first;',
    "# once mesh11sd status looks right, run: uci set mesh11sd.setup.auto_config='1' && uci commit mesh11sd",
    'uci -q get mesh11sd.setup >/dev/null 2>&1 || uci set mesh11sd.setup=mesh11sd',
    "uci set mesh11sd.setup.enabled='1'",
    "uci set mesh11sd.setup.auto_config='0'",
    "uci set mesh11sd.setup.portal_detect='1'",
    "uci set mesh11sd.setup.mesh_gate_enable='1'",
    `uci set mesh11sd.setup.auto_mesh_id='${escapeUci(form.autoMeshId.trim())}'`,
  ];
  if (form.autoMeshKey.trim() !== '') {
    lines.push(`uci set mesh11sd.setup.auto_mesh_key='${escapeUci(form.autoMeshKey.trim())}'`);
  }
  lines.push(`uci set mesh11sd.setup.auto_mesh_band='${form.band}'`);
  if (ssid !== '') {
    lines.push(`uci set mesh11sd.setup.mesh_gate_base_ssid='${escapeUci(ssid)}'`);
  }
  lines.push(`uci set mesh11sd.setup.mesh_gate_encryption='${form.gateEncryption}'`);
  if (gateNeedsKey(form.gateEncryption) && form.gateKey.trim() !== '') {
    lines.push(`uci set mesh11sd.setup.mesh_gate_key='${escapeUci(form.gateKey.trim())}'`);
  }
  lines.push(
    `uci set mesh11sd.setup.ssid_suffix_enable='${form.ssidSuffix ? '1' : '0'}'`,
    'uci commit mesh11sd',
    '/etc/init.d/mesh11sd enable',
    '',
  );
  return lines.join('\n');
}

export function gateSummary(form: MeshForm): string {
  const ssid = form.gateSsid.replace(/\s+/g, '');
  const parts = [ssid !== '' ? ssid : tx('mesh', 'model.defaultSSID'), encryptionLabel(form.gateEncryption)];
  if (form.ssidSuffix) parts.push(tx('mesh', 'model.mACSuffix'));
  return parts.join(' · ');
}
