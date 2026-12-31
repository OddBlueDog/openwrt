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
import { z } from 'zod';
import { type Entry, recordingSchema } from '../src/demo/recording.ts';
import type { DashboardWidget } from '../src/theme/contract.ts';
import { honeyMilk } from '../src/theme/themes/honey-milk.ts';

const raw = fileURLToPath(new URL('../demo/recording.raw.json', import.meta.url));
const out = fileURLToPath(new URL('../demo/recording.json', import.meta.url));
const appsFile = fileURLToPath(
  new URL('../../source/feed/milkflint-ui/files/features/device-control/apps.json', import.meta.url),
);
const config = readFileSync(fileURLToPath(new URL('../../source/config.seed', import.meta.url)), 'utf8');
const version = /^CONFIG_VERSION_NUMBER="([^"]+)"/m.exec(config)?.[1] ?? 'demo';

const revision = 'r33553-be3d18fc70';
const kernel = '6.12.124';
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

// Keep a short loop of counters. Never include the duplicate, unedited UCI
// replies, or the VM's probe history (the demo generates its own).
const { calls, uci } = recording;
const reply = (data: unknown, params: unknown = {}): Entry => ({ params, samples: [{ t: 0, r: [0, data] }] });
delete calls['uci.get'];
for (const entries of Object.values(calls)) {
  for (const entry of entries) entry.samples = entry.samples.slice(0, 10);
}
calls['milkflint.netquality.status'] = (calls['milkflint.netquality.status'] ?? []).filter(
  (e) => isObject(e.params) && e.params['since'] === 0,
);
for (const a of answers('milkflint.netquality.status')) if (isObject(a)) a['samples'] = [];

// Start from the current Home, not the VM's saved layout from an older
// release. Keep the demo's extra security and device widgets above Usage.
const widgets: DashboardWidget[] = [...honeyMilk.dashboard.widgets];
const usage = widgets.findIndex((w) => w.id === 'usage');
widgets.splice(
  usage < 0 ? widgets.length : usage,
  0,
  { id: 'dnsfilter-insights', size: { w: 4, h: 2 } },
  { id: 'device-control', size: { w: 2, h: 1 } },
  { id: 'dnsfilter', size: { w: 1, h: 1 } },
  { id: 'banip', size: { w: 1, h: 1 } },
);
calls['milkflint.home.get'] = [reply({ widgets })];
// The map follows Smart Queue until the visitor enters a line speed.
calls['milkflint.line.get'] = [reply({})];

// --- the board and the firmware
for (const b of answers('system.board')) {
  if (!isObject(b)) continue;
  b['model'] = 'GL.iNet GL-MT6000';
  b['board_name'] = 'glinet,gl-mt6000';
  b['system'] = 'ARMv8 Processor rev 4';
  b['kernel'] = kernel;
  b['rootfs_type'] = 'squashfs';
  if (isObject(b['release'])) {
    const r = b['release'];
    r['distribution'] = 'MilkFlint';
    r['version'] = version;
    r['revision'] = revision;
    r['firmware_url'] = 'https://github.com/OddBlueDog/openwrt/releases';
    delete r['builddate'];
    r['target'] = 'mediatek/filogic';
    r['description'] = `MilkFlint ${version} ${revision}`;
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
// still only grow. A virtual port has no list of speeds, a real one has.
const PORTS: { name: string; speed: string | null; max: number; share: number }[] = [
  { name: 'lan1', speed: '1000F', max: 1000, share: 0.7 },
  { name: 'lan2', speed: '1000F', max: 1000, share: 0.2 },
  { name: 'lan3', speed: null, max: 1000, share: 0 },
  { name: 'lan4', speed: '100F', max: 1000, share: 0.02 },
  { name: 'lan5', speed: '2500F', max: 2500, share: 0.08 },
];
const modes = (max: number): string[] =>
  ['10baseT-H', '10baseT-F', '100baseT-H', '100baseT-F', '1000baseT-F', '2500baseT-F'].filter(
    (m) => Number.parseInt(m, 10) <= max,
  );
/** What a port reports of its speeds: its own, and those of the device at the other end, which goes as fast as the link. */
const speeds = (max: number, link: string | null): Record<string, string[]> => ({
  'link-supported': modes(max),
  'link-advertising': modes(max),
  'link-partner-advertising': link === null ? [] : modes(Number.parseInt(link, 10)),
});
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
      ...speeds(p.max, p.speed),
      statistics: scaled(eth0['statistics'] ?? {}, p.share),
    };
  }
  eth0['speed'] = '10000F';
  const wan = a['eth1'];
  if (isObject(wan)) Object.assign(wan, { speed: '2500F' }, speeds(2500, '2500F'));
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

