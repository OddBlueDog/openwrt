// Makes the demo's recording (ui/demo/recording.json) from what
// scripts/demo-record.ts recorded in the UI VM (ui/demo/recording.raw.json):
// the VM dressed as the router the demo stands for. It names the board and
// the firmware as a MilkFlint image on its router does, gives the router and
// its internet connection days of uptime rather than the VM's minutes, and
// turns the VM's one LAN port into the router's five, with a few devices
// plugged in.
//
//   node scripts/demo-dress.ts
import { readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { recordingSchema } from '../src/demo/recording.ts';

const raw = fileURLToPath(new URL('../demo/recording.raw.json', import.meta.url));
const out = fileURLToPath(new URL('../demo/recording.json', import.meta.url));
const config = readFileSync(fileURLToPath(new URL('../../source/config.seed', import.meta.url)), 'utf8');
const version = /^CONFIG_VERSION_NUMBER="([^"]+)"/m.exec(config)?.[1] ?? 'demo';

const recording = recordingSchema.parse(JSON.parse(readFileSync(raw, 'utf8')));

const isObject = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === 'object' && !Array.isArray(v);

/** Every recorded answer of `name` that went through, to change in place. */
function* answers(name: string): Generator {
  for (const e of recording.calls[name] ?? [])
    for (const s of e.samples) if (Array.isArray(s.r) && s.r[0] === 0 && s.r[1] !== undefined) yield s.r[1];
}

/** Every object under `v`, the top one too. */
function* objects(v: unknown): Generator<Record<string, unknown>> {
  if (Array.isArray(v)) for (const x of v) yield* objects(x);
  else if (isObject(v)) {
    yield v;
    for (const x of Object.values(v)) yield* objects(x);
  }
}

// --- the board and the firmware
for (const b of answers('system.board')) {
  if (!isObject(b)) continue;
  b['model'] = 'GL.iNet GL-MT6000';
  b['board_name'] = 'glinet,gl-mt6000';
  b['system'] = 'ARMv8 Processor rev 4';
  b['kernel'] = '6.12.120';
  b['rootfs_type'] = 'squashfs';
  if (isObject(b['release'])) {
    const r = b['release'];
    r['distribution'] = 'MilkFlint';
    r['version'] = version;
    r['target'] = 'mediatek/filogic';
    r['description'] = `MilkFlint ${version} ${typeof r['revision'] === 'string' ? r['revision'] : ''}`.trim();
  }
}

// --- uptime: up for 9 days, the internet connection for 3
const ROUTER_UP = 9 * 86400 + 4 * 3600;
const WAN_UP = 3 * 86400 + 7 * 3600;
for (const i of answers('system.info')) if (isObject(i) && typeof i['uptime'] === 'number') i['uptime'] += ROUTER_UP;
for (const name of Object.keys(recording.calls).filter((n) => n.startsWith('network.interface'))) {
  for (const a of answers(name))
    for (const o of objects(a)) if (typeof o['uptime'] === 'number' && o['interface'] !== 'loopback') o['uptime'] += WAN_UP;
}

// --- the Ethernet ports: the router's lan1 to lan5 and its 2.5 Gbit WAN, for
// the VM's one LAN port (eth0, which stays as the switch's link to the CPU).
// Each LAN port carries a fixed share of eth0's traffic, so its counters
// still only grow.
const PORTS: { name: string; speed: string | null; share: number }[] = [
  { name: 'lan1', speed: '1000F', share: 0.7 },
  { name: 'lan2', speed: '1000F', share: 0.2 },
  { name: 'lan3', speed: null, share: 0 },
  { name: 'lan4', speed: '100F', share: 0.02 },
  { name: 'lan5', speed: '2500F', share: 0.08 },
];
for (const a of answers('luci.getBuiltinEthernetPorts')) {
  if (isObject(a)) a['result'] = [...PORTS.map((p) => ({ role: 'lan', device: p.name })), { role: 'wan', device: 'eth1' }];
}
const scaled = (v: unknown, share: number): unknown => {
  if (typeof v === 'number') return Math.round(v * share);
  if (Array.isArray(v)) return v.map((x) => scaled(x, share));
  if (isObject(v)) return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, scaled(x, share)]));
  return v;
};
for (const a of answers('network.device.status')) {
  if (!isObject(a)) continue;
  const eth0 = a['eth0'];
  if (!isObject(eth0)) continue;
  for (const p of PORTS) {
    a[p.name] = {
      ...eth0,
      macaddr: eth0['macaddr'] ?? null,
      carrier: p.speed !== null,
      ...(p.speed === null ? {} : { speed: p.speed, duplex: 'full' }),
      statistics: scaled(eth0['statistics'] ?? {}, p.share),
    };
  }
  eth0['speed'] = '10000F';
  const wan = a['eth1'];
  if (isObject(wan)) wan['speed'] = '2500F';
  const bridge = a['br-lan'];
  const members: unknown = isObject(bridge) ? bridge['bridge-members'] : undefined;
  const others: unknown[] = Array.isArray(members) ? members.filter((m: unknown) => m !== 'eth0') : [];
  if (isObject(bridge) && Array.isArray(members)) bridge['bridge-members'] = [...PORTS.map((p) => p.name), ...others];
}
for (const section of Object.values(recording.uci['network'] ?? {})) {
  if (section['.type'] === 'device' && Array.isArray(section['ports']))
    section['ports'] = section['ports'].flatMap((p) => (p === 'eth0' ? PORTS.map((x) => x.name) : [p]));
}

