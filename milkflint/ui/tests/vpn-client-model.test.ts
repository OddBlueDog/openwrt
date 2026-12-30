// The VPN client page's model: several tunnels (WireGuard or OpenVPN) in an
// order, each with its slot's mark, table and priorities; who each carries
// once the ones before it have taken their devices; the sections that make
// it all (the marks, the routing rules that send them into a tunnel or
// nowhere, the leak blocks, the Smart Queue inside a tunnel); sites that go
// direct, for every tunnel; what the next save does to all of it; and how
// each tunnel is doing, in words.
import { readAwg } from '../src/lib/api/amneziawg.ts';
import { vpnsOn } from '../src/features/vpn-running.ts';
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { directOf } from '../src/features/vpn-client/api.ts';
import { answerOf, type TunnelLive, tunnelLive } from '../src/features/vpn-client/live.ts';
import {
  activeDnsOf,
  blankTunnel,
  type ClientData,
  claimOf,
  describe,
  describeTunnel,
  directSchema,
  directText,
  drift,
  fromConf,
  fromImported,
  homeDevices,
  isBlank,
  labelOf,
  legacyLayout,
  lostText,
  lostTo,
  openvpnRoomMib,
  queueMemory,
  queueMemoryNote,
  MAX_DIRECT,
  MAX_LABEL,
  pickerLabel,
  presentTunnels,
  readConf,
  serverNeedsFixing,
  serverText,
  shareMacs,
  shares,
  summary,
  takenText,
  toChanges,
  tunnelErrors,
  tunnelFormSchema,
  tunnelLine,
  type TunnelForm,
  tunnelSummary,
  wanted,
  whoSummary,
  withTunnel,
  zonesOf,
} from '../src/features/vpn-client/model.ts';
import {
  forwardSection,
  freeSlot,
  isTunnelName,
  isVpnShaper,
  kindOfName,
  leakSection,
  mark6Section,
  markSection,
  newTunnelName,
  pointerOption,
  slotMark,
  slotOfMark,
  slotPriority,
  slotTable,
  SOURCE_ZONES,
  tunnelFirewall,
  tunnelOfSection,
  tunnelRules,
  tunnelRules6,
} from '../src/features/vpn-client/sections.ts';
import { ipToInt } from '../src/lib/api/network.ts';
import type { Imported, OvpnInstance, OvpnStatus } from '../src/lib/api/openvpn.ts';
import type { Wanted } from '../src/lib/api/owned.ts';
import type { Section } from '../src/lib/api/uci.ts';
import type { WgConf, WgPeer, WgStatus } from '../src/lib/api/wireguard.ts';
import { applied, nameOf, presentOf as fixturePresentOf, section } from './uci-fixture.ts';

const KEY = `${'a'.repeat(42)}A=`;
const OTHER = `${'b'.repeat(42)}E=`;
const MAC = 'aa:bb:cc:dd:ee:01';
const MAC2 = 'aa:bb:cc:dd:ee:02';
const MAC3 = 'aa:bb:cc:dd:ee:03';
const STRANGER = 'aa:bb:cc:dd:ee:99';

const NO_QUEUE = { wanRates: undefined, sqm: false } as const;

/** A WireGuard tunnel filled in as a provider's config fills it. */
const wg = (name = 'wg_out', slot = 1, over: Partial<TunnelForm> = {}): TunnelForm => ({
  ...blankTunnel('wireguard', name, slot, NO_QUEUE),
  privateKey: KEY,
  addresses: ['10.64.12.7/32'],
  publicKey: OTHER,
  endpointHost: 'vpn.example.com',
  dns: ['10.64.0.1'],
  ...over,
});

/** An OpenVPN tunnel filled in as its .ovpn fills it. */
const ovpn = (name = 'ovpn_out', slot = 1, over: Partial<TunnelForm> = {}): TunnelForm => ({
  ...blankTunnel('openvpn', name, slot, NO_QUEUE),
  ovpnConfig: `/etc/openvpn/milkflint/${name}.ovpn`,
  ovpnServer: 'nl1.example.com 1194 (UDP)',
  ...over,
});

const data = (tunnels: TunnelForm[] = [wg()], over: Partial<ClientData> = {}): ClientData => ({
  installed: true,
  openvpn: true,
  tunnels,
  direct: [],
  peerSections: {},
  present: { network: [], firewall: [], sqm: [], milkflint: [], dhcp: [], openvpn: [] },
  wanZone: 'wan',
  lanZone: 'lan',
  guestZones: [{ id: 'guest', label: 'My visitors!' }],
  devices: [],
  sqm: true,
  wanRates: { down: 500, up: 100 },
  lan: { ip: ipToInt('192.168.1.1') ?? 0, prefix: 24 },
  taken: [{ ip: ipToInt('192.168.9.1') ?? 0, prefix: 24, name: 'Guests' }],
  profiles: [],
  actives: {},
  nftset: true,
  ...over,
});

/** `wanted` as the router keeps it: uci holds neither an empty option nor an empty list. */
const presentOf = (w: readonly Wanted[]): Record<string, Section[]> =>
  fixturePresentOf(
    w.map((x) => ({
      ...x,
      values: Object.fromEntries(Object.entries(x.values).filter(([, v]) => !Array.isArray(v) || v.length > 0)),
    })),
  );

const names = (w: readonly Wanted[]): string[] => w.map((s) => s.name);
const get = (w: readonly Wanted[], name: string, config?: string): Wanted => {
  const s = w.find((x) => x.name === name && (config === undefined || x.config === config));
  assert.ok(s !== undefined, `${config ?? ''} ${name} is wanted: ${names(w).join(' ')}`);
  return s;
};
const has = (w: readonly Wanted[], name: string, config?: string): boolean =>
  w.some((x) => x.name === name && (config === undefined || x.config === config));

type Present = ClientData['present'];

/** What the router holds after a save of these tunnels (uci drops what's unset). */
const onRouter = (tunnels: TunnelForm[], direct: string[] = [], over: Partial<ClientData> = {}): Present => {
  const p = presentOf(wanted(tunnels, direct, data(tunnels, over)));
  return {
    network: p['network'] ?? [],
    firewall: p['firewall'] ?? [],
    sqm: p['sqm'] ?? [],
    milkflint: p['milkflint'] ?? [],
    dhcp: p['dhcp'] ?? [],
    openvpn: p['openvpn'] ?? [],
  };
};

/** The data a page would load after those tunnels were saved. */
const saved = (tunnels: TunnelForm[], direct: string[] = [], over: Partial<ClientData> = {}): ClientData =>
  data(tunnels, { direct, present: onRouter(tunnels, direct, over), ...over });

/** Every section of the router's config, by name (a config's changes applied to what's there). */
const after = (d: ClientData, changes: ReturnType<typeof toChanges>): Record<string, Section[]> =>
  applied(
    {
      network: d.present.network,
      firewall: d.present.firewall,
      sqm: d.present.sqm ?? [],
      milkflint: d.present.milkflint,
      dhcp: d.present.dhcp ?? [],
      openvpn: d.present.openvpn ?? [],
    },
    changes,
  );

/** What the page would load after `changes` were applied to `d`'s router. */
const presentAfter = (d: ClientData, changes: ReturnType<typeof toChanges>): Present => {
  const next = after(d, changes);
  return {
    network: next['network'] ?? [],
    firewall: next['firewall'] ?? [],
    sqm: next['sqm'] ?? [],
    milkflint: next['milkflint'] ?? [],
    dhcp: next['dhcp'] ?? [],
    openvpn: next['openvpn'] ?? [],
  };
};

const sectionNames = (all: Record<string, Section[]>, config: string): string[] => (all[config] ?? []).map((s) => s['.name']);

// ---- the sections' names and slots ----

test('tunnel names: wg_out, wg_out2… for WireGuard, ovpn_out, ovpn_out2… for OpenVPN', () => {
  for (const n of ['wg_out', 'wg_out2', 'wg_out9', 'wg_out10', 'wg_out16', 'ovpn_out', 'ovpn_out2', 'ovpn_out16'])
    assert.ok(isTunnelName(n), n);
  for (const n of [
    'wg_out1',
    'wg_out0',
    'wg_out17',
    'wg_out_server',
    'wg_in',
    'ovpn_in',
    'ovpn_out_lan',
    'wg_outer',
    '',
    undefined,
  ])
    assert.ok(!isTunnelName(n), String(n));
  assert.equal(kindOfName('wg_out3'), 'wireguard');
  assert.equal(kindOfName('ovpn_out3'), 'openvpn');
  assert.equal(pointerOption('wg_out'), 'active');
  assert.equal(pointerOption('wg_out2'), 'active_wg_out2');
  assert.equal(pointerOption('ovpn_out'), 'active_ovpn_out');
});

test('a new tunnel takes its kind’s first free name and the lowest free slot', () => {
  assert.equal(newTunnelName('wireguard', new Set()), 'wg_out');
  assert.equal(newTunnelName('wireguard', new Set(['wg_out', 'wg_out3'])), 'wg_out2');
  assert.equal(newTunnelName('openvpn', new Set(['wg_out', 'wg_out2'])), 'ovpn_out');
  assert.equal(newTunnelName('openvpn', new Set(['ovpn_out', 'ovpn_out2'])), 'ovpn_out3');
  assert.equal(freeSlot([]), 1);
  assert.equal(freeSlot([1, 2, 4]), 3);
  assert.equal(freeSlot([2]), 1);
});

test('a slot’s mark, table and priorities, and the mark read back from a rule', () => {
  assert.equal(slotMark(1), '0x10000000/0xf0000000');
  assert.equal(slotMark(2), '0x20000000/0xf0000000');
  assert.equal(slotMark(10), '0xa0000000/0xf0000000');
  assert.equal(slotTable(1), '2100');
  assert.equal(slotTable(3), '2102');
  assert.equal(slotPriority(1), 1000);
  assert.equal(slotPriority(2), 1010);
  assert.equal(slotPriority(15), 1140);
  for (let slot = 1; slot <= 15; slot++) assert.equal(slotOfMark(slotMark(slot)), slot);
  assert.equal(slotOfMark(' 0xA0000000/0xF0000000 '), 10);
  for (const other of ['0x0/0xf0000000', '0x100/0xf0000000', '0x10000000/0xff000000', '0x10000000', 'x', undefined])
    assert.equal(slotOfMark(other), undefined, String(other));
});

test('every section a tunnel has is named after it, and says which tunnel it belongs to', () => {
  assert.equal(forwardSection('wg_out2', 'lan'), 'wg_out2_lan');
  assert.equal(markSection('ovpn_out', 'guest'), 'ovpn_out_mark_guest');
  assert.equal(mark6Section('ovpn_out', 'guest'), 'ovpn_out_mark6_guest');
  assert.equal(leakSection('wg_out', 'guest2'), 'wg_out_leak_guest2');
  assert.deepEqual(tunnelRules('wg_out2'), ['wg_out2_main', 'wg_out2_via', 'wg_out2_kill', 'wg_out2_out']);
  assert.deepEqual(tunnelRules6('wg_out2'), ['wg_out2_main6', 'wg_out2_via6', 'wg_out2_kill6', 'wg_out2_out6']);
  assert.equal(tunnelFirewall('wg_out').length, 1 + 4 * SOURCE_ZONES.length);
  for (const s of tunnelFirewall('ovpn_out3')) assert.equal(tunnelOfSection(s), 'ovpn_out3', s);
  // the shared and the old ones are no tunnel's
  for (const s of ['wg_out_direct4', 'wg_out_direct6', 'wg_out_skip', 'wg_out_direct_lan_4', 'wg_in', 'lan', 'wg_out_lan_extra'])
    assert.equal(tunnelOfSection(s), undefined, s);
  // a tunnel’s interface and its Smart Queue’s ifb
  assert.ok(isVpnShaper('wg_out2'));
  assert.ok(isVpnShaper('ifb4ovpn_out'));
  assert.ok(!isVpnShaper('eth1'));
  assert.ok(!isVpnShaper('ifb4eth1'));
  assert.ok(!isVpnShaper(undefined));
});

test('the tunnels the router has: every interface with a tunnel’s name', () => {
  const network = [
    section('interface', 'lan'),
    section('interface', 'wg_out'),
    section('interface', 'ovpn_out2'),
    section('interface', 'wg_in'),
    section('wireguard_wg_out', 'wg_out_server'),
    section('rule', 'wg_out_main'),
  ];
  assert.deepEqual(presentTunnels(network), ['wg_out', 'ovpn_out2']);
});

// ---- who goes through which tunnel ----

test('what a tunnel names: its devices at home, and the guest networks it was given whole', () => {
  assert.deepEqual(claimOf(wg(), 'lan'), { all: true, macs: [] });
  assert.deepEqual(claimOf(wg('wg_out', 1, { who: 'only', macs: [MAC] }), 'lan'), { all: false, macs: [MAC] });
  assert.deepEqual(claimOf(wg('wg_out', 1, { who: 'except', macs: [MAC] }), 'lan'), { all: true, macs: [MAC] });
  assert.deepEqual(claimOf(wg('wg_out', 1, { who: 'none' }), 'lan'), { all: false, macs: [] });
  const t = wg('wg_out', 1, { guests: ['guest2'] });
  assert.deepEqual(claimOf(t, 'guest2'), { all: true, macs: [] });
  assert.deepEqual(claimOf(t, 'guest'), { all: false, macs: [] });
});

/** What a pair of tunnels gives the second one in the home network, as a MARK rule's devices. */
const lanOf = (tunnels: TunnelForm[], name: string): Wanted | undefined =>
  wanted(tunnels, [], data(tunnels)).find((w) => w.config === 'firewall' && w.name === markSection(name, 'lan'));

test('two tunnels that both name everyone: the second gets nothing at home', () => {
  const a = wg('wg_out', 1, { label: 'Sweden' });
  const b = wg('wg_out2', 2, { label: 'Work' });
  const w = wanted([a, b], [], data([a, b]));
  assert.ok(has(w, 'wg_out_mark_lan'));
  for (const name of ['wg_out2_lan', 'wg_out2_mark_lan', 'wg_out2_leak_lan']) assert.ok(!has(w, name), name);
  // its other parts are there: the tunnel itself is ready for whoever is given to it
  for (const name of ['wg_out2', 'wg_out2_via', 'wg_out2_main', 'wg_out2_server']) assert.ok(has(w, name), name);
  assert.deepEqual(zonesOf(shares([a, b]).get('wg_out2')), []);
  assert.deepEqual(zonesOf(shares([a, b]).get('wg_out')), ['lan']);
});

test('“only” first, “all” second: the second gets every device but the first’s', () => {
  const a = wg('wg_out', 1, { who: 'only', macs: [MAC] });
  const b = wg('wg_out2', 2);
  assert.deepEqual(lanOf([a, b], 'wg_out')?.values['src_mac'], [MAC]);
  assert.deepEqual(lanOf([a, b], 'wg_out2')?.values['src_mac'], [`!${MAC}`]);
  // the other way round, the first takes everyone and the second the devices it names… none
  assert.equal(lanOf([b, { ...a, slot: 2 }], 'wg_out'), undefined);
});

test('“all but” first, “only” second: the second gets only the device the first leaves alone', () => {
  const a = wg('wg_out', 1, { who: 'except', macs: [MAC] });
  const b = wg('wg_out2', 2, { who: 'only', macs: [MAC, MAC2] });
  assert.deepEqual(lanOf([a, b], 'wg_out')?.values['src_mac'], [`!${MAC}`]);
  assert.deepEqual(lanOf([a, b], 'wg_out2')?.values['src_mac'], [MAC]);
});

test('“all but” first and second: the second gets what the first leaves out, and no more', () => {
  const a = wg('wg_out', 1, { who: 'except', macs: [MAC, MAC2] });
  const b = wg('wg_out2', 2, { who: 'except', macs: [MAC2, MAC3] });
  assert.deepEqual(lanOf([a, b], 'wg_out2')?.values['src_mac'], [MAC]);
});

test('a tunnel that’s off takes nothing: the next one gets its devices', () => {
  const a = wg('wg_out', 1, { enabled: false });
  const b = wg('wg_out2', 2);
  const w = wanted([a, b], [], data([a, b]));
  // a still has its parts, all off; b has the whole home network
  assert.equal(get(w, 'wg_out_mark_lan').values['enabled'], '0');
  assert.equal(get(w, 'wg_out2_mark_lan').values['enabled'], undefined);
  assert.equal(get(w, 'wg_out2_mark_lan').values['src_mac'], undefined);
  // turned on again, it takes them back
  const back = wanted([{ ...a, enabled: true }, b], [], data([a, b]));
  assert.ok(!has(back, 'wg_out2_mark_lan'));
});

test('a guest network is claimed whole by the first tunnel that names it; the second gets none of it', () => {
  const a = wg('wg_out', 1, { who: 'none', guests: ['guest'] });
  const b = wg('wg_out2', 2, { who: 'none', guests: ['guest'] });
  const w = wanted([a, b], [], data([a, b]));
  assert.equal(get(w, 'wg_out_mark_guest').values['src'], 'guest');
  assert.equal(get(w, 'wg_out_mark_guest').values['src_mac'], undefined);
  assert.ok(has(w, 'wg_out_guest'));
  for (const name of ['wg_out2_guest', 'wg_out2_mark_guest', 'wg_out2_leak_guest']) assert.ok(!has(w, name), name);
  assert.deepEqual(shareMacs(shares([a, b]).get('wg_out')?.get('guest')), []);
  // with the first off, the second has it
  const off = wanted([{ ...a, enabled: false }, b], [], data([a, b]));
  assert.equal(get(off, 'wg_out2_mark_guest').values['enabled'], undefined);
});

/** fw4's src_mac: none (or an empty list) is every device; “!mac” entries every device but those; else just these. */
function matches(rule: Wanted, mac: string): boolean {
  if (rule.values['enabled'] === '0') return false;
  const list = rule.values['src_mac'];
  const macs = list === undefined ? [] : typeof list === 'string' ? [list] : list;
  if (macs.length === 0) return true;
  return macs.every((m) => m.startsWith('!')) ? !macs.some((m) => m.slice(1) === mac) : macs.includes(mac);
}