// hwsim's link speeds can be lower than the measured throughput. Show
// two-stream Wi-Fi 6 links at the configured width of each access point.
for (const entry of calls['iwinfo.assoclist'] ?? []) {
  const low = isObject(entry.params) && entry.params['device'] === 'phy0-ap0';
  const link = { ht: false, vht: false, he: true, nss: 2, mcs: 9, mhz: low ? 20 : 80, rate: low ? 229400 : 960800 };
  for (const sample of entry.samples) {
    if (!Array.isArray(sample.r) || !isObject(sample.r[1])) continue;
    const stations = sample.r[1]['results'];
    if (!Array.isArray(stations)) continue;
    for (const station of stations.filter(isObject)) {
      if (typeof station['connected_time'] === 'number') station['connected_time'] += (low ? 5 : 26) * 3600;
      if (isObject(station['rx'])) Object.assign(station['rx'], link);
      if (isObject(station['tx'])) Object.assign(station['tx'], link);
    }
  }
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

// --- No command lines, keys, certificates, scripts or raw logs. Even the
// VM's logs can include addresses from outside the simulated network.
delete calls['file.read'];
delete calls['milkflint.traffic.periods'];
calls['file.list'] = [reply({ entries: [] }, { path: '/etc/apk/keys' })];
for (const a of answers('milkflint.https.status')) if (isObject(a)) a['cert'] = null;
for (const a of answers('milkflint.processes')) {
  if (!isObject(a) || !Array.isArray(a['processes'])) continue;
  a['processes'] = a['processes']
    .filter(isObject)
    .filter((p) => !/ui-vm|demo-load|iperf|curl/.test(String(p['name'])))
    .map((p) => ({ ...p, cmd: '' }));
}
const blocked = 'banIP/outbound/reject/debl.v4: IN=br-lan OUT=eth1 SRC=192.168.1.159 DST=203.0.113.66';
for (const a of answers('milkflint.logs.status')) if (isObject(a)) a['banip'] = true;
/** A line as the system log has it, from `minutes` before the recording: "Thu Dec 31 12:00:00 2026 daemon.info ...". */
const logged = (minutes: number, said: string): string => {
  const [day, date, month, year, time] = new Date((recording.recordedAt - minutes * 60) * 1000).toUTCString().split(/,? /);
  return `${String(day)} ${String(month)} ${String(date).replace(/^0/, ' ')} ${String(time)} ${String(year)} ${said}`;
};
const banip = [
  logged(16, 'user.info banIP-1.9.2-r1006[4127]: start banIP processing (start)'),
  logged(15, 'user.info banIP-1.9.2-r1006[4127]: finished banIP processing'),
];
const logs: Record<string, string[]> = {
  system: [
    logged(19, "daemon.notice netifd: Interface 'lan' is now up"),
    logged(18, "daemon.notice netifd: Interface 'wan' is now up"),
    ...banip,
    logged(4, 'daemon.info dnsmasq-dhcp[1]: DHCPACK(br-lan) 192.168.1.159 02:00:00:00:03:00 thinkpad'),
    logged(3, `kern.warn kernel: [  912.300000] ${blocked}`),
  ],
  kernel: [
    `[    0.000000] Linux version ${kernel}`,
    '[   12.140000] br-lan: port 1(lan1) entered forwarding state',
    `[  912.300000] ${blocked}`,
  ],
  wifi: ['phy0-ap0: AP-ENABLED', 'phy1-ap0: AP-ENABLED', 'phy1-ap0: AP-STA-CONNECTED 02:00:00:00:02:00'],
  banip,
};
calls['milkflint.banip.log'] = [reply({ ok: true, lines: logs['banip'] })];
calls['milkflint.banip.mail_get'] = [reply({ installed: false, profile: '', password: false, elsewhere: false })];
for (const e of calls['milkflint.logs.read'] ?? []) {
  const kind = isObject(e.params) ? String(e.params['kind']) : '';
  e.samples = [{ t: 0, r: [0, { lines: logs[kind] ?? [], truncated: false }] }];
}
for (const section of Object.values(uci['wireless'] ?? {})) {
  if ('key' in section) section['key'] = 'demo-wifi-only';
}
for (const a of answers('luci-rpc.getWirelessDevices')) for (const o of objects(a)) delete o['key'];
for (const a of answers('luci-rpc.getHostHints')) {
  if (!isObject(a)) continue;
  for (const mac of Object.keys(a)) if (!/^(02:00:00|52:5[456]:)/i.test(mac)) Reflect.deleteProperty(a, mac);
  a['52:55:C0:A8:01:02'] = { name: 'desktop.lan', ipaddrs: ['192.168.1.2'], ip6addrs: [] };
}
for (const a of answers('milkflint.connections.list')) {
  if (!isObject(a) || !Array.isArray(a['rows'])) continue;
  a['rows'].filter(isObject).forEach((row, i) => {
    const host = String(1 + (i % 250));
    row['remote'] = row['l3'] === 'ipv6' ? `2001:db8::${host}` : `198.51.100.${host}`;
    if (row['rport'] === 8199) row['rport'] = 443;
  });
}
// The VM's connections change order between reads. Replay only interpolates
// counters for matching rows, so Ethernet would look idle on the map. Keep
// the busy table and grow its per-connection and per-device bytes together
// over 20 seconds (about 40 Mbit/s, like the recorded internet port).
for (const entry of calls['milkflint.connections.list'] ?? []) {
  if (!isObject(entry.params) || entry.params['rows'] !== 500) continue;
  const last = entry.samples.at(-1);
  if (!last || !Array.isArray(last.r) || last.r[0] !== 0) continue;
  const next = structuredClone(last.r);
  for (const row of objects(next[1])) {
    for (const key of ['in_bytes', 'out_bytes', 'in', 'out', 'bytes']) {
      if (typeof row[key] === 'number') row[key] *= 2;
    }
  }
  entry.samples = [
    { t: 0, r: last.r },
    { t: 20_000, r: next },
  ];
}

// Keep the VM's aggregate filter counters and public list catalog. The
// lookups and rules below use reserved names only.
const filtered = ['banners.example', 'metrics.example', 'tracker.example'];
const allowed = ['news.example', 'video.example', 'music.example'];
const top = (keys: string[]) => keys.map((key, i) => ({ key, name: null, count: 120 - i * 25, over: 0, blocked: 0 }));
calls['milkflint.dnsfilter.top'] = [
  reply({ rows: top(filtered) }, { list: 'blocked' }),
  reply({ rows: top(allowed) }, { list: 'allowed' }),
  reply(
    {
      rows: [
        { key: '192.168.1.159', name: 'thinkpad', count: 712, over: 0, blocked: 128 },
        { key: '192.168.1.110', name: 'pixel-8', count: 487, over: 0, blocked: 86 },
      ],
    },
    { list: 'devices' },
  ),
];
const recent = [...filtered, ...allowed].map((name, i) => ({
  name,
  at: 2585 - i * 12,
  device: i % 2 === 0 ? '192.168.1.159' : '192.168.1.110',
  type: 1,
  outcome: filtered.includes(name) ? 'blocked' : 'forwarded',
  lists: filtered.includes(name) ? ['hagezi-pro'] : [],
  took_us: filtered.includes(name) ? 120 : 9200,
}));
calls['milkflint.dnsfilter.recent'] = [reply({ now: 2587, rows: recent, kept: recent.length, more: false }, { newest: 50 })];
calls['milkflint.dnsfilter.rules'] = [reply({ text: '||ads.example^', check: { lines: 1, rules: 1, problems: [] } })];

// Firewall and Port forwards read only per-rule counters. Keep no shell
// output or firewall dump from the recording.
const nftables = [
  { chain: 'input_wan', comment: '!fw4: Allow-DHCP-Renew', packets: 12 },
  { chain: 'dstnat_wan', comment: '!fw4: Game server', packets: 28 },
].map(({ chain, comment, packets }) => ({
  rule: { table: 'fw4', chain, comment, expr: [{ counter: { packets, bytes: packets * 80 } }] },
}));
calls['file.exec'] = [
  reply(
    { code: 0, stdout: JSON.stringify({ nftables }) },
    { command: '/usr/sbin/nft', params: ['--terse', '--json', 'list', 'ruleset'] },
  ),
];

// Keep both Data usage views on the same counters. Each simulated device
// contributes its traffic to one application in this small example.
const apps = ['HTTPS', 'QUIC', 'HTTPS', 'HTTP', 'DNS'];
for (const a of answers('milkflint.traffic.usage')) {
  if (!isObject(a) || !Array.isArray(a['columns']) || !Array.isArray(a['data'])) continue;
  a['columns'].push('layer7');
  const rows = a['data'].filter((row: unknown) => Array.isArray(row) && row[1] !== '192.168.1.1');
  rows.forEach((row: unknown, i) => {
    if (Array.isArray(row)) row.push(apps[i] ?? 'other');
  });
  a['data'] = rows;
}

// --- The VM has no channel survey or Ethernet driver.
for (const name of ['iwinfo.info', 'iwinfo.assoclist', 'luci-rpc.getWirelessDevices'])
  for (const a of answers(name)) for (const o of objects(a)) if ('noise' in o) o['noise'] = -94;
for (const e of calls['iwinfo.survey'] ?? []) {
  const low = isObject(e.params) && e.params['device'] === 'phy0-ap0';
  for (const s of e.samples) {
    const active = 600000 + s.t;
    s.r = [
      0,
      { results: [{ mhz: low ? 2437 : 5180, active_time: active, busy_time: Math.round(active * (low ? 0.31 : 0.18)) }] },
    ];
  }
}
const cpus = [0, 1, 2, 3];
for (const a of answers('milkflint.tuning.status')) {
  if (!isObject(a)) continue;
  if (Array.isArray(a['radios'])) a['radios'] = a['radios'].slice(0, 2);
  a['steering'] = { cpus: 4, ethernet: cpus, wifi: cpus, rps: [], softirq: true };
  a['tx_tokens'] = { mode: 'indexed', reason: null };
  if (isObject(a['knobs'])) {
    // the recording is of a release that still reported these
    for (const gone of ['lan_rps', 'dsa_gro', 'ifb_loaded']) Reflect.deleteProperty(a['knobs'], gone);
    Object.assign(a['knobs'], {
      rx_delay: 80,
      rx_dim_per_ring: false,
      qdma_tx_dim: false,
      pdma_stag: false,
      cake_wake_slack: 0,
      ifb_direct: true,
      wifi_retries: 15,
      wifi_vo_aggr: true,
      wifi_indexed_tokens: true,
      defer_udp: true,
      wifi_fdb: true,
      cached_xmit: true,
      upload_hash: true,
      tx_segments: true,
    });
  }
}
for (const e of calls['milkflint.pipeline'] ?? []) {
  for (const s of e.samples) {
    if (!Array.isArray(s.r) || !isObject(s.r[1])) continue;
    const data = s.r[1];
    data['rss'] = { dev: 'eth1', rings: 4, table: [0, 43, 43, 42] };
    data['rings'] = cpus.map((ring) => ({
      ring,
      irq: { irq: 120 + ring, cpus: [ring], count: Math.floor(s.t / (ring + 2)) },
      thread: null,
    }));
  }
}
for (const a of answers('milkflint.adminpassword.status')) if (isObject(a)) a['set'] = true;
const milkflint = uci['milkflint'];
if (milkflint) {
  milkflint['steering'] = {
    '.type': 'steering',
    '.name': 'steering',
    defer_udp: '1',
    wifi_fdb: '1',
    cached_xmit: '1',
    upload_hash: '1',
  };
  if (milkflint['wifi']) milkflint['wifi']['tx_segments'] = '1';
  milkflint['gro'] = { '.type': 'gro', '.name': 'gro', udp_fraglist: '1' };
  milkflint['cake'] = { '.type': 'cake', '.name': 'cake', rtt_track: '1', rwnd_clamp: 'auto' };
  if (milkflint['datastats']) milkflint['datastats']['history'] = '1';
}
calls['milkflint.cake_rtt'] = [reply({ track: true, wan: ['eth1'], rwnd_clamp: 2, conns: 14, held: 2 })];

// The apps a router can block: its own list's names.
const appList = z
  .object({ apps: z.array(z.object({ id: z.string(), name: z.string(), category: z.string() })) })
  .parse(JSON.parse(readFileSync(appsFile, 'utf8')));
calls['milkflint.devicecontrol.apps'] = [reply(appList)];

// A made-up UPS on a USB port, on mains and charged.
calls['milkflint.ups.status'] = [
  reply({
    source: 'usb',
    link: 'connected',
    name: 'APC Back-UPS ES 700G',
    serial: '5B0000T00000',
    power: 'mains',
    since: 288_000,
    charging: false,
    replace: false,
    overload: false,
    charge: 100,
    runtime: 2_460,
    load: 14,
    watts: 57,
    input_volts: 238,
    battery_volts: 13.6,
    drives_unmounted: false,
  }),
];
calls['milkflint.ups.readings'] = [
  reply({
    readings: [
      { usage: '84.4 84.24 85.66', report: 12, value: 100 },
      { usage: '84.4 84.24 85.68', report: 12, value: 2_460 },
    ],
  }),
];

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
text = text.replaceAll('1.9.2-r1005', '1.9.2-r1006').replaceAll('1.0.1-r1001', '1.0.2-r1001');

// still a recording the demo can read
recordingSchema.parse(JSON.parse(text));
writeFileSync(out, `${text}\n`);
console.log(`==> ${out} (MilkFlint ${version})`);