// --- Wi-Fi: the router's two radios (2.4 and 5 GHz); the VM's 6 GHz ones go
const sixGhz = new Set(
  Object.entries(recording.uci['wireless'] ?? {})
    .filter(([, s]) => s['.type'] === 'wifi-device' && s['band'] === '6g')
    .map(([name]) => name),
);
const without = <T>(o: Record<string, T>, drop: (key: string, value: T) => boolean): Record<string, T> =>
  Object.fromEntries(Object.entries(o).filter(([k, v]) => !drop(k, v)));
recording.uci['wireless'] = without(
  recording.uci['wireless'] ?? {},
  (name, s) => sixGhz.has(name) || (typeof s['device'] === 'string' && sixGhz.has(s['device'])),
);
for (const e of recording.calls['luci-rpc.getWirelessDevices'] ?? [])
  for (const s of e.samples) if (Array.isArray(s.r) && isObject(s.r[1])) s.r[1] = without(s.r[1], (radio) => sixGhz.has(radio));

// --- Wi-Fi devices: connected for hours, not since the VM booted
const CONNECTED = [5 * 3600 + 1200, 26 * 3600 + 300];
for (const a of answers('iwinfo.assoclist')) {
  if (!isObject(a) || !Array.isArray(a['results'])) continue;
  a['results'].forEach((st, i) => {
    if (isObject(st) && typeof st['connected_time'] === 'number') st['connected_time'] += CONNECTED[i % CONNECTED.length] ?? 0;
  });
}
// the radios' place on the board, as the router's own Wi-Fi reports it
const RADIO_PATHS: Record<string, string> = {
  'virtual/mac80211_hwsim/hwsim0': 'platform/soc/18000000.wifi',
  'virtual/mac80211_hwsim/hwsim1': 'platform/soc/18000000.wifi+1',
};

// --- storage: the router's 8 GB eMMC, with the same files on it
const OVERLAY_KB = 7_200_000;
for (const i of answers('system.info')) {
  const root = isObject(i) ? i['root'] : null;
  if (!isObject(root) || typeof root['used'] !== 'number') continue;
  root['total'] = OVERLAY_KB;
  root['free'] = OVERLAY_KB - root['used'];
  root['avail'] = OVERLAY_KB - root['used'];
}

// --- USB storage: the VM's pretend drive is QEMU's disk; on the router it's
// a USB stick
for (const a of answers('milkflint.storage.status')) {
  const drives = isObject(a) ? a['drives'] : undefined;
  if (!Array.isArray(drives)) continue;
  for (const d of drives) {
    if (!isObject(d)) continue;
    d['vendor'] = 'USB';
    d['model'] = 'Flash Drive';
  }
}

// --- the VM's own helpers (the boot flag that starts its pretend devices,
// their scripts, processes and log lines, the bridge table that keeps their
// DHCP in): not on a router, so not in the demo
const VM_HELPER = /\buivm\b|ui-vm/;
for (const a of answers('file.read')) {
  if (isObject(a) && typeof a['data'] === 'string' && a['data'].startsWith('# Put your custom commands here'))
    a['data'] =
      '# Put your custom commands here that should be executed once\n# the system init finished. By default this file does nothing.\n\nexit 0\n';
}
for (const name of Object.keys(recording.calls).filter((n) => n.startsWith('milkflint.logs.'))) {
  for (const a of answers(name)) {
    if (!isObject(a) || !Array.isArray(a['lines'])) continue;
    a['lines'] = a['lines']
      .filter((l: unknown) => typeof l !== 'string' || !/ui-vm|parameters "uivm"|\]\s+uivm$/.test(l))
      .map((l: unknown) => (typeof l === 'string' ? l.replace(/ uivm\b/, '') : l));
  }
}
for (const a of answers('milkflint.processes')) {
  if (isObject(a) && Array.isArray(a['processes']))
    a['processes'] = a['processes'].filter(
      (p: unknown) => !isObject(p) || ![p['name'], p['cmd']].some((s) => typeof s === 'string' && VM_HELPER.test(s)),
    );
}
for (const a of answers('file.exec')) {
  if (!isObject(a) || typeof a['stdout'] !== 'string' || !a['stdout'].startsWith('{"nftables"')) continue;
  const nft = JSON.parse(a['stdout']) as { nftables: Record<string, Record<string, unknown>>[] };
  nft.nftables = nft.nftables.filter((item) => {
    const o = Object.values(item)[0];
    return !(isObject(o) && o['family'] === 'bridge' && (o['table'] === 'uivm' || o['name'] === 'uivm'));
  });
  a['stdout'] = JSON.stringify(nft);
}

// --- the internet side: QEMU's user network (10.0.2.x) becomes a provider's
// addresses, from the range set aside for examples (RFC 5737)
const ADDRESSES: [RegExp, string][] = [
  [/\b10\.0\.2\.15\b/g, '203.0.113.47'],
  [/\b10\.0\.2\.2\b/g, '203.0.113.1'],
  [/\b10\.0\.2\.3\b/g, '203.0.113.53'],
  [/\b10\.0\.2\.0\/24\b/g, '203.0.113.0/24'],
];
let text = JSON.stringify(recording);
for (const [from, to] of ADDRESSES) text = text.replace(from, to);
for (const [from, to] of Object.entries(RADIO_PATHS)) text = text.replaceAll(from, to);
// the kernel's line for the pretend USB drive, as the stick above
text = text.replaceAll('QEMU     QEMU HARDDISK    2.5+', 'USB      Flash Drive      1.00');

// still a recording the demo can read
recordingSchema.parse(JSON.parse(text));
writeFileSync(out, `${text}\n`);
console.log(`==> ${out} (MilkFlint ${version})`);