test('no device matches two tunnels’ marks, and each goes through the first tunnel that’s on and names it', () => {
  const choices: Partial<TunnelForm>[] = [
    { who: 'all' },
    { who: 'none' },
    { who: 'only', macs: [MAC] },
    { who: 'only', macs: [MAC2] },
    { who: 'only', macs: [MAC, MAC2] },
    { who: 'except', macs: [MAC] },
    { who: 'except', macs: [MAC2] },
    { who: 'except', macs: [MAC, MAC2] },
  ];
  const named = (t: TunnelForm, mac: string): boolean =>
    t.who === 'all' || (t.who === 'only' && t.macs.includes(mac)) || (t.who === 'except' && !t.macs.includes(mac));
  let combos = 0;
  for (const c1 of choices)
    for (const c2 of choices)
      for (const c3 of choices)
        for (const on of [0b111, 0b101, 0b010, 0b000]) {
          const tunnels = [
            wg('wg_out', 1, { ...c1, enabled: (on & 1) !== 0 }),
            ovpn('ovpn_out', 2, { ...c2, enabled: (on & 2) !== 0 }),
            wg('wg_out2', 3, { ...c3, enabled: (on & 4) !== 0 }),
          ];
          const w = wanted(tunnels, [], data(tunnels));
          for (const mac of [MAC, MAC2, MAC3, STRANGER]) {
            const through = tunnels.filter((t) => {
              const rule = w.find((x) => x.config === 'firewall' && x.name === markSection(t.name, 'lan'));
              return rule !== undefined && matches(rule, mac);
            });
            const first = tunnels.find((t) => t.enabled && named(t, mac));
            assert.deepEqual(
              through.map((t) => t.name),
              first === undefined ? [] : [first.name],
              `${mac} in ${JSON.stringify(tunnels.map((t) => [t.name, t.enabled, t.who, t.macs]))}`,
            );
          }
          combos++;
        }
  assert.equal(combos, choices.length ** 3 * 4);
});

test('the first tunnel keeps everything it names: its share is its claim', () => {
  const a = wg('wg_out', 1, { who: 'except', macs: [MAC], guests: ['guest'] });
  assert.deepEqual(shares([a]).get('wg_out')?.get('lan'), claimOf(a, 'lan'));
  assert.deepEqual(shares([a]).get('wg_out')?.get('guest'), { all: true, macs: [] });
  assert.deepEqual(zonesOf(shares([a]).get('wg_out')), ['lan', 'guest']);
  assert.deepEqual(zonesOf(undefined), []);
});

// ---- slots ----

test('each tunnel’s mark, table and priorities are its own, whatever the kind', () => {
  const tunnels = [
    wg('wg_out', 1, { who: 'only', macs: [MAC] }),
    ovpn('ovpn_out', 2, { who: 'only', macs: [MAC2] }),
    wg('wg_out2', 3, { who: 'only', macs: [MAC3], killSwitch: false }),
  ];
  const w = wanted(tunnels, [], data(tunnels));
  const marks = new Set<string>();
  const tables = new Set<string>();
  for (const [i, t] of tunnels.entries()) {
    const slot = i + 1;
    const mark = `0x${String(slot)}0000000/0xf0000000`;
    marks.add(mark);
    const via = get(w, `${t.name}_via`).values;
    tables.add(String(via['lookup']));
    assert.equal(via['mark'], mark);
    assert.equal(via['lookup'], String(2099 + slot));
    assert.equal(via['priority'], String(1000 + 10 * i + 1));
    assert.equal(get(w, `${t.name}_main`).values['priority'], String(1000 + 10 * i));
    assert.equal(get(w, `${t.name}_main`).values['mark'], mark);
    assert.equal(get(w, `${t.name}_kill6`).values['priority'], String(1000 + 10 * i + 2));
    assert.equal(get(w, markSection(t.name, 'lan'), 'firewall').values['set_xmark'], mark);
    // the DNS forwarder's own lookups: bound to the tunnel, not marked, into its table after the kill switch
    const out = get(w, `${t.name}_out`);
    assert.equal(out.type, 'rule');
    assert.deepEqual(out.values, {
      out: t.name,
      lookup: String(2099 + slot),
      priority: String(1000 + 10 * i + 3),
      disabled: undefined,
    });
    assert.ok(!('mark' in out.values));
  }
  assert.equal(marks.size, 3);
  assert.equal(tables.size, 3);
  // no two rules of a family share a priority, so their order is never a tie
  for (const type of ['rule', 'rule6']) {
    const priorities = w.filter((x) => x.config === 'network' && x.type === type).map((x) => String(x.values['priority']));
    assert.equal(new Set(priorities).size, priorities.length, `${type}: ${priorities.join(' ')}`);
  }
});

test('a tunnel’s MARK rule sets the very mark its routing rules look for', () => {
  const tunnels = [
    wg('wg_out', 1, { who: 'only', macs: [MAC] }),
    ovpn('ovpn_out', 2),
    wg('wg_out2', 5, { who: 'none', guests: ['guest'] }),
  ];
  const w = wanted(tunnels, [], data(tunnels));
  for (const t of tunnels) {
    for (const z of ['lan', 'guest'] as const) {
      const rule = w.find((x) => x.config === 'firewall' && x.name === markSection(t.name, z));
      if (rule === undefined) continue;
      assert.equal(rule.values['set_xmark'], slotMark(t.slot));
      assert.equal(rule.values['set_xmark'], get(w, `${t.name}_via`).values['mark']);
      const leak = get(w, leakSection(t.name, z), 'firewall');
      assert.equal(leak.values['mark'], slotMark(t.slot));
    }
  }
  assert.equal(get(w, 'wg_out2_mark_guest', 'firewall').values['set_xmark'], '0x50000000/0xf0000000');
  assert.equal(get(w, 'wg_out2_via').values['lookup'], '2104');
});

// ---- one WireGuard tunnel's sections ----

test('everyone at home: one mark for the zone, no device list, no second rule to undo it', () => {
  const w = wanted([wg()], [], data());
  assert.equal(get(w, 'wg_out_mark_lan').values['src_mac'], undefined);
  assert.equal(get(w, 'wg_out_mark_lan').values['set_xmark'], '0x10000000/0xf0000000');
  assert.equal(get(w, 'wg_out_mark_lan').values['target'], 'MARK');
  assert.equal(get(w, 'wg_out_mark_lan').values['family'], 'any');
  assert.equal(get(w, 'wg_out_mark_lan').values['ipset'], undefined);
  assert.ok(!names(w).includes('wg_out_skip'));
  assert.deepEqual(zonesOf(shares([wg()]).get('wg_out')), ['lan']);
});

test('only some devices: the mark lists them; all but some: it lists them with a “!”', () => {
  assert.deepEqual(lanOf([wg('wg_out', 1, { who: 'only', macs: [MAC, MAC2] })], 'wg_out')?.values['src_mac'], [MAC, MAC2]);
  const except = wanted([wg('wg_out', 1, { who: 'except', macs: [MAC] })], [], data());
  assert.deepEqual(get(except, 'wg_out_mark_lan').values['src_mac'], [`!${MAC}`]);
  // one rule: the old second rule that took the mark off is gone
  assert.ok(!names(except).includes('wg_out_skip'));
});

test('no home devices but a guest network: only its zone, its name made fit for fw4', () => {
  const t = wg('wg_out', 1, { who: 'none', guests: ['guest'] });
  const w = wanted([t], [], data([t]));
  assert.deepEqual(zonesOf(shares([t]).get('wg_out')), ['guest']);
  assert.ok(!names(w).some((n) => n.endsWith('_lan')));
  assert.equal(get(w, 'wg_out_guest').values['src'], 'guest');
  assert.equal(get(w, 'wg_out_guest').values['dest'], 'wg_out');
  assert.equal(get(w, 'wg_out_mark_guest').values['name'], 'Mark-VPN-vpn-example-com-My-visitors-');
  assert.equal(get(w, 'wg_out_mark_guest').values['src_mac'], undefined);
  assert.equal(get(w, 'wg_out_leak_guest').values['name'], 'Block-VPN-Leak-vpn-example-com-My-visitors-');
});

test('the rules are named for the tunnel’s name on the page', () => {
  const t = wg('wg_out', 1, { label: 'Sweden (home) #1' });
  assert.equal(get(wanted([t], [], data([t])), 'wg_out_mark_lan').values['name'], 'Mark-VPN-Sweden-home-1-Home');
  const long = wg('wg_out', 1, { label: 'x'.repeat(MAX_LABEL) });
  assert.equal(get(wanted([long], [], data([long])), 'wg_out_mark_lan').values['name'], `Mark-VPN-${'x'.repeat(24)}-Home`);
});

test('home devices and guests together: each zone has its forwarding, mark and block', () => {
  const t = wg('wg_out', 1, { guests: ['guest', 'guest3'] });
  const w = wanted([t], [], data([t]));
  assert.deepEqual(zonesOf(shares([t]).get('wg_out')), ['lan', 'guest', 'guest3']);
  for (const z of ['lan', 'guest', 'guest3'])
    for (const part of ['', 'mark_', 'leak_']) assert.ok(has(w, `wg_out_${part}${z}`), `${part}${z}`);
  assert.equal(get(w, 'wg_out_lan').values['dest'], 'wg_out');
  assert.equal(get(w, 'wg_out_guest3').values['src'], 'guest3');
});

test('a WireGuard tunnel: its interface in its own table, one peer, the zone that masquerades', () => {
  const w = wanted([wg('wg_out2', 2, { mtu: '1380', presharedKey: KEY })], [], data([wg('wg_out2', 2)]));
  const iface = get(w, 'wg_out2', 'network');
  assert.equal(iface.type, 'interface');
  assert.equal(iface.values['proto'], 'wireguard');
  assert.equal(iface.values['ip4table'], '2101');
  assert.equal(iface.values['ip6table'], '2101');
  // no route of its own to the server, or Multi-WAN couldn't move it
  assert.equal(iface.values['nohostroute'], '1');
  assert.equal(iface.values['mtu'], '1380');
  assert.deepEqual(iface.values['addresses'], ['10.64.12.7/32']);
  const peer = get(w, 'wg_out2_server');
  assert.equal(peer.type, 'wireguard_wg_out2');
  assert.equal(peer.values['endpoint_host'], 'vpn.example.com');
  assert.equal(peer.values['endpoint_port'], '51820');
  assert.equal(peer.values['persistent_keepalive'], '25');
  assert.equal(peer.values['preshared_key'], KEY);
  assert.deepEqual(peer.values['allowed_ips'], ['0.0.0.0/0', '::/0']);
  assert.equal(peer.values['route_allowed_ips'], '1');
  const zone = get(w, 'wg_out2', 'firewall');
  assert.equal(zone.type, 'zone');
  assert.deepEqual(zone.values['network'], ['wg_out2']);
  assert.equal(zone.values['masq'], '1');
  assert.equal(zone.values['forward'], 'REJECT');
  // no OpenVPN parts on a WireGuard tunnel
  for (const n of ['wg_out2_default', 'wg_out2_default6']) assert.ok(!has(w, n), n);
  assert.ok(!w.some((x) => x.config === 'openvpn'));
});

test('a peer LuCI made keeps its name', () => {
  const w = wanted([wg()], [], data([wg()], { peerSections: { wg_out: 'cfg123abc' } }));
  assert.equal(get(w, 'cfg123abc').type, 'wireguard_wg_out');
  assert.ok(!has(w, 'wg_out_server'));
});

test('routing: past the main table’s own routes, then the tunnel, then nowhere', () => {
  const w = wanted([wg()], [], data());
  const main = get(w, 'wg_out_main').values;
  assert.equal(main['lookup'], 'main');
  assert.equal(main['suppress_prefixlength'], '0');
  assert.equal(main['priority'], '1000');
  assert.equal(main['mark'], '0x10000000/0xf0000000');
  const via = get(w, 'wg_out_via').values;
  assert.equal(via['lookup'], '2100');
  assert.equal(via['priority'], '1001');
  const kill = get(w, 'wg_out_kill').values;
  assert.equal(kill['action'], 'unreachable');
  assert.equal(kill['priority'], '1002');
  assert.equal(get(w, 'wg_out', 'network').values['ip4table'], '2100');
  assert.equal(get(w, 'wg_out_main').type, 'rule');
  assert.equal(get(w, 'wg_out_main6').type, 'rule6');
});

test('the kill switch off: no unreachable rule and no leak block', () => {
  const t = wg('wg_out', 1, { killSwitch: false });
  const w = wanted([t], [], data([t]));
  assert.ok(!has(w, 'wg_out_kill'));
  assert.ok(!has(w, 'wg_out_leak_lan'));
});

test('the leak block drops marked traffic that would leave by the internet zone', () => {
  const v = get(wanted([wg('wg_out2', 2)], [], data()), 'wg_out2_leak_lan').values;
  assert.equal(v['src'], 'lan');
  assert.equal(v['dest'], 'wan');
  assert.equal(v['mark'], '0x20000000/0xf0000000');
  assert.equal(v['target'], 'DROP');
  assert.equal(v['family'], 'any');
});

test('a tunnel without IPv6: their IPv6 goes nowhere, kill switch or not', () => {
  for (const killSwitch of [true, false]) {
    const t = wg('wg_out', 1, { killSwitch });
    const w = wanted([t], [], data([t]));
    assert.equal(get(w, 'wg_out_kill6').values['action'], 'unreachable');
    assert.equal(get(w, 'wg_out_main6').values['lookup'], 'main');
    assert.ok(!has(w, 'wg_out_via6'));
    // its own lookups have an IPv4 rule only
    assert.ok(has(w, 'wg_out_out'));
    assert.ok(!has(w, 'wg_out_out6'));
    assert.equal(get(w, 'wg_out', 'network').values['ip6table'], '2100');
    assert.equal(get(w, 'wg_out', 'firewall').values['masq6'], undefined);
  }
});

test('a tunnel with IPv6: into its table, nowhere only with the kill switch', () => {
  const addresses = ['10.64.12.7/32', 'fd00::7/128'];
  const on = wg('wg_out', 1, { addresses });
  const w = wanted([on], [], data([on]));
  assert.equal(get(w, 'wg_out_via6').values['lookup'], '2100');
  assert.equal(get(w, 'wg_out_kill6').values['action'], 'unreachable');
  const out6 = get(w, 'wg_out_out6');
  assert.equal(out6.type, 'rule6');
  assert.deepEqual(out6.values, { out: 'wg_out', lookup: '2100', priority: '1003', disabled: undefined });
  assert.equal(get(w, 'wg_out_out').type, 'rule');
  assert.equal(get(w, 'wg_out', 'firewall').values['masq6'], '1');
  const off = wg('wg_out', 1, { addresses, killSwitch: false });
  assert.ok(!has(wanted([off], [], data([off])), 'wg_out_kill6'));
  // the kill switch has no say over its own lookups
  assert.ok(has(wanted([off], [], data([off])), 'wg_out_out6'));
});

test('turned off: every part stays and is off, so LuCI shows it and nothing routes', () => {
  const t = wg('wg_out', 1, { enabled: false, shaper: true, downMbit: '100', upMbit: '20' });
  const w = wanted([t], [], data([t]));
  for (const name of ['wg_out_main', 'wg_out_via', 'wg_out_kill', 'wg_out_out', 'wg_out_main6', 'wg_out_kill6'])
    assert.equal(get(w, name).values['disabled'], '1', name);
  assert.equal(get(w, 'wg_out', 'network').values['disabled'], '1');
  assert.equal(get(w, 'wg_out', 'firewall').values['enabled'], '0');
  for (const name of ['wg_out_lan', 'wg_out_mark_lan', 'wg_out_leak_lan'])
    assert.equal(get(w, name).values['enabled'], '0', name);
  assert.equal(get(w, 'wg_out', 'sqm').values['enabled'], '0');
});

test('on again: the off options are unset rather than set to on', () => {
  const off = wg('wg_out', 1, { enabled: false });
  const on = wg();
  const changes = toChanges([on], [], data([on], { present: onRouter([off]) }));
  assert.deepEqual(
    changes.find((c) => nameOf(c) === 'wg_out_main' && c.op === 'unset'),
    { op: 'unset', config: 'network', section: 'wg_out_main', options: ['disabled'] },
  );
  assert.ok(!changes.some((c) => c.op === 'set' && (c.values['enabled'] === '1' || c.values['disabled'] === '0')));
});

test('the queue inside the tunnel: made with the rates in kbit, each way fair per device', () => {
  const t = wg('wg_out2', 2, { shaper: true, downMbit: '460.5', upMbit: '92' });
  const w = wanted([t], [], data([t]));
  const v = get(w, 'wg_out2', 'sqm').values;
  assert.equal(v['interface'], 'wg_out2');
  assert.equal(v['download'], '460500');
  assert.equal(v['upload'], '92000');
  assert.equal(v['iqdisc_opts'], 'dual-dsthost nat');
  assert.equal(v['eqdisc_opts'], 'dual-srchost nat');
  assert.equal(v['enabled'], '1');
});

test('the queue goes when its switch does, and is left out where SQM isn’t installed', () => {
  const was = wg('wg_out', 1, { shaper: true, downMbit: '100', upMbit: '20' });
  const now = wg();
  const changes = toChanges([now], [], data([now], { present: onRouter([was]) }));
  assert.deepEqual(changes, [{ op: 'delete', config: 'sqm', section: 'wg_out' }]);
  const noSqm = data([was], { present: { ...onRouter([was]), sqm: undefined } });
  assert.ok(!toChanges([was], [], noSqm).some((c) => c.config === 'sqm'));
  assert.ok(!toChanges([], [], noSqm).some((c) => c.config === 'sqm'));
});

test('a new tunnel starts with its rates under the internet port’s, and everything on', () => {
  const blank = blankTunnel('wireguard', 'wg_out', 1, { wanRates: { down: 500, up: 100 }, sqm: true });
  assert.equal(blank.downMbit, '460');
  assert.equal(blank.upMbit, '92');
  assert.equal(blank.shaper, true);
  assert.equal(blank.killSwitch, true);
  assert.equal(blank.useVpnDns, true);
  assert.equal(blank.enabled, true);
  assert.equal(blank.who, 'all');
  assert.equal(blank.endpointPort, '51820');
  assert.equal(blank.keepalive, '25');
  assert.deepEqual(blank.dns, []);
  assert.equal(blankTunnel('wireguard', 'wg_out', 1, { sqm: true, wanRates: undefined }).shaper, false);
  assert.equal(blankTunnel('wireguard', 'wg_out', 1, { sqm: false, wanRates: { down: 500, up: 100 } }).shaper, false);
  const o = blankTunnel('openvpn', 'ovpn_out2', 2, NO_QUEUE);
  assert.deepEqual([o.kind, o.name, o.slot, o.ovpnConfig, o.ovpnAuth], ['openvpn', 'ovpn_out2', 2, '', false]);
});

// ---- an OpenVPN tunnel's sections ----

test('an OpenVPN tunnel: an unmanaged interface on its device, routes into its table, its openvpn instance', () => {
  const t = ovpn('ovpn_out2', 2, {
    ovpnAuth: true,
    username: ' alice ',
    password: 'p@ss word',
    ovpnKeyPassword: true,
    keyPassword: 'k3y',
  });
  const w = wanted([t], [], data([t]));
  const iface = get(w, 'ovpn_out2', 'network');
  assert.equal(iface.type, 'interface');
  assert.deepEqual(iface.values, { proto: 'none', device: 'ovpn_out2', disabled: undefined });
  const v4 = get(w, 'ovpn_out2_default');
  assert.equal(v4.type, 'route');
  assert.deepEqual(v4.values, { interface: 'ovpn_out2', target: '0.0.0.0/0', table: '2101', disabled: undefined });
  const v6 = get(w, 'ovpn_out2_default6');
  assert.equal(v6.type, 'route6');
  assert.deepEqual(v6.values, { interface: 'ovpn_out2', target: '::/0', table: '2101', disabled: undefined });
  const instance = get(w, 'ovpn_out2', 'openvpn');
  assert.equal(instance.type, 'openvpn');
  assert.deepEqual(instance.values, {
    enabled: '1',
    config: '/etc/openvpn/milkflint/ovpn_out2.ovpn',
    dev: 'ovpn_out2',
    dev_type: 'tun',
    username: 'alice',
    password: 'p@ss word',
    cert_password: 'k3y',
  });
  // no WireGuard parts, and its zone carries its device’s network
  assert.ok(!has(w, 'ovpn_out2_server'));
  assert.ok(!w.some((x) => x.type === 'wireguard_ovpn_out2'));
  assert.deepEqual(get(w, 'ovpn_out2', 'firewall').values['network'], ['ovpn_out2']);
  assert.equal(get(w, 'ovpn_out2', 'milkflint').values['server'], 'nl1.example.com 1194 (UDP)');
  assert.equal(get(w, 'ovpn_out2', 'milkflint').type, 'vpn_tunnel');
  assert.equal(get(w, 'ovpn_out2_via').values['lookup'], '2101');
});

test('an OpenVPN tunnel without a login or a key password writes neither', () => {
  const w = wanted([ovpn()], [], data([ovpn()]));
  const v = get(w, 'ovpn_out', 'openvpn').values;
  for (const k of ['username', 'password', 'cert_password']) assert.ok(k in v && v[k] === undefined, k);
  // stale ones kept in the form don’t go out either
  const stale = ovpn('ovpn_out', 1, { username: 'bob', password: 'x', keyPassword: 'y' });
  const s = get(wanted([stale], [], data([stale])), 'ovpn_out', 'openvpn').values;
  assert.deepEqual([s['username'], s['password'], s['cert_password']], [undefined, undefined, undefined]);
});

test('an OpenVPN tunnel: its server may not give IPv6, so that is blocked with the kill switch off, too', () => {
  for (const killSwitch of [true, false]) {
    const t = ovpn('ovpn_out', 1, { killSwitch });
    const w = wanted([t], [], data([t]));
    assert.equal(get(w, 'ovpn_out_kill6').values['action'], 'unreachable', String(killSwitch));
    assert.equal(get(w, 'ovpn_out_via6').values['lookup'], '2100');
    // and, whatever its server gives, its own lookups have a rule for each family
    assert.equal(get(w, 'ovpn_out_out').values['out'], 'ovpn_out');
    assert.equal(get(w, 'ovpn_out_out6').values['out'], 'ovpn_out');
    assert.equal(has(w, 'ovpn_out_kill'), killSwitch);
    assert.equal(get(w, 'ovpn_out', 'firewall').values['masq6'], '1');
  }
});

test('an OpenVPN tunnel off: its instance, interface and routes are off too', () => {
  const t = ovpn('ovpn_out', 1, { enabled: false });
  const w = wanted([t], [], data([t]));
  assert.equal(get(w, 'ovpn_out', 'openvpn').values['enabled'], '0');
  assert.equal(get(w, 'ovpn_out', 'network').values['disabled'], '1');
  assert.equal(get(w, 'ovpn_out_default').values['disabled'], '1');
  assert.equal(get(w, 'ovpn_out_default6').values['disabled'], '1');
  for (const name of ['ovpn_out_out', 'ovpn_out_out6']) assert.equal(get(w, name).values['disabled'], '1', name);
  assert.equal(get(w, 'ovpn_out', 'firewall').values['enabled'], '0');
});

test('an image without OpenVPN has no /etc/config/openvpn: nothing is written to it, nor deleted from it', () => {
  const t = ovpn();
  const d = data([t], { present: { ...onRouter([t]), openvpn: undefined } });
  assert.ok(!wanted([t], [], d).some((x) => x.config === 'openvpn'));
  assert.ok(!toChanges([], [], d).some((c) => c.config === 'openvpn'));
});

// ---- the next save ----

test('the next save with the same settings changes nothing, for every kind of tunnel', () => {
  const lists: [string, TunnelForm[], string[]][] = [
    ['one, all', [wg()], []],
    ['only', [wg('wg_out', 1, { who: 'only', macs: [MAC] })], []],
    ['except and guests', [wg('wg_out', 1, { who: 'except', macs: [MAC], guests: ['guest'] })], []],
    ['guests only, no kill switch', [wg('wg_out', 1, { who: 'none', guests: ['guest2'], killSwitch: false })], []],
    ['off', [wg('wg_out', 1, { enabled: false })], []],
    [
      'IPv6, MTU and a preshared key',
      [wg('wg_out', 1, { addresses: ['10.64.12.7/32', 'fd00::7/128'], mtu: '1380', presharedKey: KEY })],
      [],
    ],
    ['a queue', [wg('wg_out', 1, { shaper: true, downMbit: '100', upMbit: '20' })], []],
    ['sites that go direct', [wg('wg_out', 1, { guests: ['guest'] })], ['bbc.co.uk', 'itv.com']],
    ['off with sites', [wg('wg_out', 1, { enabled: false })], ['bbc.co.uk']],
    ['OpenVPN', [ovpn()], []],
    [
      'OpenVPN with a login, a key password and a queue',
      [
        ovpn('ovpn_out', 1, {
          ovpnAuth: true,
          username: 'a',
          password: 'b',
          ovpnKeyPassword: true,
          keyPassword: 'c',
          shaper: true,
          downMbit: '1',
          upMbit: '1',
        }),
      ],
      [],
    ],
    ['OpenVPN off', [ovpn('ovpn_out', 1, { enabled: false })], ['bbc.co.uk']],
    [
      'three, mixed, with overlap',
      [
        wg('wg_out', 1, { label: 'Sweden', who: 'only', macs: [MAC] }),
        ovpn('ovpn_out', 2, { label: 'Work', who: 'except', macs: [MAC2], guests: ['guest'] }),
        wg('wg_out2', 3, { label: 'Spare', enabled: false }),
      ],
      ['bbc.co.uk'],
    ],
  ];
  for (const [what, tunnels, direct] of lists) {
    const d = saved(tunnels, direct);
    assert.deepEqual(toChanges(tunnels, direct, d), [], what);
    assert.deepEqual(drift(d), [], what);
  }
});

test('a tunnel saved off before any config: its empty options aren’t kept, and nothing is left to save', () => {
  // uci drops empty options rather than keeping ''
  const t = { ...blankTunnel('wireguard', 'wg_out', 1, NO_QUEUE), who: 'only' as const, macs: [MAC], enabled: false };
  const empty = { network: [], firewall: [], sqm: [], milkflint: [], dhcp: [], openvpn: [] };
  const start = data([t], { present: empty });
  const written = after(start, toChanges([t], [], start));
  const d = data([t], {
    present: {
      network: written['network'] ?? [],
      firewall: written['firewall'] ?? [],
      sqm: written['sqm'] ?? [],
      milkflint: written['milkflint'] ?? [],
      dhcp: written['dhcp'] ?? [],
      openvpn: written['openvpn'] ?? [],
    },
  });
  assert.deepEqual(drift(d), []);
  assert.deepEqual(toChanges([t], [], d), []);
});

test('what someone changed in LuCI shows as drift; options the page doesn’t manage stay', () => {
  const t = wg();
  const present = onRouter([t]);
  const rule = present.network.find((s) => s['.name'] === 'wg_out_main');
  assert.ok(rule !== undefined);
  rule['priority'] = '50';
  rule['in'] = 'lan';
  assert.deepEqual(drift(data([t], { present })), [
    { op: 'set', config: 'network', section: 'wg_out_main', values: { priority: '1000' } },
  ]);
  assert.deepEqual(drift(data([])), [], 'nothing to put back without a tunnel');
});

test('an upgrade’s enabled 1 on every firewall rule is no drift; a rule turned off elsewhere is', () => {
  // features/luci/uci-defaults fills enabled '1' into every rule after an upgrade, as LuCI's Firewall page saves it
  const t = wg();
  const present = onRouter([t], ['bbc.co.uk']);
  const rules = present.firewall.filter((s) => s['.type'] === 'rule');
  assert.deepEqual(rules.map((s) => s['.name']).sort(), ['wg_out_leak_lan', 'wg_out_mark6_lan', 'wg_out_mark_lan']);
  for (const r of rules) r['enabled'] = '1';
  const d = data([t], { direct: ['bbc.co.uk'], present });
  assert.deepEqual(drift(d), []);
  assert.deepEqual(toChanges([t], ['bbc.co.uk'], d), []);
  const leak = rules.find((s) => s['.name'] === 'wg_out_leak_lan');
  assert.ok(leak !== undefined);
  leak['enabled'] = '0';
  assert.deepEqual(drift(d), [{ op: 'unset', config: 'firewall', section: 'wg_out_leak_lan', options: ['enabled'] }]);
});

test('a tunnel saved before its DNS forwarder had a rule of its own gets it on the next save', () => {
  const tunnels = [
    wg('wg_out', 1, { addresses: ['10.64.12.7/32', 'fd00::7/128'] }),
    ovpn('ovpn_out', 2, { who: 'none', guests: ['guest'] }),
  ];
  const present = onRouter(tunnels);
  const ownLookups = ['wg_out_out', 'wg_out_out6', 'ovpn_out_out', 'ovpn_out_out6'];
  const older = { ...present, network: present.network.filter((s) => !ownLookups.includes(s['.name'])) };
  assert.ok(older.network.length < present.network.length);
  const d = data(tunnels, { present: older });
  const added = drift(d)
    .filter((c) => c.op === 'add')
    .map(nameOf);
  assert.deepEqual(added.sort(), ['ovpn_out_out', 'ovpn_out_out6', 'wg_out_out', 'wg_out_out6']);
  assert.equal(drift(d).length, 4, 'and nothing else');
});

test('settings no longer needed go; going from “only” to everyone unsets the list', () => {
  const was = wg('wg_out', 1, { who: 'only', macs: [MAC], guests: ['guest'], addresses: ['10.64.12.7/32', 'fd00::7/128'] });
  const now = wg('wg_out', 1, { addresses: ['10.64.12.7/32'] });
  const changes = toChanges([now], [], data([now], { present: onRouter([was]) }));
  assert.deepEqual(
    changes.find((c) => c.op === 'unset' && c.section === 'wg_out_mark_lan'),
    { op: 'unset', config: 'firewall', section: 'wg_out_mark_lan', options: ['src_mac'] },
  );
  const gone = changes.filter((c) => c.op === 'delete').map(nameOf);
  for (const name of ['wg_out_guest', 'wg_out_mark_guest', 'wg_out_leak_guest', 'wg_out_via6'])
    assert.ok(gone.includes(name), name);
  assert.ok(!gone.includes('wg_out_kill6'), 'kept: a tunnel without IPv6 needs it');
  // and its meta no longer lists them
  assert.ok(
    changes.some((c) => c.op === 'unset' && c.section === 'wg_out' && c.config === 'milkflint' && c.options.includes('macs')),
  );
});

test('adding a tunnel above the one a router has changes only what it adds, what that one keeps, and the order', () => {
  const a = wg('wg_out', 1, { label: 'Sweden' });
  const b = ovpn('ovpn_out', 2, { label: 'Work', who: 'only', macs: [MAC] });
  const d = data([b, a], { present: onRouter([a]) });
  const changes = toChanges([b, a], [], d);
  // a’s share shrinks: it keeps everyone but the device b, above it, takes
  assert.deepEqual(
    changes.find((c) => nameOf(c) === 'wg_out_mark_lan'),
    { op: 'set', config: 'firewall', section: 'wg_out_mark_lan', values: { src_mac: [`!${MAC}`] } },
  );
  assert.deepEqual(
    changes.find((c) => nameOf(c) === 'vpn_tunnels'),
    { op: 'set', config: 'milkflint', section: 'vpn_tunnels', values: { order: ['ovpn_out', 'wg_out'] } },
  );
  const added = changes.filter((c) => c.op === 'add').map(nameOf);
  for (const name of ['ovpn_out', 'ovpn_out_default', 'ovpn_out_default6', 'ovpn_out_via', 'ovpn_out_mark_lan'])
    assert.ok(added.includes(name), name);
  // nothing of a’s own is rewritten or removed
  assert.ok(!changes.some((c) => c.op === 'delete'));
  assert.ok(!changes.some((c) => 'section' in c && c.section.startsWith('wg_out_') && c.section !== 'wg_out_mark_lan'));
  // below it, a has everyone and b has nothing, so a is left as it was
  const below = toChanges([a, b], [], data([a, b], { present: onRouter([a]) }));
  assert.ok(!below.some((c) => nameOf(c) === 'wg_out_mark_lan'));
  assert.ok(!below.some((c) => nameOf(c) === 'ovpn_out_mark_lan'));
  // and the next save of the two changes nothing
  assert.deepEqual(toChanges([b, a], [], data([b, a], { present: presentAfter(d, changes) })), []);
});

// ---- removal and order ----

test('removing a tunnel takes every part of it, a peer LuCI made included, and nothing else', () => {
  const a = wg('wg_out', 1, { guests: ['guest'], shaper: true, downMbit: '100', upMbit: '20' });
  const present = onRouter([a]);
  present.network.push(section('wireguard_wg_out', 'cfg123abc'), section('interface', 'lan'));
  present.firewall.push(section('rule', 'Allow-Ping'));
  const d = data([a], { present });
  const left = after(d, toChanges([], [], d));
  assert.deepEqual(sectionNames(left, 'network'), ['lan']);
  assert.deepEqual(sectionNames(left, 'firewall'), ['Allow-Ping']);
  assert.deepEqual(left['sqm'], []);
  assert.deepEqual(left['milkflint'], []);
});

test('removing a tunnel leaves the others as they are, and the order without it', () => {
  const a = wg('wg_out', 1, { label: 'Sweden', who: 'only', macs: [MAC] });
  const b = ovpn('ovpn_out', 2, {
    label: 'Work',
    who: 'only',
    macs: [MAC2],
    guests: ['guest'],
    shaper: true,
    downMbit: '10',
    upMbit: '5',
  });
  const c = wg('wg_out2', 3, { label: 'Spare', who: 'only', macs: [MAC3] });
  const d = saved([a, b, c]);
  const changes = toChanges([a, c], [], d);
  const gone = changes.filter((x) => x.op === 'delete').map((x) => `${x.config}.${nameOf(x) ?? ''}`);
  const own = [
    // its interface, its routes into its table, and every routing rule: marked traffic, the kill switch and its own lookups
    ...['', '_default', '_default6'].map((n) => `network.ovpn_out${n}`),
    ...['_main', '_via', '_kill', '_out', '_main6', '_via6', '_kill6', '_out6'].map((n) => `network.ovpn_out${n}`),
    // its zone, and in each zone it has devices in the forwarding, mark and leak block
    ...['', '_lan', '_mark_lan', '_leak_lan', '_guest', '_mark_guest', '_leak_guest'].map((n) => `firewall.ovpn_out${n}`),
    'openvpn.ovpn_out',
    'sqm.ovpn_out',
    'milkflint.ovpn_out',
  ];
  assert.deepEqual([...gone].sort(), [...own].sort());
  // the sections sections.ts names are the ones it has
  for (const n of [...tunnelRules('ovpn_out'), ...tunnelRules6('ovpn_out')]) assert.ok(own.includes(`network.${n}`), n);
  for (const n of tunnelFirewall('ovpn_out'))
    assert.ok(own.includes(`firewall.${n}`) || d.present.firewall.every((x) => x['.name'] !== n), n);
  assert.deepEqual(
    changes.find((x) => nameOf(x) === 'vpn_tunnels'),
    { op: 'set', config: 'milkflint', section: 'vpn_tunnels', values: { order: ['wg_out', 'wg_out2'] } },
  );
  // the two that are left are as they were, and it doesn't touch their sections
  assert.deepEqual(
    changes.filter((x) => x.op !== 'delete' && nameOf(x) !== 'vpn_tunnels'),
    [],
  );
  assert.deepEqual(toChanges([a, c], [], saved([a, c])), []);
});

test('removing a tunnel takes its profile pointer with it, and only if it has one', () => {
  const a = wg('wg_out', 1);
  const b = wg('wg_out2', 2, { who: 'none' });
  const c = ovpn('ovpn_out', 3, { who: 'none' });
  const present = onRouter([a, b, c]);
  present.milkflint.push(section('vpn_profiles', 'vpn_profiles', { active: 'vpnp_1', active_wg_out2: 'vpnp_2', other: 'x' }));
  const d = data([a, b, c], { present });
  const unset = (list: TunnelForm[]): unknown =>
    toChanges(list, [], d).find((x) => x.op === 'unset' && x.section === 'vpn_profiles');
  assert.deepEqual(unset([a, c]), { op: 'unset', config: 'milkflint', section: 'vpn_profiles', options: ['active_wg_out2'] });
  // wg_out's pointer is plain “active”; ovpn_out has none to unset
  assert.deepEqual(unset([b, c]), { op: 'unset', config: 'milkflint', section: 'vpn_profiles', options: ['active'] });
  assert.equal(unset([a, b]), undefined);
  assert.deepEqual(unset([]), {
    op: 'unset',
    config: 'milkflint',
    section: 'vpn_profiles',
    options: ['active', 'active_wg_out2'],
  });
  // the pointer section itself stays (profiles are kept for another tunnel)
  assert.ok(!toChanges([], [], d).some((x) => x.op === 'delete' && x.section === 'vpn_profiles'));
  const left = after(d, toChanges([a, c], [], d));
  assert.deepEqual(
    left['milkflint']?.find((s) => s['.name'] === 'vpn_profiles'),
    {
      '.type': 'vpn_profiles',
      '.name': 'vpn_profiles',
      active: 'vpnp_1',
      other: 'x',
    },
  );
});

test('removing the only tunnel takes the sites that go direct, the order and the old settings with it', () => {
  const a = wg('wg_out', 1, { guests: ['guest'] });
  const present = onRouter([a], ['bbc.co.uk']);
  const d = data([a], { direct: ['bbc.co.uk'], present });
  const gone = toChanges([], ['bbc.co.uk'], d)
    .filter((x) => x.op === 'delete')
    .map((x) => `${x.config}.${nameOf(x) ?? ''}`);
  for (const n of [
    'firewall.wg_out_direct4',
    'firewall.wg_out_direct6',
    'dhcp.wg_out_direct',
    'milkflint.vpn_tunnels',
    'milkflint.wg_out',
  ])
    assert.ok(gone.includes(n), n);
  // a save with the list but no tunnel writes no list
  assert.ok(!wanted([], ['bbc.co.uk'], d).some((w) => w.config === 'dhcp'));
});

test('putting a tunnel above another changes who carries what, and the order', () => {
  const a = wg('wg_out', 1, { label: 'Sweden' });
  const b = wg('wg_out2', 2, { label: 'Work' });
  const d = saved([a, b]);
  assert.ok(has(wanted([a, b], [], d), 'wg_out_mark_lan'));
  const changes = toChanges([b, a], [], d);
  const gone = changes.filter((c) => c.op === 'delete').map(nameOf);
  const added = changes.filter((c) => c.op === 'add').map(nameOf);
  assert.deepEqual(gone.sort(), ['wg_out_lan', 'wg_out_leak_lan', 'wg_out_mark_lan']);
  assert.deepEqual(added.sort(), ['wg_out2_lan', 'wg_out2_leak_lan', 'wg_out2_mark_lan']);
  assert.deepEqual(
    changes.find((c) => nameOf(c) === 'vpn_tunnels'),
    { op: 'set', config: 'milkflint', section: 'vpn_tunnels', values: { order: ['wg_out2', 'wg_out'] } },
  );
  // marks and tables stay with their tunnel: a slot doesn't move with its place in the list
  assert.equal(get(wanted([b, a], [], d), 'wg_out2_via').values['lookup'], '2101');
  assert.equal(get(wanted([b, a], [], d), 'wg_out_via').values['lookup'], '2100');
  assert.deepEqual(toChanges([b, a], [], data([b, a], { present: presentAfter(d, changes) })), []);
});

test('putting a tunnel with fewer devices above one with more splits them between the two', () => {
  const few = wg('wg_out2', 2, { who: 'only', macs: [MAC] });
  const all = wg('wg_out', 1);
  assert.deepEqual(lanOf([all, few], 'wg_out')?.values['src_mac'], undefined);
  assert.equal(lanOf([all, few], 'wg_out2'), undefined);
  assert.deepEqual(lanOf([few, all], 'wg_out')?.values['src_mac'], [`!${MAC}`]);
  assert.deepEqual(lanOf([few, all], 'wg_out2')?.values['src_mac'], [MAC]);
});

test('withTunnel replaces a tunnel in its place, or adds it last', () => {
  const a = wg('wg_out', 1);
  const b = wg('wg_out2', 2);
  const edited = { ...a, label: 'Sweden' };
  assert.deepEqual(withTunnel([a, b], edited), [edited, b]);
  const c = ovpn('ovpn_out', 3);
  assert.deepEqual(withTunnel([a, b], c), [a, b, c]);
  assert.deepEqual(withTunnel([], a), [a]);
});

// ---- sites that go direct ----

const SETS = ['wg_out_direct4', 'wg_out_direct6'];
const DIRECT = ['wg_out_direct', ...SETS];
const isDirect = (name: string): boolean => name.startsWith('wg_out_direct');
/** A wanted section as the router keeps it (uci drops what's unset). */
const kept = (w: readonly Wanted[], config: string, name: string): Section | undefined =>
  presentOf(w)[config]?.find((s) => s['.name'] === name);

test('sites that go direct: two fw4 sets, the dhcp list that fills them, and each tunnel’s marks leave them alone', () => {
  const t = wg('wg_out', 1, { guests: ['guest'] });
  const w = wanted([t], ['bbc.co.uk'], data([t]));
  assert.deepEqual(names(w).filter(isDirect).sort(), DIRECT);
  for (const family of [4, 6] as const) {
    const set = `wg_out_direct${String(family)}`;
    assert.deepEqual(
      kept(w, 'firewall', set),
      section('ipset', set, { name: set, family: `ipv${String(family)}`, match: ['dest_ip'] }),
    );
    // no timeout: an entry that ran out mid-connection would send its later packets into the tunnel
    assert.ok('timeout' in get(w, set).values && get(w, set).values['timeout'] === undefined, 'a timeout set in LuCI is unset');
  }
  assert.deepEqual(
    kept(w, 'dhcp', 'wg_out_direct'),
    section('ipset', 'wg_out_direct', {
      name: ['wg_out_direct4', 'wg_out_direct6'],
      domain: ['bbc.co.uk'],
      table: 'fw4',
      table_family: 'inet',
    }),
  );
  // the marks: IPv4 for the first set, a twin for IPv6 and the second; every zone has both
  for (const z of ['lan', 'guest']) {
    const v4 = get(w, `wg_out_mark_${z}`).values;
    assert.equal(v4['family'], 'ipv4');
    assert.equal(v4['ipset'], '!wg_out_direct4 dest');
    assert.equal(v4['set_xmark'], '0x10000000/0xf0000000');
    const v6 = get(w, `wg_out_mark6_${z}`).values;
    assert.equal(v6['family'], 'ipv6');
    assert.equal(v6['ipset'], '!wg_out_direct6 dest');
    assert.equal(v6['set_xmark'], '0x10000000/0xf0000000');
    assert.equal(v6['src'], v4['src']);
    assert.deepEqual(v6['src_mac'], v4['src_mac']);
  }
  // no per-zone “take the mark off again” rules any more
  assert.ok(!names(w).some((n) => /^wg_out_direct_\w+_[46]$/.test(n)));
});

test('the sites are shared by every tunnel: one list, one set each, and each tunnel’s marks use them', () => {
  const a = wg('wg_out', 1, { who: 'only', macs: [MAC] });
  const b = ovpn('ovpn_out', 2, { who: 'except', macs: [MAC] });
  const w = wanted([a, b], ['bbc.co.uk', 'itv.com'], data([a, b]));
  assert.equal(w.filter((x) => isDirect(x.name)).length, 3);
  for (const t of [a, b]) {
    assert.equal(get(w, `${t.name}_mark_lan`).values['ipset'], '!wg_out_direct4 dest');
    assert.equal(get(w, `${t.name}_mark6_lan`).values['ipset'], '!wg_out_direct6 dest');
    assert.equal(get(w, `${t.name}_mark6_lan`).values['name'], get(w, `${t.name}_mark_lan`).values['name']);
  }
  assert.deepEqual(get(w, 'wg_out_direct').values['domain'], ['bbc.co.uk', 'itv.com']);
  // the first tunnel's twin names the same devices as its IPv4 mark, the second’s the rest
  assert.deepEqual(get(w, 'wg_out_mark6_lan').values['src_mac'], [MAC]);
  assert.deepEqual(get(w, 'ovpn_out_mark6_lan').values['src_mac'], [`!${MAC}`]);
});

test('without sites, or without a dnsmasq that fills sets: the marks have no set and no IPv6 twin', () => {
  const t = wg('wg_out', 1, { guests: ['guest'] });
  for (const [direct, nftset] of [
    [[], true],
    [['bbc.co.uk'], false],
    [['bbc.co.uk'], undefined],
  ] as const) {
    const w = wanted([t], direct, data([t], { nftset }));
    assert.ok(!names(w).some(isDirect), `${direct.join()} ${String(nftset)}`);
    for (const z of ['lan', 'guest']) {
      assert.equal(get(w, `wg_out_mark_${z}`).values['family'], 'any');
      assert.equal(get(w, `wg_out_mark_${z}`).values['ipset'], undefined);
      assert.ok(!has(w, `wg_out_mark6_${z}`));
    }
  }
});

test('a list that grows or empties changes the marks’ shape; a list with no tunnel is written to none', () => {
  const t = wg();
  const without = saved([t]);
  const started = toChanges([t], ['bbc.co.uk'], without);
  assert.deepEqual(
    started.find((c) => nameOf(c) === 'wg_out_mark_lan'),
    { op: 'set', config: 'firewall', section: 'wg_out_mark_lan', values: { family: 'ipv4', ipset: '!wg_out_direct4 dest' } },
  );
  assert.deepEqual(
    started
      .filter((c) => c.op === 'add')
      .map(nameOf)
      .sort(),
    [...DIRECT, 'wg_out_mark6_lan'].sort(),
  );
  const withList = saved([t], ['bbc.co.uk']);
  const emptied = toChanges([t], [], withList);
  assert.deepEqual(
    emptied
      .filter((c) => c.op === 'delete')
      .map(nameOf)
      .sort(),
    [...DIRECT, 'wg_out_mark6_lan'].sort(),
  );
  assert.deepEqual(
    emptied.find((c) => nameOf(c) === 'wg_out_mark_lan'),
    { op: 'set', config: 'firewall', section: 'wg_out_mark_lan', values: { family: 'any' } },
  );
  assert.deepEqual(
    emptied.find((c) => c.op === 'unset' && c.section === 'wg_out_mark_lan'),
    { op: 'unset', config: 'firewall', section: 'wg_out_mark_lan', options: ['ipset'] },
  );
});

test('with no tunnels, the direct sections are deleted: sets, list and the marks’ IPv6 twins', () => {
  const t = wg('wg_out', 1, { guests: ['guest'] });
  const d = saved([t], ['bbc.co.uk']);
  const changes = toChanges([], ['bbc.co.uk'], d);
  const gone = changes.filter((c) => c.op === 'delete').map((c) => `${c.config}.${nameOf(c) ?? ''}`);
  for (const n of [
    'firewall.wg_out_direct4',
    'firewall.wg_out_direct6',
    'dhcp.wg_out_direct',
    'firewall.wg_out_mark6_lan',
    'firewall.wg_out_mark6_guest',
  ])
    assert.ok(gone.includes(n), n);
  const left = after(d, changes);
  assert.deepEqual(left['dhcp'], []);
  assert.deepEqual(left['firewall'], []);
});

test('turned off: the marks are off; the sets and the list stay', () => {
  const t = wg('wg_out', 1, { enabled: false });
  const w = wanted([t], ['bbc.co.uk'], data([t]));
  for (const name of ['wg_out_mark_lan', 'wg_out_mark6_lan']) assert.equal(get(w, name).values['enabled'], '0', name);
  for (const name of DIRECT) assert.equal(get(w, name).values['enabled'], undefined, name);
  assert.deepEqual(get(w, 'wg_out_direct').values['domain'], ['bbc.co.uk']);
});

test('the list’s checks: host names as the field cleans them, at most MAX_DIRECT; none where dnsmasq can’t', () => {
  const error = (direct: string[], d: Parameters<typeof directSchema>[0] = { nftset: true }): string | undefined => {
    const r = directSchema(d).safeParse({ direct });
    return r.success ? undefined : r.error.issues[0]?.message;
  };
  assert.equal(error(['bbc.co.uk', 'www.itv.com']), undefined);
  for (const bad of [['https://bbc.co.uk/x'], ['BBC.co.uk'], ['.bbc.co.uk'], ['a/b'], ['bad_name!']])
    assert.match(error(bad) ?? '', /Not a site’s name as this list takes it/, bad[0]);
  const many = Array.from({ length: MAX_DIRECT + 1 }, (_, i) => `s${String(i)}.example`);
  assert.equal(error(many.slice(0, MAX_DIRECT)), undefined);
  assert.equal(error(many), `At most ${String(MAX_DIRECT)} sites.`);
  // an older image's dnsmasq: the list isn't written, so it isn't checked
  assert.equal(error(['bad_name!'], { nftset: false }), undefined);
  assert.equal(error(['bad_name!'], { nftset: undefined }), undefined);
});

test('a site added to the list in LuCI is part of it, as the page reads it, and no drift', () => {
  const t = wg();
  const present = onRouter([t], ['bbc.co.uk']);
  const list = present.dhcp?.find((s) => s['.name'] === 'wg_out_direct');
  assert.ok(list !== undefined);
  // LuCI's DHCP and DNS → IP Sets
  list['domain'] = ['bbc.co.uk', 'itv.com'];
  const read = directOf(present.dhcp ?? []);
  assert.deepEqual(read, ['bbc.co.uk', 'itv.com']);
  assert.deepEqual(drift(data([t], { direct: read, present })), []);
  assert.deepEqual(directOf([]), []);
  assert.deepEqual(directOf([section('ipset', 'other', { domain: ['x.example'] })]), []);
});

test('how the sites read: three, then how many more', () => {
  assert.equal(directText(['a.example']), 'a.example');
  assert.equal(directText(['a.example', 'b.example', 'c.example']), 'a.example, b.example, c.example');
  assert.equal(directText(['a', 'b', 'c', 'd', 'e']), 'a, b, c and 2 more');
});

// ---- a tunnel set up by an earlier MilkFlint ----

/**
 * What the router held when there was one tunnel: the mark for everyone and
 * a second rule taking it off “all but” devices, the sets of the sites that go
 * direct with a rule per zone and family, wg_out's DNS in vpn_client, no order.
 */
function legacyRouter(): Present {
  const p = onRouter([wg('wg_out', 1, { guests: ['guest'] })]);
  return {
    ...p,
    firewall: [
      ...p.firewall,
      section('ipset', 'wg_out_direct4', { name: 'wg_out_direct4', family: 'ipv4', match: ['dest_ip'] }),
      section('ipset', 'wg_out_direct6', { name: 'wg_out_direct6', family: 'ipv6', match: ['dest_ip'] }),
      section('rule', 'wg_out_skip', { src: 'lan', src_mac: [MAC], target: 'MARK', set_xmark: '0x0/0xf0000000' }),
      section('rule', 'wg_out_direct_lan_4', { src: 'lan', ipset: 'wg_out_direct4 dest', target: 'MARK' }),
      section('rule', 'wg_out_direct_lan_6', { src: 'lan', ipset: 'wg_out_direct6 dest', target: 'MARK' }),
    ],
    dhcp: [section('ipset', 'wg_out_direct', { name: ['wg_out_direct4', 'wg_out_direct6'], domain: ['bbc.co.uk'] })],
    milkflint: [section('vpn_client', 'vpn_client', { use_vpn_dns: '1', dns: ['10.64.0.1'] })],
  };
}

test('a router set up with one tunnel is the old layout: it works as it is, and the next save writes the new one', () => {
  // who it is now, as the old page's rules said: everyone at home but one device, and a guest network
  const t = wg('wg_out', 1, { who: 'except', macs: [MAC], guests: ['guest'] });
  const old = data([t], { direct: ['bbc.co.uk'], present: legacyRouter() });
  assert.equal(legacyLayout(old), true);
  const changes = toChanges([t], ['bbc.co.uk'], old);
  const gone = changes.filter((c) => c.op === 'delete').map((c) => `${c.config}.${nameOf(c) ?? ''}`);
  assert.deepEqual(gone.sort(), [
    'firewall.wg_out_direct_lan_4',
    'firewall.wg_out_direct_lan_6',
    'firewall.wg_out_skip',
    'milkflint.vpn_client',
  ]);
  // the new parts: the tunnel’s own meta, the order, and the sites’ IPv6 marks
  const added = changes.filter((c) => c.op === 'add').map((c) => `${c.config}.${nameOf(c) ?? ''}`);
  assert.deepEqual(added.sort(), [
    'firewall.wg_out_mark6_guest',
    'firewall.wg_out_mark6_lan',
    'milkflint.vpn_tunnels',
    'milkflint.wg_out',
  ]);
  assert.deepEqual(
    changes.find((c) => c.op === 'add' && c.name === 'wg_out' && c.config === 'milkflint'),
    {
      op: 'add',
      config: 'milkflint',
      type: 'vpn_tunnel',
      name: 'wg_out',
      values: { who: 'except', macs: [MAC], guests: ['guest'], use_vpn_dns: '1', dns: ['10.64.0.1'] },
    },
  );
  // “all but” is one rule now, and it leaves the sites that go direct alone
  assert.deepEqual(
    changes.find((c) => c.op === 'set' && c.section === 'wg_out_mark_lan'),
    {
      op: 'set',
      config: 'firewall',
      section: 'wg_out_mark_lan',
      values: { family: 'ipv4', ipset: '!wg_out_direct4 dest', src_mac: [`!${MAC}`] },
    },
  );
  const done = data([t], { direct: ['bbc.co.uk'], present: presentAfter(old, changes) });
  assert.equal(legacyLayout(done), false);
  assert.deepEqual(toChanges([t], ['bbc.co.uk'], done), []);
  assert.deepEqual(drift(done), []);
});

test('the old layout is told by what’s left of it: an old rule, wg_out’s DNS section, or no order', () => {
  const t = wg();
  const fresh = saved([t]);
  assert.equal(legacyLayout(fresh), false);
  const base = onRouter([t]);
  const skip = data([t], { present: { ...base, firewall: [...base.firewall, section('rule', 'wg_out_skip')] } });
  assert.equal(legacyLayout(skip), true);
  const direct = data([t], { present: { ...base, firewall: [...base.firewall, section('rule', 'wg_out_direct_guest_6')] } });
  assert.equal(legacyLayout(direct), true);
  const meta = data([t], { present: { ...base, milkflint: [...base.milkflint, section('vpn_client', 'vpn_client')] } });
  assert.equal(legacyLayout(meta), true);
  const noOrder = data([t], { present: { ...base, milkflint: base.milkflint.filter((s) => s['.name'] !== 'vpn_tunnels') } });
  assert.equal(legacyLayout(noOrder), true);
  // with no tunnel there's nothing to update
  assert.equal(legacyLayout(data([], { present: { ...base, milkflint: [] } })), false);
});

// ---- the checks ----

const errorsOf = (
  t: TunnelForm,
  others: TunnelForm[] = [],
  d: ClientData = data([t, ...others]),
): Record<string, string | undefined> => tunnelErrors(t, d, others);

test('a WireGuard tunnel without its keys, server or addresses can’t be saved, on or off', () => {
  const blank = blankTunnel('wireguard', 'wg_out', 1, NO_QUEUE);
  for (const t of [blank, { ...blank, enabled: false }]) {
    const errors = errorsOf(t);
    for (const field of ['private', 'public', 'host', 'addresses', 'dns']) assert.notEqual(errors[field], undefined, field);
    assert.ok(serverNeedsFixing(errors));
    assert.equal(tunnelFormSchema(data(), []).safeParse(t).success, false);
  }
  const half = { ...blank, endpointHost: 'vpn.example.com' };
  assert.notEqual(errorsOf(half)['private'], undefined);
  assert.equal(errorsOf(half)['host'], undefined);
  assert.deepEqual(errorsOf(wg()), {});
  assert.equal(tunnelFormSchema(data(), []).safeParse(wg()).success, true);
  assert.ok(!serverNeedsFixing({}));
  assert.ok(!serverNeedsFixing({ label: 'x', dns: 'y' }));
  assert.ok(isBlank(blank));
  assert.ok(!isBlank(wg()));
});

test('the schema puts each message on the field the sheet shows it under', () => {
  const bad = wg('wg_out', 1, { endpointHost: '', mtu: '5', who: 'only', macs: [] });
  const r = tunnelFormSchema(data(), []).safeParse(bad);
  assert.equal(r.success, false);
  const paths = r.error.issues.map((i) => i.path.join('.')).sort();
  assert.deepEqual(paths, ['endpointHost', 'macs', 'mtu']);
});

test('the VPN’s DNS servers are addresses the router can ask', () => {
  const of = (...dns: string[]) => errorsOf(wg('wg_out', 1, { addresses: ['10.64.12.7/32', 'fd00::7/128'], dns }))['dns'];
  for (const ip of ['10.64.0.1', 'fd00::1', '64:ff9b::192.0.2.1', '1:2:3:4:5:6:7:8'])
    assert.equal(of('10.64.0.1', ip), undefined, ip);
  // the router leaves such a one out: said here, not after the save
  for (const ip of ['abc:', ':', '123456:1', '1:2:3:4:5:6:7:8:9', 'fd00::1::2', 'fd00::1#53', '010.0.0.1'])
    assert.notEqual(of('10.64.0.1', ip), undefined, ip);
});

test('an OpenVPN tunnel without its file, or without what its server asks for, can’t be saved', () => {
  const blank = blankTunnel('openvpn', 'ovpn_out', 1, NO_QUEUE);
  assert.notEqual(errorsOf(blank)['config'], undefined);
  assert.ok(serverNeedsFixing(errorsOf(blank)));
  assert.ok(isBlank(blank));
  // WireGuard’s keys aren’t asked of it, nor its DNS server
  for (const k of ['private', 'public', 'host', 'port', 'addresses', 'dns']) assert.equal(errorsOf(blank)[k], undefined, k);
  assert.deepEqual(errorsOf(ovpn()), {});
  assert.ok(!isBlank(ovpn()));

  const auth = ovpn('ovpn_out', 1, { ovpnAuth: true });
  assert.notEqual(errorsOf(auth)['username'], undefined);
  assert.notEqual(errorsOf(auth)['password'], undefined);
  assert.equal(errorsOf({ ...auth, username: 'alice', password: 'secret' })['username'], undefined);
  assert.equal(errorsOf({ ...auth, username: 'alice', password: 'secret' })['password'], undefined);
  assert.notEqual(errorsOf({ ...auth, username: '  ', password: 'secret' })['username'], undefined);
  assert.notEqual(errorsOf({ ...auth, username: 'alice', password: 'se\ncret' })['password'], undefined);
  assert.notEqual(errorsOf({ ...auth, username: 'ali\rce', password: 'secret' })['password'], undefined);
  // a login it doesn't ask for isn't checked
  assert.equal(errorsOf(ovpn('ovpn_out', 1, { username: '', password: '' }))['username'], undefined);

  const locked = ovpn('ovpn_out', 1, { ovpnKeyPassword: true });
  assert.notEqual(errorsOf(locked)['keyPassword'], undefined);
  assert.equal(errorsOf({ ...locked, keyPassword: 'k' })['keyPassword'], undefined);
});

test('a name another tunnel has, in any case, is refused; so is a name that is too long', () => {
  const a = wg('wg_out', 1, { label: 'Sweden' });
  const b = wg('wg_out2', 2);
  assert.equal(errorsOf({ ...b, label: 'Work' }, [a])['label'], undefined);
  assert.equal(errorsOf({ ...b, label: 'Sweden' }, [a])['label'], 'Another tunnel has this name.');
  assert.equal(errorsOf({ ...b, label: ' sweden ' }, [a])['label'], 'Another tunnel has this name.');
  // its own name stays allowed
  assert.equal(errorsOf({ ...a, label: 'Sweden' }, [a])['label'], undefined);
  // a tunnel with no name of its own is called what its server is: that counts, too
  const plain = wg('wg_out', 1, { endpointHost: 'se1.example.com' });
  assert.equal(errorsOf({ ...b, label: 'SE1.example.com' }, [plain])['label'], 'Another tunnel has this name.');
  assert.equal(errorsOf({ ...b, label: 'x'.repeat(MAX_LABEL) })['label'], undefined);
  assert.match(errorsOf({ ...b, label: 'x'.repeat(MAX_LABEL + 1) })['label'] ?? '', /At most 32/);
  // an OpenVPN tunnel is called by its server's name
  const o = ovpn('ovpn_out', 1);
  assert.equal(errorsOf({ ...b, label: 'nl1.example.com' }, [o])['label'], 'Another tunnel has this name.');
});

test('its address can’t be inside one of the router’s networks, and IPv4 is required', () => {
  const check = (addresses: string[], t = wg('wg_out', 1), over: Partial<ClientData> = {}): string | undefined =>
    errorsOf({ ...t, addresses }, [], data([t], over))['addresses'];
  assert.equal(check(['10.64.12.7/32']), undefined);
  assert.equal(check(['10.64.12.7']), undefined);
  assert.match(check(['192.168.1.77/32']) ?? '', /192\.168\.1\.77 is inside/);
  assert.match(check(['192.168.9.2/32']) ?? '', /inside/);
  // a provider's wide network that holds the home network
  assert.match(check(['192.168.1.2/16']) ?? '', /inside/);
  assert.notEqual(check(['fd00::7/128']), undefined);
  assert.notEqual(check([]), undefined);
  assert.equal(check(['10.64.12.7/32', ' ', 'fd00::7/128']), undefined);
  // a tunnel's own live address isn't one of the router's networks
  const live = { taken: [{ ip: ipToInt('10.64.12.7') ?? 0, prefix: 32, name: 'wg_out' }] };
  assert.equal(check(['10.64.12.7/32'], wg('wg_out', 1), live), undefined);
  // two tunnels from one provider can share its host address, each in its own table
  assert.equal(check(['10.64.12.7/32'], wg('wg_out2', 2), live), undefined);
  // but not a wider network, whose route would sit in the main table beside the other's
  const wide = { taken: [{ ip: ipToInt('10.64.12.7') ?? 0, prefix: 24, name: 'wg_out' }] };
  assert.match(check(['10.64.12.9/24'], wg('wg_out2', 2), wide) ?? '', /inside/);
  // and another network of the router's stays out of bounds
  const guest = { taken: [{ ip: ipToInt('10.64.12.1') ?? 0, prefix: 24, name: 'guest' }] };
  assert.match(check(['10.64.12.7/32'], wg('wg_out2', 2), guest) ?? '', /inside/);
});

test('the rest of its checks', () => {
  const error = (over: Partial<TunnelForm>, field: string): string | undefined => errorsOf(wg('wg_out', 1, over))[field];
  assert.notEqual(error({ presharedKey: 'nope' }, 'psk'), undefined);
  assert.equal(error({ presharedKey: KEY }, 'psk'), undefined);
  assert.notEqual(error({ privateKey: 'short' }, 'private'), undefined);
  assert.notEqual(error({ publicKey: 'short' }, 'public'), undefined);
  assert.equal(error({ endpointHost: 'fd00::1' }, 'host'), undefined);
  assert.equal(error({ endpointHost: '203.0.113.9' }, 'host'), undefined);
  assert.notEqual(error({ endpointHost: 'bad_name!' }, 'host'), undefined);
  for (const endpointPort of ['0', '65536', 'x', '']) assert.notEqual(error({ endpointPort }, 'port'), undefined, endpointPort);
  for (const mtu of ['1279', '1501', 'x']) assert.notEqual(error({ mtu }, 'mtu'), undefined, mtu);
  for (const mtu of ['', '1280', '1500']) assert.equal(error({ mtu }, 'mtu'), undefined, mtu);
  assert.equal(error({ keepalive: '0' }, 'keepalive'), undefined);
  assert.equal(error({ keepalive: '' }, 'keepalive'), undefined);
  assert.notEqual(error({ keepalive: 'often' }, 'keepalive'), undefined);
  assert.notEqual(error({ who: 'only' }, 'macs'), undefined);
  assert.notEqual(error({ who: 'except' }, 'macs'), undefined);
  assert.notEqual(error({ who: 'only', macs: ['nope'] }, 'macs'), undefined);
  assert.equal(error({ who: 'only', macs: [MAC] }, 'macs'), undefined);
  assert.notEqual(error({ who: 'none' }, 'who'), undefined);
  assert.equal(error({ who: 'none', guests: ['guest'] }, 'who'), undefined);
  assert.notEqual(error({ shaper: true, downMbit: '100' }, 'shaper'), undefined);
  assert.notEqual(error({ shaper: true, downMbit: '0', upMbit: '10' }, 'shaper'), undefined);
  assert.equal(error({ shaper: true, downMbit: '0.5', upMbit: '10' }, 'shaper'), undefined);
  assert.equal(error({ shaper: false, downMbit: '', upMbit: '' }, 'shaper'), undefined);
});

// ---- a provider's file read in ----

const CONF = [
  '[Interface]',
  `PrivateKey = ${KEY}`,
  'Address = 10.2.0.2/32, fd00::2/128',
  'DNS = 10.2.0.1, search.example',
  'MTU = 1400',
  '',
  '[Peer]',
  `PublicKey = ${OTHER}`,
  'Endpoint = x.example.net:51821',
  'AllowedIPs = 10.0.0.0/8',
  '',
].join('\n');

test('a provider’s WireGuard config fills in its part of the tunnel and leaves the rest', () => {
  const t = wg('wg_out2', 2, { who: 'only', macs: [MAC], killSwitch: false, label: 'Work' });
  const read = readConf(t, CONF);
  assert.ok(!('error' in read));
  const f = read.form;
  assert.equal(f.endpointHost, 'x.example.net');
  assert.equal(f.endpointPort, '51821');
  assert.equal(f.keepalive, '25');
  assert.equal(f.mtu, '1400');
  assert.deepEqual(f.addresses, ['10.2.0.2/32', 'fd00::2/128']);
  assert.deepEqual(f.dns, ['10.2.0.1']);
  assert.equal(f.useVpnDns, true);
  // the tunnel's own choices stay
  assert.deepEqual([f.name, f.slot, f.label, f.who, f.macs, f.killSwitch], ['wg_out2', 2, 'Work', 'only', [MAC], false]);
  assert.equal(f.privateKey, KEY);
  assert.equal(f.publicKey, OTHER);
  // and what of it isn't used is said
  assert.equal(read.notes.length, 2);
  assert.match(read.notes.join(' '), /search domain \(search\.example\) isn’t used/);
  assert.match(read.notes.join(' '), /AllowedIPs \(10\.0\.0\.0\/8\) are replaced/);
  assert.deepEqual(errorsOf(f), {});
});

test('a config that can’t be used says why, and a config with no DNS says what to do', () => {
  const t = wg();
  const bad = readConf(t, 'nothing to see');
  assert.ok('error' in bad);
  assert.match(bad.error, /^That isn’t a WireGuard config this page can use: It has no \[Interface\] with a PrivateKey\.$/);
  const noDns = readConf(
    { ...t, dns: [] },
    CONF.replace('DNS = 10.2.0.1, search.example\n', '').replace('AllowedIPs = 10.0.0.0/8', 'AllowedIPs = 0.0.0.0/0, ::/0'),
  );
  assert.ok(!('error' in noDns));
  assert.match(noDns.notes.join(' '), /It didn’t list a DNS server/);
  assert.ok(!noDns.notes.join(' ').includes('AllowedIPs'));
  const off = readConf({ ...t, useVpnDns: false, dns: ['10.64.0.1'] }, CONF);
  assert.ok(!('error' in off));
  assert.match(off.notes.join(' '), /Its DNS server \(10\.2\.0\.1\) was saved, ready if you turn “Use VPN’s DNS” back on/);
});

test('reading a config in: an unused DNS turns on the VPN’s DNS; one turned off on purpose stays off', () => {
  const conf: WgConf = {
    privateKey: KEY,
    addresses: ['10.2.0.2/32'],
    dns: ['10.2.0.1', 'search.example'],
    mtu: '1400',
    peer: { publicKey: OTHER, presharedKey: '', endpointHost: 'x.example.net', endpointPort: '', allowedIps: [], keepalive: '' },
  };
  const f = fromConf(wg(), conf);
  assert.equal(f.endpointPort, '51820');
  assert.equal(f.keepalive, '25');
  assert.deepEqual(f.dns, ['10.2.0.1']);
  const upgraded = fromConf(wg('wg_out', 1, { useVpnDns: false, dns: [] }), conf);
  assert.equal(upgraded.useVpnDns, true);
  assert.deepEqual(upgraded.dns, ['10.2.0.1']);
  const keptOff = fromConf(wg('wg_out', 1, { useVpnDns: false, dns: ['10.64.0.1'] }), conf);
  assert.equal(keptOff.useVpnDns, false);
  assert.deepEqual(keptOff.dns, ['10.2.0.1']);
});

const imported = (over: Partial<Imported> = {}): Imported => ({
  path: '/etc/openvpn/milkflint/ovpn_out2.ovpn',
  remotes: [{ host: 'nl1.example.com', port: '1194', proto: 'udp' }],
  auth: false,
  username: undefined,
  password: undefined,
  keyPassword: false,
  dropped: [],
  notes: [],
  compress: false,
  ...over,
});

test('an OpenVPN file read in: where it connects, what it asks for, and what was left out', () => {
  const t = ovpn('ovpn_out2', 2, { label: 'Work', ovpnConfig: '', ovpnServer: '', who: 'only', macs: [MAC] });
  const plain = fromImported(t, imported());
  assert.equal(plain.form.ovpnConfig, '/etc/openvpn/milkflint/ovpn_out2.ovpn');
  assert.equal(plain.form.ovpnServer, 'nl1.example.com 1194 (UDP)');
  assert.equal(plain.form.ovpnAuth, false);
  assert.deepEqual([plain.form.label, plain.form.who, plain.form.macs, plain.form.slot], ['Work', 'only', [MAC], 2]);
  assert.deepEqual([plain.notes, plain.warn], [[], []]);
  assert.deepEqual(errorsOf(plain.form), {});

  // a login it asks for: the file's own, or what was typed before; one it doesn't ask for is dropped
  const asks = fromImported({ ...t, username: 'typed', password: 'before' }, imported({ auth: true }));
  assert.deepEqual([asks.form.ovpnAuth, asks.form.username, asks.form.password], [true, 'typed', 'before']);
  assert.notEqual(errorsOf({ ...asks.form, username: '', password: '' })['username'], undefined);
  const given = fromImported(t, imported({ auth: true, username: 'alice', password: 'secret' }));
  assert.deepEqual([given.form.username, given.form.password], ['alice', 'secret']);
  const none = fromImported({ ...t, username: 'typed', password: 'before' }, imported());
  assert.deepEqual([none.form.username, none.form.password], ['', '']);
  const locked = fromImported({ ...t, keyPassword: 'old' }, imported({ keyPassword: true }));
  assert.deepEqual([locked.form.ovpnKeyPassword, locked.form.keyPassword], [true, 'old']);
  assert.equal(fromImported({ ...t, keyPassword: 'old' }, imported()).form.keyPassword, '');

  const more = fromImported(
    t,
    imported({
      remotes: [
        { host: 'a.example', port: '443', proto: 'tcp-client' },
        { host: 'b.example', port: '1194', proto: 'udp' },
        { host: 'c.example', port: '1194', proto: 'udp6' },
      ],
      dropped: ['up', 'script-security'],
      notes: ['Its certificate was put inline.'],
      compress: true,
    }),
  );
  assert.equal(more.form.ovpnServer, 'a.example 443 (TCP-CLIENT) (and 2 more)');
  assert.equal(more.notes[0], 'Its certificate was put inline.');
  assert.match(more.notes[1] ?? '', /Left out, as they’d run programs or change the router: up, script-security/);
  assert.match(more.warn.join(' '), /compression/);
  assert.equal(
    fromImported(t, imported({ remotes: [{ host: 'a.example', port: '1', proto: 'udp6' }] })).form.ovpnServer,
    'a.example 1 (UDP)',
  );
  assert.equal(fromImported(t, imported({ remotes: [] })).form.ovpnServer, '');
});

// ---- in words ----

test('a tunnel is called by its name, or its server, or its kind', () => {
  assert.equal(labelOf(wg('wg_out', 1, { label: '  Sweden ' })), 'Sweden');
  assert.equal(labelOf(wg()), 'vpn.example.com');
  assert.equal(labelOf(wg('wg_out', 1, { endpointHost: '' })), 'WireGuard tunnel');
  assert.equal(labelOf(ovpn()), 'nl1.example.com');
  assert.equal(labelOf(ovpn('ovpn_out', 1, { ovpnServer: '' })), 'OpenVPN tunnel');
  assert.equal(serverText(wg()), 'vpn.example.com:51820');
  assert.equal(serverText(wg('wg_out', 1, { endpointHost: 'fd00::1', endpointPort: '1337' })), '[fd00::1]:1337');
  assert.equal(serverText(wg('wg_out', 1, { endpointHost: '' })), 'the VPN server');
  assert.equal(serverText(ovpn()), 'nl1.example.com 1194 (UDP)');
  assert.equal(serverText(ovpn('ovpn_out', 1, { ovpnServer: '' })), 'the VPN server');
});

test('a tunnel that comes first is named when it takes devices the one below names', () => {
  const a = wg('wg_out', 1, { label: 'Sweden', who: 'only', macs: [MAC] });
  const b = ovpn('ovpn_out', 2, { label: 'Work', guests: ['guest'] });
  const c = wg('wg_out2', 3, { label: 'Spare', who: 'only', macs: [MAC3] });
  const tunnels = [a, b, c];
  const d = data(tunnels);
  const lines = (t: TunnelForm): string[] => describeTunnel(t, tunnels, [], d).map((l) => l.text);
  assert.ok(!lines(a).some((l) => l.includes('is higher in the list')));
  assert.ok(lines(b).includes('Devices that both name go through Sweden, which is higher in the list.'));
  // c names one device only b (which names every home device the first doesn't) can take: it carries no one
  assert.ok(
    lines(c).includes('Work, higher in the list, takes everything this one names, so it carries no one until it’s moved above.'),
  );
  assert.ok(!lines(c).some((l) => l.includes('Sweden')), 'Sweden takes none of what Spare names');
  assert.deepEqual(lostText(tunnels, b, d), ['Devices that both name go through Sweden, which is higher in the list.']);
  assert.deepEqual(lostText(tunnels, a, d), []);
  // lostTo says which and where
  assert.deepEqual(
    lostTo(tunnels, b).map((l) => [l.tunnel.name, l.zones]),
    [['wg_out', ['lan']]],
  );
  assert.deepEqual(lostTo(tunnels, a), []);
  // a guest network, taken whole: nothing left
  const guests = wg('wg_out2', 3, { label: 'Spare', who: 'none', guests: ['guest'] });
  const both = [a, b, guests];
  assert.deepEqual(
    lostTo(both, guests).map((l) => [l.tunnel.name, l.zones]),
    [['ovpn_out', ['guest']]],
  );
  assert.deepEqual(lostText(both, guests, data(both)), [
    'Work, higher in the list, takes everything this one names, so it carries no one until it’s moved above.',
  ]);
  // taken from a tunnel that has more: a sentence on what goes elsewhere
  const kids = wg('wg_out', 1, { label: 'Work', who: 'none', guests: ['guest'] });
  const rest = wg('wg_out2', 2, { label: 'Spare', who: 'only', macs: [MAC3], guests: ['guest'] });
  assert.deepEqual(lostText([kids, rest], rest, data([kids, rest])), [
    'Everything on My visitors! goes through Work, which is higher in the list.',
  ]);
  // home devices and a guest network at once say both, and “go”; each tunnel that takes some has its own sentence
  const zones = {
    guestZones: [
      { id: 'guest' as const, label: 'My visitors!' },
      { id: 'guest2' as const, label: 'Kids' },
    ],
  };
  const work = ovpn('ovpn_out', 2, { label: 'Work', who: 'only', macs: [MAC2], guests: ['guest'] });
  const mixed = wg('wg_out2', 3, { label: 'Spare', guests: ['guest', 'guest2'] });
  assert.deepEqual(lostText([a, work, mixed], mixed, data([a, work, mixed], zones)), [
    'Devices that both name go through Sweden, which is higher in the list.',
    'Devices that both name and everything on My visitors! go through Work, which is higher in the list.',
  ]);
  // two that take everything between them: one sentence naming both
  const bare = wg('wg_out2', 3, { label: 'Spare' });
  assert.deepEqual(lostText([wg('wg_out', 1, { label: 'Sweden' }), ovpn('ovpn_out', 2, { label: 'Work' }), bare], bare, data()), [
    'Sweden, higher in the list, takes everything this one names, so it carries no one until it’s moved above.',
  ]);
  // with two, the verb agrees, here and in the list's lines
  const left = wg('wg_out', 1, { label: 'Sweden', who: 'only', macs: [MAC] });
  const right = ovpn('ovpn_out', 2, { label: 'Work', who: 'except', macs: [MAC] });
  const last = wg('wg_out2', 3, { label: 'Spare' });
  assert.deepEqual(lostText([left, right, last], last, data([left, right, last])), [
    'Sweden and Work, higher in the list, take everything this one names, so it carries no one until it’s moved above.',
  ]);
  assert.ok(
    describe([left, right, last], [], data([left, right, last])).some(
      (l) => l.text === 'Spare carries no one: Sweden and Work, higher up, take everything it names.',
    ),
  );
  // one that's off takes nothing, so doesn't come first; and an off tunnel says only that
  const paused = { ...a, who: 'all' as const, enabled: false };
  const off = [paused, b];
  assert.deepEqual(lostTo(off, b), []);
  assert.deepEqual(lostText(off, b, data(off)), []);
  assert.ok(!describeTunnel(b, off, [], data(off)).some((l) => l.text.includes('is higher in the list')));
  assert.deepEqual(describeTunnel(paused, off, [], data(off)), [
    { ok: false, text: 'Off: its devices go out directly, or through the next tunnel that names them.' },
  ]);
});

test('the list row says what a tunnel higher up takes of what this one names', () => {
  const a = wg('wg_out', 1, { label: 'Sweden', who: 'only', macs: [MAC] });
  const b = ovpn('ovpn_out', 2, { label: 'Work' });
  const c = wg('wg_out2', 3, { label: 'Spare', who: 'only', macs: [MAC3] });
  const all = wg('wg_out3', 4, { label: 'Everyone' });
  // the first has nothing above it
  assert.equal(takenText([a, b, c], a), undefined);
  // Work names every home device and Sweden takes one of them: some
  assert.equal(takenText([a, b, c], b), 'Sweden, higher up, takes some of them');
  // Spare names one device that Work takes: all of them
  assert.equal(takenText([a, b, c], c), 'Work, higher up, takes all of them');
  // two above it that between them take everything
  assert.equal(takenText([a, b, all], all), 'Sweden and Work, higher up, take all of them');
  assert.equal(takenText([a, c, all], all), 'Sweden and Spare, higher up, take some of them');
  // nothing in common: nothing to say
  const apart = wg('wg_out2', 2, { who: 'only', macs: [MAC2] });
  assert.equal(takenText([a, apart], apart), undefined);
  // one that's off takes nothing, and one that's off is told nothing
  assert.equal(takenText([{ ...a, who: 'all', enabled: false }, b], b), undefined);
  assert.equal(takenText([a, { ...b, enabled: false }], { ...b, enabled: false }), undefined);
  // a guest network the tunnel keeps is something it still carries
  const first = wg('wg_out', 1, { label: 'Sweden' });
  const second = wg('wg_out2', 2, { label: 'Spare', guests: ['guest'] });
  assert.equal(takenText([first, second], second), 'Sweden, higher up, takes some of them');
});

test('one tunnel in words: where it goes, who uses it, the kill switch, IPv6, DNS and the queue', () => {
  const t = wg('wg_out', 1, { who: 'except', macs: [MAC, MAC2], guests: ['guest'], shaper: true, downMbit: '400', upMbit: '80' });
  const lines = describeTunnel(t, [t], [], data([t])).map((l) => l.text);
  assert.equal(
    lines[0],
    'Connects to vpn.example.com:51820 and sends every home-network device but 2 devices and everything on My visitors! through it.',
  );
  assert.ok(lines.includes('Kill switch: if the tunnel drops, its devices get no internet rather than going out unprotected.'));
  assert.ok(lines.some((l) => l.startsWith('The VPN has no IPv6')));
  assert.ok(lines.some((l) => l.startsWith('A Smart Queue inside the tunnel (400 down, 80 up, Mbit/s)')));
  const plain = wg('wg_out', 1, { killSwitch: false, addresses: ['10.64.12.7/32', 'fd00::7/128'] });
  const p = describeTunnel(plain, [plain], [], data([plain], { sqm: false })).map((l) => l.text);
  assert.ok(p.includes('No kill switch: if the tunnel drops, its devices go out directly until it’s back.'));
  assert.ok(p.includes('Their IPv6 goes through the tunnel too.'));
  assert.ok(!p.some((l) => l.includes('Smart Queue')));
  assert.ok(describeTunnel(wg(), [wg()], [], data([wg()])).some((l) => l.text.includes('No Smart Queue inside the tunnel')));
  const o = ovpn();
  assert.ok(describeTunnel(o, [o], [], data([o])).some((l) => l.text.startsWith('Connects to nl1.example.com 1194 (UDP) and')));
  assert.ok(
    describeTunnel(o, [o], [], data([o])).some((l) =>
      l.text.includes('when its server gives it, and is blocked when it doesn’t'),
    ),
  );
});

test('who uses it, in a few words for the list', () => {
  const zones = { guestZones: [{ id: 'guest' as const, label: 'Guest Wi-Fi' }] };
  assert.equal(whoSummary(wg(), zones), 'Every home device');
  assert.equal(whoSummary(wg('wg_out', 1, { who: 'only', macs: [MAC] }), zones), 'Only 1 device');
  assert.equal(whoSummary(wg('wg_out', 1, { who: 'except', macs: [MAC, MAC2] }), zones), 'Every home device but 2 devices');
  assert.equal(whoSummary(wg('wg_out', 1, { who: 'none', guests: ['guest'] }), zones), 'Guest Wi-Fi');
  assert.equal(
    whoSummary(wg('wg_out', 1, { who: 'only', macs: [MAC], guests: ['guest'] }), zones),
    'Only 1 device and Guest Wi-Fi',
  );
  assert.equal(whoSummary(wg('wg_out', 1, { who: 'none' }), zones), 'No one');
  assert.equal(whoSummary(wg('wg_out', 1, { who: 'none', guests: ['guest2'] }), zones), 'Guest2');
});

test('their DNS: with Use VPN’s DNS on, through the tunnel to the VPN’s DNS; off, back to the router’s', () => {
  const line = (
    t: TunnelForm,
    adguard: ClientData['adguard'],
    tunnels: TunnelForm[] = [t],
  ): { ok: boolean; text: string } | undefined =>
    describeTunnel(t, tunnels, [], data(tunnels, { adguard })).find((l) => l.text.startsWith('Their DNS lookups'));

  const on = wg('wg_out', 1, { useVpnDns: true, dns: ['10.64.0.1'] });
  assert.equal(line(on, undefined)?.ok, true);
  assert.match(line(on, undefined)?.text ?? '', /VPN’s DNS \(10\.64\.0\.1\).*nowhere else/);
  assert.equal(line(on, 'automatic')?.ok, true);
  assert.match(line(on, 'automatic')?.text ?? '', /AdGuard Home.*VPN’s DNS \(10\.64\.0\.1\)/);
  assert.equal(line(wg('wg_out', 1, { useVpnDns: true, dns: [] }), undefined)?.ok, false);
  // an OpenVPN tunnel takes the DNS its server sends
  assert.match(
    line(ovpn(), undefined)?.text ?? '',
    /through the tunnel to the DNS its server gives, or to this router’s DNS if it gives none/,
  );
  assert.match(
    line(ovpn('ovpn_out', 1, { dns: ['10.8.0.1'] }), undefined)?.text ?? '',
    /VPN’s DNS \(10\.8\.0\.1\), and nowhere else/,
  );
  // a DNS address for IPv6 isn't one its tunnel can reach without IPv6
  assert.deepEqual(activeDnsOf(wg('wg_out', 1, { dns: ['10.64.0.1', 'fc00::1'] })), ['10.64.0.1']);
  assert.deepEqual(activeDnsOf(wg('wg_out', 1, { addresses: ['10.64.12.7/32', 'fd00::7/128'], dns: ['10.64.0.1', 'fc00::1'] })), [
    '10.64.0.1',
    'fc00::1',
  ]);

  const off = (over: Partial<TunnelForm> = {}): TunnelForm => wg('wg_out', 1, { useVpnDns: false, ...over });
  assert.equal(line(off(), 'tunnel')?.ok, true);
  assert.match(line(off(), 'tunnel')?.text ?? '', /through the tunnel.*nowhere else/);
  assert.match(line(off({ killSwitch: false }), 'tunnel')?.text ?? '', /this router’s DNS while the tunnel is down/);
  assert.equal(line(off(), 'automatic')?.ok, false);
  assert.match(line(off(), 'automatic')?.text ?? '', /Turn on “Use VPN’s DNS”/);
  assert.equal(line(off(), undefined)?.ok, false);
  assert.match(line(off(), undefined)?.text ?? '', /don’t go through the VPN/);

  // AdGuard Home's own path serves one tunnel: the first that's on with the VPN's DNS off
  const first = off({ label: 'First' });
  const second = wg('wg_out2', 2, { useVpnDns: false, label: 'Second' });
  assert.equal(line(first, 'tunnel', [first, second])?.ok, true);
  assert.equal(line(second, 'tunnel', [first, second])?.ok, false);
  assert.equal(line(second, 'tunnel', [{ ...first, enabled: false }, second])?.ok, true);
});

test('VPN DNS: kept per tunnel in milkflint.<tunnel>, and checked', () => {
  const t = wg('wg_out2', 2, { useVpnDns: true, dns: ['10.64.0.1', 'fc00::1'] });
  const meta = get(wanted([t], [], data([t])), 'wg_out2', 'milkflint');
  assert.equal(meta.type, 'vpn_tunnel');
  assert.equal(meta.values['use_vpn_dns'], '1');
  assert.deepEqual(meta.values['dns'], ['10.64.0.1', 'fc00::1']);
  // turning it off keeps the provider's DNS saved so turning it back on restores it
  const off = wg('wg_out2', 2, { useVpnDns: false, dns: ['10.64.0.1'] });
  const offMeta = get(wanted([off], [], data([off])), 'wg_out2', 'milkflint');
  assert.equal(offMeta.values['use_vpn_dns'], '0');
  assert.deepEqual(offMeta.values['dns'], ['10.64.0.1']);
  // who it names is kept there, too
  assert.deepEqual(
    get(
      wanted([wg('wg_out', 1, { who: 'only', macs: [MAC], guests: ['guest'], label: ' Sweden ' })], [], data()),
      'wg_out',
      'milkflint',
    ).values,
    {
      label: 'Sweden',
      who: 'only',
      macs: [MAC],
      guests: ['guest'],
      use_vpn_dns: '1',
      dns: ['10.64.0.1'],
      server: undefined,
      mtu: undefined,
    },
  );
  const noMacs = get(wanted([wg('wg_out', 1, { who: 'all', macs: [MAC] })], [], data()), 'wg_out', 'milkflint');
  assert.equal(noMacs.values['macs'], undefined);

  const error = (over: Partial<TunnelForm>): string | undefined => errorsOf(wg('wg_out', 1, over))['dns'];
  assert.notEqual(error({ useVpnDns: true, dns: [] }), undefined);
  assert.notEqual(error({ useVpnDns: true, dns: ['not-an-ip'] }), undefined);
  assert.notEqual(error({ useVpnDns: true, dns: ['fc00::1'], addresses: ['10.64.12.7/32'] }), undefined);
  assert.equal(error({ useVpnDns: true, dns: ['fc00::1'], addresses: ['10.64.12.7/32', 'fd00::7/128'] }), undefined);
  assert.equal(error({ useVpnDns: false, dns: [] }), undefined);
  assert.equal(error({ useVpnDns: true, dns: ['10.64.0.1', ''] }), undefined);
  assert.notEqual(error({ useVpnDns: false, dns: ['x.example'] }), undefined);
});

test('the whole list in words: who carries what, the order, and what has no protection', () => {
  const a = wg('wg_out', 1, { label: 'Sweden', who: 'only', macs: [MAC] });
  const b = ovpn('ovpn_out', 2, { label: 'Work', killSwitch: false });
  const d = data([a, b]);
  assert.deepEqual(
    describe([], [], data([])).map((l) => l.text),
    ['No tunnel: every device goes out directly.'],
  );
  assert.deepEqual(
    describe([{ ...a, enabled: false }], [], d).map((l) => l.text),
    ['Every tunnel is off: every device goes out directly.'],
  );
  const lines = describe([a, b], [], d).map((l) => l.text);
  assert.equal(lines[0], 'Sweden carries 1 device on your home network.');
  assert.equal(lines[1], 'Work carries every device on your home network. Sweden, higher up, takes some of them.');
  assert.ok(lines.includes('A device two tunnels name goes through the one higher in the list.'));
  assert.ok(lines.some((l) => l.startsWith('Other devices, and the router’s own traffic')));
  assert.ok(lines.some((l) => l === 'Without a kill switch: Work. If it drops, its devices go out directly until it’s back.'));
  // a tunnel whose devices all go through one higher up carries no one
  const same = wg('wg_out2', 2, { label: 'Spare' });
  assert.deepEqual(
    describe([wg('wg_out', 1, { label: 'Sweden' }), same], [], data([wg('wg_out', 1, { label: 'Sweden' }), same]))[1],
    {
      ok: false,
      text: 'Spare carries no one: Sweden, higher up, takes everything it names.',
    },
  );
  // one tunnel: no word on an order
  assert.ok(!describe([a], [], data([a])).some((l) => l.text.includes('higher in the list')));
  // two tunnels that name nobody in common still say the rule, which holds for the next one added
  assert.ok(
    describe([a, wg('wg_out2', 2, { who: 'none', guests: ['guest'], label: 'Kids' })], [], d).some((l) =>
      l.text.includes('higher in the list'),
    ),
  );
  // a tunnel that's off carries nothing
  assert.ok(!describe([a, { ...b, enabled: false }], [], d).some((l) => l.text.startsWith('Work carries')));
  const s = describe([a], ['bbc.co.uk', 'itv.com'], data([a])).find((l) => l.text.includes('bbc.co.uk'));
  assert.match(s?.text ?? '', /Sites that go direct \(bbc\.co\.uk, itv\.com\), and everything under them, skip every tunnel/);
  assert.ok(!describe([a], ['bbc.co.uk'], data([a], { nftset: false })).some((l) => l.text.includes('bbc.co.uk')));
  assert.ok(!describe([a], [], data([a])).some((l) => l.text.includes('go direct')));
});

test('with sites that go direct, the kill switch says its devices still reach them', () => {
  const lines = (t: TunnelForm, direct: string[], nftset = true): string[] =>
    describeTunnel(t, [t], direct, data([t], { nftset })).map((l) => l.text);
  const kill = (l: string): boolean => l.startsWith('Kill switch:');
  assert.match(
    lines(wg(), ['bbc.co.uk']).find(kill) ?? '',
    /no internet but the sites that go direct, rather than going out unprotected/,
  );
  assert.match(
    lines(wg(), ['bbc.co.uk'], false).find(kill) ?? '',
    /^Kill switch: if the tunnel drops, its devices get no internet rather than/,
  );
  assert.match(lines(wg(), []).find(kill) ?? '', /^Kill switch: if the tunnel drops, its devices get no internet rather than/);
  assert.match(lines(wg(), []).find((l) => l.startsWith('The VPN has no IPv6')) ?? '', /: their apps use IPv4\.$/);
});

test('the same-LAN DNS limit: a server inside the home network is asked directly', () => {
  const t = wg();
  const lines = (deviceDns: string[], tunnels = [t]): string[] =>
    describe(tunnels, [], data(tunnels, { deviceDns })).map((l) => l.text);
  const limit = (l: string): boolean => l.includes('look names up there directly, not through a VPN');
  assert.ok(lines(['192.168.1.5']).some((l) => l.startsWith('Devices told to use 192.168.1.5 look names up there') && limit(l)));
  assert.ok(lines(['192.168.1.5']).some((l) => l.endsWith('a kill switch can’t stop that on your own network.')));
  assert.ok(!lines(['9.9.9.9']).some(limit));
  assert.ok(!lines([]).some(limit));
  assert.ok(!lines(['192.168.1.5'], [{ ...t, enabled: false }]).some(limit));
});

test('the tunnel line: when the server stopped answering and what the devices get', () => {
  const clock = (epoch: number): string => `t${String(epoch)}`;
  const down = { up: false, since: 100, reason: 'no-answer' as const, dns_ok: null };
  assert.equal(
    tunnelLine(down, true, clock),
    'The server stopped answering at t100. With the kill switch on, its devices have no internet until it’s back.',
  );
  assert.equal(
    tunnelLine(down, false, clock),
    'The server stopped answering at t100. Its devices are going out directly, with this router’s DNS, until it’s back.',
  );
  assert.equal(tunnelLine({ ...down, up: true, reason: null, dns_ok: false }, true, clock), 'The VPN’s DNS isn’t answering.');
  assert.equal(tunnelLine({ ...down, up: true, reason: null, dns_ok: true }, true, clock), undefined);
  assert.equal(tunnelLine({ ...down, up: true, reason: null, dns_ok: null }, false, clock), undefined);
  assert.equal(tunnelLine(null, true, clock), undefined);
});

test('what a save did, tunnel by tunnel, and to the order', () => {
  const a = wg('wg_out', 1, { label: 'Sweden' });
  const b = ovpn('ovpn_out', 2, { label: 'Work' });
  const d = data([a, b]);
  assert.deepEqual(tunnelSummary(undefined, undefined, d), []);
  assert.deepEqual(tunnelSummary(a, undefined, d), ['Removed Sweden: its devices go out directly.']);
  assert.deepEqual(tunnelSummary(undefined, a, d), [
    'Added Sweden: vpn.example.com:51820 now carries every device on your home network.',
  ]);
  assert.deepEqual(tunnelSummary(undefined, { ...a, enabled: false }, d), ['Added Sweden, off for now.']);
  assert.deepEqual(tunnelSummary({ ...a, enabled: false }, a, d), [
    'Turned Sweden on: vpn.example.com:51820 carries every device on your home network.',
  ]);
  assert.deepEqual(tunnelSummary(a, { ...a, enabled: false }, d), [
    'Turned Sweden off: its devices go out directly, or through the next tunnel that names them.',
  ]);
  assert.deepEqual(tunnelSummary(a, { ...a, who: 'only', macs: [MAC] }, d), [
    'Sweden now carries 1 device on your home network.',
  ]);
  assert.deepEqual(tunnelSummary(a, { ...a, endpointHost: 'se2.example.com' }, d), [
    'Sweden connects to se2.example.com:51820 with the new settings.',
  ]);
  assert.deepEqual(tunnelSummary(b, { ...b, ovpnConfig: '/etc/openvpn/milkflint/other.ovpn' }, d), [
    'Work connects to nl1.example.com 1194 (UDP) with the new settings.',
  ]);
  assert.deepEqual(tunnelSummary(a, { ...a, killSwitch: false }, d), ['Turned Sweden’s kill switch off.']);
  assert.deepEqual(tunnelSummary(a, { ...a, useVpnDns: false }, d), ['Sweden’s devices use this router’s DNS.']);
  assert.deepEqual(tunnelSummary(a, { ...a, dns: ['10.64.0.9'] }, d), ['Sweden’s devices use the VPN’s DNS.']);
  assert.deepEqual(tunnelSummary(a, { ...a, shaper: true, downMbit: '9', upMbit: '3' }, d), [
    'Set the Smart Queue in Sweden to 9 down, 3 up (Mbit/s).',
  ]);
  assert.deepEqual(tunnelSummary({ ...a, shaper: true }, a, d), ['Took the Smart Queue out of Sweden.']);
  assert.deepEqual(tunnelSummary({ ...a, label: 'Old' }, a, d), ['Renamed Old to Sweden.']);
  assert.deepEqual(tunnelSummary(a, a, d), []);

  assert.deepEqual(summary([a], [a], [], [], d), ['Saved.']);
  assert.deepEqual(summary([a], [a, b], [], [], d), [
    'Added Work: nl1.example.com 1194 (UDP) now carries every device on your home network.',
  ]);
  assert.deepEqual(summary([a, b], [a], [], [], d), ['Removed Work: its devices go out directly.']);
  assert.deepEqual(summary([a, b], [b, a], [], [], d), ['New order: Work, then Sweden.']);
  // a tunnel that came or went isn't a move of the others
  assert.deepEqual(
    summary([a, b], [b, a, wg('wg_out2', 3, { label: 'Spare' })], [], [], d).filter((l) => l.startsWith('New order')),
    ['New order: Work, then Sweden, then Spare.'],
  );
  assert.ok(!summary([a, b], [a, b, wg('wg_out2', 3)], [], [], d).some((l) => l.startsWith('New order')));
  assert.match(summary([a], [a], [], ['bbc.co.uk', 'itv.com'], d).join(' '), /Sites that go direct: bbc\.co\.uk, itv\.com\./);
  assert.match(summary([a], [a], ['bbc.co.uk'], [], d).join(' '), /No sites go direct any more\./);
  assert.deepEqual(summary([a], [a], ['bbc.co.uk'], ['bbc.co.uk'], d), ['Saved.']);
  // a list on a router whose dnsmasq can't use it isn't a change
  assert.deepEqual(summary([a], [a], [], ['bbc.co.uk'], data([a], { nftset: false })), ['Saved.']);
});

test('the devices to pick from: home-network ones, not the router’s own or what’s beyond it', () => {
  const lan = { ip: ipToInt('192.168.1.1') ?? 0, prefix: 24 };
  const own = ['192.168.1.1', '192.168.9.1', '192.168.10.1', '203.0.113.30'].map((ip) => ipToInt(ip) ?? 0);
  const devices = homeDevices(
    [
      { macaddr: '02:00:00:00:00:01', hostname: 'Tablet', ipaddr: '192.168.1.120' },
      { macaddr: '02:00:00:00:00:02', ipaddr: '192.168.1.130' },
      // on a guest network: “Only these” and “All but these” are home devices
      { macaddr: '5A:00:00:00:00:03', hostname: 'Visitor', ipaddr: '192.168.9.20' },
    ],
    {
      '02:00:00:00:00:01': { name: 'Tablet.lan', ipaddrs: ['192.168.1.120'] },
      '02:00:00:00:00:02': { name: 'printer.lan', ipaddrs: ['192.168.1.130'] },
      '02:00:00:00:00:04': { name: 'tv.lan', ipaddrs: ['192.168.1.140'], ip6addrs: ['fe80::1'] },
      // the router's own bridges and internet port
      '02:00:00:00:00:10': { name: 'MilkFlint.lan', ipaddrs: ['192.168.1.1'] },
      '02:00:00:00:00:11': { name: 'MilkFlint.lan', ipaddrs: ['192.168.9.1'] },
      '02:00:00:00:00:12': { name: 'MilkFlint.lan', ipaddrs: ['192.168.10.1'] },
      '02:00:00:00:00:13': { ipaddrs: ['203.0.113.30'] },
      // the internet provider's gateway, and Smart Queue's ifb interfaces
      '00:00:5E:00:00:20': { ipaddrs: ['203.0.113.1'], ip6addrs: ['fe80::2'] },
      '02:00:00:00:00:21': { ipaddrs: [], ip6addrs: ['fe80::ff:fe00:21'] },
    },
    lan,
    own,
  );
  assert.deepEqual(devices, [
    { mac: '02:00:00:00:00:02', name: 'printer', ip: '192.168.1.130' },
    { mac: '02:00:00:00:00:01', name: 'Tablet', ip: '192.168.1.120' },
    { mac: '02:00:00:00:00:04', name: 'tv', ip: '192.168.1.140' },
  ]);
});

test('two devices with one name: each says which it is', () => {
  const a = { mac: 'aa:bb:cc:dd:ee:01', name: 'DESKTOP', ip: '192.168.1.60' };
  const b = { mac: 'aa:bb:cc:dd:ee:02', name: 'DESKTOP', ip: undefined };
  const c = { mac: 'aa:bb:cc:dd:ee:03', name: 'Tablet', ip: '192.168.1.120' };
  const d = { mac: 'aa:bb:cc:dd:ee:04', name: undefined, ip: '192.168.1.50' };
  const all = [a, b, c, d];
  assert.equal(pickerLabel(a, all), 'DESKTOP (192.168.1.60)');
  assert.equal(pickerLabel(b, all), 'DESKTOP (aa:bb:cc:dd:ee:02)');
  assert.equal(pickerLabel(c, all), 'Tablet');
  assert.equal(pickerLabel(d, all), '192.168.1.50');
});

// ---- how each tunnel is doing ----

const NOW = 1_800_000_000;

const peerOf = (over: Partial<WgPeer> = {}): WgPeer => ({
  public_key: OTHER,
  endpoint: '198.51.100.10:1337',
  allowed_ips: ['0.0.0.0/0', '::/0'],
  latest_handshake: NOW - 30,
  rx_bytes: 9_000,
  tx_bytes: 4_000,
  keepalive: 25,
  ...over,
});

const wgStatus = (name: string, peer: WgPeer | undefined, over: Partial<WgStatus> = {}): WgStatus => ({
  installed: true,
  now: NOW,
  interfaces: peer === undefined ? [] : [{ name, public_key: KEY, listen_port: null, fwmark: null, peers: [peer] }],
  tunnel: null,
  tunnels: {},
  ...over,
});

/** The watcher's state for a tunnel, as milkflint.vpn status gives it. */
const watched = (name: string, state: NonNullable<WgStatus['tunnels'][string]>['state']): WgStatus['tunnels'] => ({
  [name]: { kind: 'wireguard', slot: 1, on: true, wanted: true, killswitch: true, state, forwarder: false },
});

const instanceOf = (over: Partial<OvpnInstance> = {}): OvpnInstance => ({
  running: true,
  dco: null,
  device_up: false,
  server: null,
  client: null,
  rx: null,
  tx: null,
  mtu: null,
  problem: null,
  ...over,
});

const ovpnStatus = (instances: Record<string, OvpnInstance>, installed = true): OvpnStatus => ({
  installed,
  dco_available: false,
  now: NOW,
  instances,
});

test('a WireGuard tunnel that’s connected: the server’s last answer, and what went through it', () => {
  const live = tunnelLive(wg(), wgStatus('wg_out', peerOf()), undefined);
  assert.deepEqual(live, {
    tone: 'ok',
    word: 'Connected',
    text: 'Last answer from 198.51.100.10:1337 30s ago.',
    traffic: { down: 9_000, up: 4_000 },
    note: undefined,
  });
  // the server's own address when it hasn't said where it was heard from
  assert.match(
    tunnelLive(wg(), wgStatus('wg_out', peerOf({ endpoint: null })), undefined).text,
    /^Last answer from vpn\.example\.com:51820 30s ago\.$/,
  );
  // a handshake nearly three minutes old still counts; three doesn't
  assert.equal(tunnelLive(wg(), wgStatus('wg_out', peerOf({ latest_handshake: NOW - 179 })), undefined).word, 'Connected');
  assert.equal(tunnelLive(wg(), wgStatus('wg_out', peerOf({ latest_handshake: NOW - 180 })), undefined).word, 'No answer');
  // the watcher's word on the VPN's DNS rides along
  const dns = tunnelLive(
    wg(),
    wgStatus('wg_out', peerOf(), { tunnels: watched('wg_out', { up: true, since: NOW - 500, reason: null, dns_ok: false }) }),
    undefined,
  );
  assert.equal(dns.note, 'The VPN’s DNS isn’t answering.');
  // another tunnel's interface is not this one's
  const second = wg('wg_out2', 2);
  const status = wgStatus('wg_out', peerOf());
  assert.equal(tunnelLive(second, status, undefined).word, 'Not up');
});

test('a WireGuard tunnel that went quiet, never answered, or isn’t up', () => {
  const stale = peerOf({ latest_handshake: NOW - 500 });
  const quiet = tunnelLive(wg(), wgStatus('wg_out', stale), undefined);
  assert.equal(quiet.tone, 'warn');
  assert.equal(quiet.word, 'No answer');
  assert.equal(quiet.text, 'No answer from the server for 8m. With the kill switch on, its devices have no internet meanwhile.');
  assert.deepEqual(quiet.traffic, { down: 9_000, up: 4_000 });
  assert.equal(
    tunnelLive(wg('wg_out', 1, { killSwitch: false }), wgStatus('wg_out', stale), undefined).text,
    'No answer from the server for 8m. Its devices go out directly meanwhile.',
  );
  // the watcher says when it stopped answering, and what the devices get
  const watcher = tunnelLive(
    wg(),
    wgStatus('wg_out', stale, { tunnels: watched('wg_out', { up: false, since: NOW - 400, reason: 'no-answer', dns_ok: null }) }),
    undefined,
  );
  assert.match(
    watcher.text,
    /^The server stopped answering at .*\. With the kill switch on, its devices have no internet until it’s back\.$/,
  );
  // wg_out's verdict from an older router is the one-tunnel field
  const older = tunnelLive(
    wg(),
    wgStatus('wg_out', stale, { tunnel: { up: false, since: NOW - 400, reason: 'no-answer', dns_ok: null } }),
    undefined,
  );
  assert.match(older.text, /^The server stopped answering at /);
  assert.doesNotMatch(
    tunnelLive(
      wg('wg_out2', 2),
      wgStatus('wg_out2', stale, { tunnel: { up: false, since: NOW - 400, reason: 'no-answer', dns_ok: null } }),
      undefined,
    ).text,
    /stopped answering/,
  );

  const never = tunnelLive(wg(), wgStatus('wg_out', peerOf({ latest_handshake: 0 })), undefined);
  assert.deepEqual([never.tone, never.word], ['warn', 'No answer']);
  assert.equal(never.text, 'No answer from the server yet: check the keys and the server’s address and port.');
  assert.equal(never.traffic, undefined);

  const gone = tunnelLive(wg(), wgStatus('wg_out', undefined), undefined);
  assert.deepEqual([gone.tone, gone.word], ['warn', 'Not up']);
  assert.match(gone.text, /can’t bring it up/);
  assert.equal(tunnelLive(wg(), undefined, undefined).word, 'Not up');
});

test('a tunnel that’s off says so, whatever the router says of it', () => {
  for (const t of [wg('wg_out', 1, { enabled: false }), ovpn('ovpn_out', 1, { enabled: false })]) {
    const live = tunnelLive(
      t,
      wgStatus(t.name, peerOf()),
      ovpnStatus({ [t.name]: instanceOf({ client: { up: true, since: NOW, ipv4: null, ipv6: null, dns: [], remote: null } }) }),
    );
    assert.deepEqual([live.tone, live.word], ['off', 'Off']);
    assert.equal(live.traffic, undefined);
  }
});

test('an OpenVPN tunnel that’s up, has a problem, is connecting, isn’t running, or isn’t in the image', () => {
  const up = instanceOf({
    device_up: true,
    client: { up: true, since: NOW - 3_700, ipv4: '10.8.0.6', ipv6: null, dns: ['10.8.0.1'], remote: 'nl1.example.com:1194' },
    rx: 1_000,
    tx: 500,
    mtu: 1440,
  });
  const connected = tunnelLive(ovpn(), undefined, ovpnStatus({ ovpn_out: up }));
  assert.deepEqual(connected, {
    tone: 'ok',
    word: 'Connected',
    text: 'Connected to nl1.example.com:1194 for 1h 1m.',
    traffic: { down: 1_000, up: 500 },
    note: undefined,
    // the MTU the router gave it, for its sheet's MTU field
    mtu: 1440,
  });
  assert.equal(tunnelLive(ovpn(), undefined, ovpnStatus({ ovpn_out: { ...up, mtu: null } })).mtu, undefined);
  // no byte counts yet: no traffic; the watcher's DNS verdict is the note
  const noCounts = tunnelLive(
    ovpn(),
    wgStatus('ovpn_out', undefined, { tunnels: watched('ovpn_out', { up: true, since: NOW - 10, reason: null, dns_ok: false }) }),
    ovpnStatus({
      ovpn_out: {
        ...up,
        rx: null,
        tx: null,
        client: { ...up.client, up: true, since: null, remote: null } as NonNullable<OvpnInstance['client']>,
      },
    }),
  );
  assert.equal(noCounts.traffic, undefined);
  assert.equal(noCounts.note, 'The VPN’s DNS isn’t answering.');
  assert.equal(noCounts.text, 'Connected to nl1.example.com 1194 (UDP) for 10s.');
  // its server sent no DNS and none is entered: lookups go to the router's own, which the page says
  const silent = ovpnStatus({ ovpn_out: { ...up, client: { ...up.client, dns: [] } as NonNullable<OvpnInstance['client']> } });
  assert.match(tunnelLive(ovpn(), undefined, silent).note ?? '', /gave no DNS servers.*outside the tunnel/);
  assert.equal(tunnelLive(ovpn('ovpn_out', 1, { dns: ['10.8.0.1'] }), undefined, silent).note, undefined);
  assert.equal(tunnelLive(ovpn('ovpn_out', 1, { useVpnDns: false }), undefined, silent).note, undefined);
  // OpenVPN not yet aware the server went quiet: the watcher's word
  const quiet = tunnelLive(
    ovpn(),
    wgStatus('ovpn_out', undefined, {
      tunnels: watched('ovpn_out', { up: false, since: NOW - 30, reason: 'no-answer', dns_ok: null }),
    }),
    ovpnStatus({ ovpn_out: up }),
  );
  assert.deepEqual([quiet.tone, quiet.word], ['warn', 'No answer']);
  assert.match(
    quiet.text,
    /^The server stopped answering at .+\. With the kill switch on, its devices have no internet until it’s back\.$/,
  );
  // ended, its last word still "up"
  const crashed = tunnelLive(ovpn(), undefined, ovpnStatus({ ovpn_out: { ...up, running: false } }));
  assert.deepEqual([crashed.tone, crashed.word], ['warn', 'Not running']);
  // a handshake a moment ago, and the watcher has it down since
  const wgDown = tunnelLive(
    wg(),
    wgStatus('wg_out', peerOf({ latest_handshake: NOW - 45 }), {
      tunnels: watched('wg_out', { up: false, since: NOW - 20, reason: 'no-answer', dns_ok: null }),
    }),
    undefined,
  );
  assert.deepEqual([wgDown.tone, wgDown.word], ['warn', 'No answer']);
  assert.match(wgDown.text, /^The server stopped answering at /);
  // AmneziaWG's values are among the server's
  assert.equal(serverNeedsFixing({ awg: 'Bad AmneziaWG parameters.' }), true);

  const failed = tunnelLive(
    ovpn(),
    undefined,
    ovpnStatus({ ovpn_out: instanceOf({ problem: { code: 'auth', line: 'AUTH_FAILED', at: NOW - 5 } }) }),
  );
  assert.deepEqual([failed.tone, failed.word], ['warn', 'Not connected']);
  assert.equal(
    failed.text,
    'The server turned down the username or password. With the kill switch on, its devices have no internet until it connects.',
  );
  assert.match(
    tunnelLive(
      ovpn('ovpn_out', 1, { killSwitch: false }),
      undefined,
      ovpnStatus({ ovpn_out: instanceOf({ problem: { code: 'tls', line: '', at: NOW } }) }),
    ).text,
    /Its devices go out directly until it connects\.$/,
  );

  const connecting = tunnelLive(ovpn(), undefined, ovpnStatus({ ovpn_out: instanceOf({ running: true }) }));
  assert.deepEqual([connecting.tone, connecting.word], ['wait', 'Connecting']);
  assert.match(connecting.text, /^Connecting to nl1\.example\.com 1194 \(UDP\)… With the kill switch on/);

  for (const status of [ovpnStatus({}), ovpnStatus({ ovpn_out: instanceOf({ running: false }) }), undefined]) {
    const idle = tunnelLive(ovpn(), undefined, status);
    assert.deepEqual([idle.tone, idle.word], ['warn', 'Not running']);
  }

  const missing = tunnelLive(ovpn(), undefined, ovpnStatus({}, false));
  assert.deepEqual([missing.tone, missing.word], ['warn', 'Not installed']);
  assert.match(missing.text, /no OpenVPN/);
});

test('the page’s answer: none, off, trouble, connecting, or connected', () => {
  const a = wg('wg_out', 1, { label: 'Sweden' });
  const b = ovpn('ovpn_out', 2, { label: 'Work' });
  const live = (tone: TunnelLive['tone'], text = 'because'): TunnelLive => ({ tone, word: 'w', text });
  const lives = (...l: [string, TunnelLive][]): ReadonlyMap<string, TunnelLive> => new Map(l);

  assert.deepEqual(answerOf([], lives()), {
    tone: 'off',
    badge: 'None',
    headline: 'No VPN set up yet',
    text: 'Add a tunnel with your VPN provider’s WireGuard or OpenVPN file: you check who uses it before it’s saved.',
  });
  const off = { ...a, enabled: false };
  assert.deepEqual(answerOf([off], lives()), {
    tone: 'off',
    badge: 'Off',
    headline: 'Every device goes out directly',
    text: 'Its tunnel is off.',
  });
  assert.equal(answerOf([off, { ...b, enabled: false }], lives()).text, 'Every tunnel is off.');

  assert.deepEqual(answerOf([a, b], lives(['wg_out', live('ok')], ['ovpn_out', live('warn', 'It went wrong.')])), {
    tone: 'warn',
    badge: 'Not connected',
    headline: 'Work isn’t connected',
    text: 'It went wrong.',
  });
  const both = answerOf([a, b], lives(['wg_out', live('warn')], ['ovpn_out', live('warn')]));
  assert.deepEqual(
    [both.badge, both.headline, both.text],
    ['2 not connected', '2 tunnels aren’t connected', 'Open each one below to see why.'],
  );
  // trouble comes before waiting
  assert.equal(answerOf([a, b], lives(['wg_out', live('wait')], ['ovpn_out', live('warn')])).tone, 'warn');
  // a tunnel that's off can't be the trouble
  assert.equal(
    answerOf([a, { ...b, enabled: false }], lives(['wg_out', live('ok', 'fine')], ['ovpn_out', live('warn')])).headline,
    'Connected through Sweden',
  );

  assert.deepEqual(answerOf([a], lives(['wg_out', live('wait')])), {
    tone: 'wait',
    badge: 'Connecting',
    headline: 'Connecting Sweden…',
    text: 'It usually takes a few seconds.',
  });
  assert.equal(answerOf([a, b], lives(['wg_out', live('wait')], ['ovpn_out', live('wait')])).headline, 'Connecting…');

  assert.deepEqual(answerOf([a], lives(['wg_out', live('ok', 'Last answer 30s ago.')])), {
    tone: 'ok',
    badge: 'Connected',
    headline: 'Connected through Sweden',
    text: 'Last answer 30s ago.',
  });
  const together = answerOf([a, b], lives(['wg_out', live('ok')], ['ovpn_out', live('ok')]));
  assert.deepEqual([together.tone, together.headline], ['ok', '2 tunnels connected']);
  assert.match(together.text, /a device two of them name goes through the one higher in the list/);
});

test('answerOf from real statuses: a mixed pair, one connected and one asking for a login it hasn’t got', () => {
  const a = wg('wg_out', 1, { label: 'Sweden' });
  const b = ovpn('ovpn_out', 2, { label: 'Work' });
  const wgS = wgStatus('wg_out', peerOf());
  const fine = ovpnStatus({
    ovpn_out: instanceOf({
      client: { up: true, since: NOW - 60, ipv4: null, ipv6: null, dns: [], remote: 'nl1.example.com:1194' },
    }),
  });
  const broken = ovpnStatus({ ovpn_out: instanceOf({ problem: { code: 'auth', line: '', at: NOW } }) });
  const make = (o: OvpnStatus): ReadonlyMap<string, TunnelLive> => new Map([a, b].map((t) => [t.name, tunnelLive(t, wgS, o)]));
  assert.equal(answerOf([a, b], make(fine)).headline, '2 tunnels connected');
  const trouble = answerOf([a, b], make(broken));
  assert.equal(trouble.headline, 'Work isn’t connected');
  assert.match(trouble.text, /username or password/);
});

// ---- OpenVPN's MTU and Smart Queue's room for it ----

test('an OpenVPN tunnel’s MTU: kept in milkflint.<tunnel> (ovpn-event sets the device), empty for what fits on the line', () => {
  const t = ovpn('ovpn_out2', 2, { mtu: '1400' });
  assert.equal(get(wanted([t], [], data([t])), 'ovpn_out2', 'milkflint').values['mtu'], '1400');
  assert.equal(get(wanted([ovpn('ovpn_out2', 2)], [], data()), 'ovpn_out2', 'milkflint').values['mtu'], undefined);
  // WireGuard's stays on its interface
  assert.equal(get(wanted([wg('wg_out', 1, { mtu: '1380' })], [], data()), 'wg_out', 'milkflint').values['mtu'], undefined);
  const err = (mtu: string): string | undefined => tunnelErrors(ovpn('ovpn_out', 1, { mtu }), data(), [])['mtu'];
  assert.equal(err(''), undefined);
  assert.equal(err('1280'), undefined);
  assert.equal(err('1500'), undefined);
  assert.match(err('1279') ?? '', /what fits on the line/);
  assert.notEqual(err('1501'), undefined);
  assert.notEqual(err('14x0'), undefined);
});

/** The internet port's queue at 98 Mbit/s up, as Smart Queue saved it. */
const wanQueue = (values: Record<string, string> = {}): Section =>
  section('queue', 'eth1', {
    enabled: '1',
    interface: 'pppoe-wan',
    download: '860000',
    upload: '98000',
    qdisc: 'cake',
    eqdisc_opts: 'nat dual-srchost ack-filter',
    ...values,
  });
const withQueue = (tunnels: TunnelForm[], q: Section | undefined): ClientData => {
  const d = data(tunnels);
  // a tunnel's own queue before it isn't the internet's
  return {
    ...d,
    present: {
      ...d.present,
      sqm: [
        section('queue', 'ovpn_out', { interface: 'ovpn_out', upload: '88000', qdisc: 'cake' }),
        ...(q === undefined ? [] : [q]),
      ],
    },
  };
};

test('Smart Queue’s upload room: given while an OpenVPN tunnel is on, taken back when none is, only where the router chose it', () => {
  const on = [ovpn()];
  const give = queueMemory(on, withQueue(on, wanQueue()));
  assert.deepEqual(give, [
    {
      op: 'set',
      config: 'sqm',
      section: 'eth1',
      values: {
        eqdisc_opts: 'nat dual-srchost ack-filter memlimit 19600000',
        qdisc_advanced: '1',
        qdisc_really_really_advanced: '1',
      },
    },
  ]);
  assert.equal(openvpnRoomMib(on, withQueue(on, wanQueue())), 19);
  // already there: nothing to write (Smart Queue isn't restarted)
  const has = wanQueue({ eqdisc_opts: 'nat dual-srchost ack-filter memlimit 19600000' });
  assert.deepEqual(queueMemory(on, withQueue(on, has)), []);
  assert.equal(openvpnRoomMib(on, withQueue(on, has)), undefined);
  // the tunnel off, or gone: back to CAKE's own
  const off = [ovpn('ovpn_out', 1, { enabled: false })];
  assert.deepEqual(queueMemory(off, withQueue(off, has)), [
    {
      op: 'set',
      config: 'sqm',
      section: 'eth1',
      values: { eqdisc_opts: 'nat dual-srchost ack-filter', qdisc_advanced: '1', qdisc_really_really_advanced: '1' },
    },
  ]);
  assert.deepEqual(queueMemory([], withQueue([], wanQueue({ eqdisc_opts: 'memlimit 19600000' }))), [
    { op: 'unset', config: 'sqm', section: 'eth1', options: ['eqdisc_opts'] },
  ]);
  // WireGuard only: nothing
  assert.deepEqual(queueMemory([wg()], withQueue([wg()], wanQueue())), []);
  // Smart Queue off: none given (and one given goes)
  assert.deepEqual(queueMemory(on, withQueue(on, wanQueue({ enabled: '0' }))), []);
  assert.equal(queueMemory(on, withQueue(on, wanQueue({ enabled: '0', eqdisc_opts: 'memlimit 19600000' })))[0]?.op, 'unset');
  // Low, or a limit entered by hand: left as they are
  assert.deepEqual(queueMemory(on, withQueue(on, wanQueue({ eqdisc_opts: 'memlimit 1225000' }))), []);
  assert.deepEqual(queueMemory(on, withQueue(on, wanQueue({ eqdisc_opts: 'memlimit 8mb' }))), []);
  // a slow line: CAKE's own is room enough
  assert.deepEqual(queueMemory(on, withQueue(on, wanQueue({ upload: '10000' }))), []);
  // no Smart Queue at all
  assert.deepEqual(queueMemory(on, withQueue(on, undefined)), []);
  // memlimit is CAKE's: a queue of fq_codel's (set in LuCI, or no qdisc: sqm's default) is left alone
  assert.deepEqual(queueMemory(on, withQueue(on, wanQueue({ qdisc: 'fq_codel' }))), []);
  assert.deepEqual(queueMemory(on, withQueue(on, { ...wanQueue(), qdisc: undefined } as unknown as Section)), []);
  // a long rtt at a high speed: CAKE's own (45 MB at 300 Mbit/s and 300 ms) is more than the room
  assert.deepEqual(queueMemory(on, withQueue(on, wanQueue({ upload: '300000', eqdisc_opts: 'nat rtt 300ms' }))), []);
  assert.equal(queueMemory(on, withQueue(on, wanQueue({ upload: '300000', eqdisc_opts: 'nat oceanic' }))).length, 0);
  assert.equal(queueMemory(on, withQueue(on, wanQueue({ upload: '300000', eqdisc_opts: 'nat rtt 50ms' }))).length, 1);
  // an rtt that can't be told: nothing given
  assert.deepEqual(queueMemory(on, withQueue(on, wanQueue({ eqdisc_opts: 'rtt fast' }))), []);
});

test('the room goes with a save, says so, and isn’t a setting changed elsewhere', () => {
  const on = [ovpn()];
  const d = { ...withQueue(on, wanQueue()), tunnels: on };
  const changes = toChanges(on, [], d);
  assert.ok(changes.some((c) => c.op === 'set' && c.config === 'sqm' && c.section === 'eth1'));
  assert.ok(!drift(d).some((c) => 'section' in c && c.section === 'eth1'));
  assert.ok(summary([], on, [], [], d).includes('Smart Queue’s upload gets 19 MiB of memory while an OpenVPN tunnel is on.'));
  const has = { ...withQueue(on, wanQueue({ eqdisc_opts: 'memlimit 19600000' })), tunnels: on };
  const off = [ovpn('ovpn_out', 1, { enabled: false })];
  assert.ok(summary(on, off, [], [], has).includes('Smart Queue’s upload is back to its usual memory.'));
  // the sheet says it too
  assert.equal(queueMemoryNote(on, d), 'Smart Queue’s upload gets 19 MiB of memory while an OpenVPN tunnel is on.');
  assert.equal(queueMemoryNote(on, has), undefined);
});

test('an OpenVPN tunnel’s sheet warns when Smart Queue’s upload memory is Low', () => {
  const t = ovpn();
  const on = [t];
  const low = withQueue(on, wanQueue({ eqdisc_opts: 'memlimit 1225000' }));
  assert.ok(describeTunnel(t, on, [], low).some((l) => !l.ok && l.text.includes('set to Low')));
  const auto = withQueue(on, wanQueue());
  assert.ok(!describeTunnel(t, on, [], auto).some((l) => l.text.includes('set to Low')));
  // Smart Queue off: nothing to warn of
  const lowOff = withQueue(on, wanQueue({ enabled: '0', eqdisc_opts: 'memlimit 1225000' }));
  assert.ok(!describeTunnel(t, on, [], lowOff).some((l) => l.text.includes('set to Low')));
  assert.ok(!describeTunnel(wg(), [wg()], [], low).some((l) => l.text.includes('set to Low')));
});

test('a tunnel’s server, address or DNS server written with leading zeros says how to write it', () => {
  const errors = (over: Partial<TunnelForm>): Record<string, string | undefined> =>
    tunnelErrors(wg('wg_out', 1, over), data(), []);
  assert.equal(errors({ endpointHost: '203.0.113.010' })['host'], 'Write it without leading zeros: 203.0.113.10.');
  assert.equal(errors({ endpointHost: '203.0.113.10' })['host'], undefined);
  assert.equal(errors({ addresses: ['10.64.12.07/32'] })['addresses'], 'Write it without leading zeros: 10.64.12.7/32.');
  assert.equal(errors({ dns: ['10.64.0.01'] })['dns'], 'Write it without leading zeros: 10.64.0.1.');
  assert.equal(errors({ dns: ['10.64.0.1', 'fd00::1'] })['dns'], undefined);
});
const AWG_CONFIG = [
  'Jc = 5',
  'Jmin = 8',
  'Jmax = 80',
  'S1 = 40',
  'S2 = 55',
  'S3 = 16',
  'S4 = 8',
  'H1 = 5-1000',
  'H2 = 1250',
  'H3 = 1500-1800',
  'H4 = 4294967295',
  'I1 = <b 0x0022><rc 5><r 10><t><c><rd 3>',
].join('\n');

const readAwgOf = (fields: string): unknown => Object.fromEntries(fields.split('\n').map((l) => l.split(' = ')));

test('a provider AmneziaWG file keeps the tunnel slot, DNS, kill switch and priorities on switching back', () => {
  const old = wg('wg_out', 1, { label: 'Work', who: 'only', macs: [MAC], killSwitch: true });
  const input = readConf(old, CONF.replace('[Interface]', '[Interface]\n' + AWG_CONFIG));
  assert.ok(!('error' in input));
  const t = input.form;
  assert.equal(t.awg?.I1, '<b 0x0022><rc 5><r 10><t><c><rd 3>');
  const d = saved([t], ['example.org'], { amneziawg: true });
  assert.deepEqual(tunnelErrors(t, d, []), {});
  assert.match(tunnelErrors(t, data(), [])['awg'] ?? '', /firmware/);
  const link = d.present.network.find((s) => s['.name'] === t.name);
  assert.equal(link?.['proto'], 'amneziawg');
  assert.deepEqual(readAwg(link), t.awg);
  assert.deepEqual(toChanges([t], d.direct, d), []);
  assert.equal(vpnsOn(d.present.network, [], d.present.milkflint).filter((r) => r.id === t.name).length, 1);
  const original = readConf(t, CONF);
  assert.ok(!('error' in original));
  assert.equal(original.form.awg, undefined);
  const change = toChanges([original.form], d.direct, d);
  assert.ok(change.every((c) => c.config === 'network' && 'section' in c && c.section === t.name));
  assert.deepEqual(presentAfter(d, change), onRouter([original.form], d.direct));
});

test('a profile with empty optional packets, or junk of one size, is read as the AmneziaWG tools read it', () => {
  const read = (fields: string) => readConf(wg(), CONF.replace('[Interface]', '[Interface]\n' + fields));
  const empty = read(AWG_CONFIG + '\nI2 =\nI3=\nI4 = \nI5 =');
  assert.ok(!('error' in empty));
  assert.deepEqual(empty.form.awg, readAwgOf(AWG_CONFIG));
  const oneSize = read(AWG_CONFIG.replace('Jmin = 8', 'Jmin = 80'));
  assert.ok(!('error' in oneSize));
  assert.equal(oneSize.form.awg?.Jmin, '80');
  // the tools refuse an empty number, and a file of nothing but empty packets isn't plain WireGuard
  for (const fields of [AWG_CONFIG.replace('Jc = 5', 'Jc ='), AWG_CONFIG.replace('H2 = 1250', 'H2 ='), 'I1 =\nI2 ='])
    assert.ok('error' in read(fields), fields);
});

test('a file with junk packets and no headers has WireGuard’s own, for a provider with plain WireGuard', () => {
  const read = (fields: string) => readConf(wg(), CONF.replace('[Interface]', '[Interface]\n' + fields));
  const junk = read('Jc = 4\nJmin = 40\nJmax = 70');
  assert.ok(!('error' in junk));
  assert.deepEqual(junk.form.awg, { Jc: '4', Jmin: '40', Jmax: '70', H1: '1', H2: '2', H3: '3', H4: '4' });
  assert.deepEqual(tunnelErrors(junk.form, saved([junk.form], [], { amneziawg: true }), []), {});
  // some of them left out is a file cut short
  for (const fields of ['Jc = 4\nJmin = 40\nJmax = 70\nH1 = 1\nH2 = 2', 'S1 = 40\nS2 = 55'])
    assert.ok('error' in read(fields), fields);
});

test('reject unsupported, partial and conflicting obfuscation settings instead of silently changing protocol', () => {
  for (const fields of [
    'H1=100',
    'HeaderProtectionKey=' + KEY,
    'RandomTrailers=on',
    'I6=<t>',
    AWG_CONFIG + '\nh2=16',
    ...[
      ['Jc = 5', 'Jc = 129'],
      ['Jmin = 8', 'Jmin = 81'],
      ['Jmax = 80', 'Jmax = 1300'],
      ['S2 = 55', 'S2 = 96'],
      ['H2 = 1250', 'H2 = 1000'],
      ['H1 = 5-1000', 'H1 = 500-50'],
      ['4294967295', '4294967296'],
      ['<rc 5>', '<rc 65535>'],
      ['<b 0x0022>', '<b 0x0>'],
      ['<c>', '<bogus>'],
    ].map(([from = '', to = '']) => AWG_CONFIG.replace(from, to)),
  ]) {
    const result = readConf(wg(), CONF.replace('[Interface]', '[Interface]\n' + fields));
    assert.ok('error' in result, fields);
    assert.match(result.error, /AmneziaWG/);
    assert.ok(!result.error.includes(KEY));
  }
  const wrongSection = readConf(wg(), CONF + 'H1 = 15');
  assert.ok('error' in wrongSection);
});
