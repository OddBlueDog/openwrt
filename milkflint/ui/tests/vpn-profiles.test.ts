// VPN profiles' model: named presets of a WireGuard tunnel's settings as
// milkflint sections, shared by every WireGuard tunnel; milkflint.vpn_profiles
// says which one each tunnel runs (active for wg_out, active_<tunnel> for the
// others), and a profile runs in one tunnel at most.
import { newAwg } from '../src/lib/api/amneziawg.ts';
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { blankTunnel, type ClientData, toChanges, type TunnelForm, withTunnel } from '../src/features/vpn-client/model.ts';
import {
  createChanges,
  deleteChanges,
  differs,
  formOf,
  macsOf,
  nameError,
  needsServer,
  newProfileId,
  nextProfileId,
  pointedId,
  pointerChanges,
  type Profile,
  profileSummary,
  profileToSection,
  renameChanges,
  runsIn,
  saveAsChanges,
  saveWithProfile,
  sectionToProfile,
  updateChanges,
  withProfile,
} from '../src/features/vpn-client/profiles.ts';
import { ipToInt } from '../src/lib/api/network.ts';
import type { Section } from '../src/lib/api/uci.ts';
import { section } from './uci-fixture.ts';

const KEY = `${'a'.repeat(42)}A=`;
const OTHER = `${'b'.repeat(42)}E=`;
const PSK = `${'c'.repeat(42)}I=`;
const BASE = { wanRates: { down: 500, up: 100 }, sqm: true } as const;

/** A WireGuard tunnel with every setting a profile keeps filled in. */
const full = (over: Partial<TunnelForm> = {}, name = 'wg_out', slot = 1): TunnelForm => ({
  ...blankTunnel('wireguard', name, slot, BASE),
  privateKey: KEY,
  addresses: ['10.64.12.7/32', 'fc00:bbbb::7/128'],
  mtu: '1380',
  publicKey: OTHER,
  presharedKey: PSK,
  endpointHost: 'fr.example.com',
  endpointPort: '51821',
  keepalive: '15',
  who: 'except',
  macs: ['aa:bb:cc:dd:ee:01', 'aa:bb:cc:dd:ee:02'],
  guests: ['guest'],
  killSwitch: false,
  useVpnDns: true,
  dns: ['10.64.0.1', 'fc00::1'],
  shaper: true,
  downMbit: '400',
  upMbit: '80',
  ...over,
});

const data = (over: Partial<ClientData> = {}): ClientData => ({
  installed: true,
  openvpn: false,
  tunnels: [],
  direct: [],
  peerSections: {},
  present: { network: [], firewall: [], sqm: [], milkflint: [], dhcp: [] },
  wanZone: 'wan',
  lanZone: 'lan',
  guestZones: [{ id: 'guest', label: 'Guest' }],
  devices: [],
  sqm: true,
  wanRates: { down: 500, up: 100 },
  lan: { ip: ipToInt('192.168.1.1') ?? 0, prefix: 24 },
  taken: [],
  profiles: [],
  actives: {},
  nftset: false,
  ...over,
});

/** The milkflint config with the pointer section as the router keeps it. */
const pointers = (options: Record<string, string>, more: Section[] = []): ClientData['present'] => ({
  network: [],
  firewall: [],
  sqm: [],
  milkflint: [...more, section('vpn_profiles', 'vpn_profiles', options)],
  dhcp: [],
});

const profile = (id: string, name: string, t: TunnelForm = full()): Profile => ({ id, name, form: formOf(t) });
const stored = (p: Profile): Section => section('vpn_profile', p.id, profileToSection(p.name, p.form));

test('a full form round-trips through its section, every list included', () => {
  const p = profile('vpnp_1', 'France');
  assert.deepEqual(sectionToProfile(stored(p), data()), p);
});

test('a profile holds a server and who uses it, but not a tunnel’s name, slot, label, switch or the sites that go direct', () => {
  const p = profile('vpnp_1', 'France', full({ label: 'Mine', enabled: false }, 'wg_out2', 2));
  assert.ok(!('name' in p.form) && !('slot' in p.form) && !('label' in p.form) && !('enabled' in p.form) && !('kind' in p.form));
  assert.ok(!('direct' in p.form));
  assert.ok(!('direct' in profileToSection('France', p.form)));
  assert.deepEqual(Object.keys(profileToSection('France', p.form)).sort(), [
    'addresses',
    'dns',
    'down_mbit',
    'endpoint_host',
    'endpoint_port',
    'guests',
    'keepalive',
    'kill_switch',
    'macs',
    'mtu',
    'name',
    'preshared_key',
    'private_key',
    'public_key',
    'shaper',
    'up_mbit',
    'use_vpn_dns',
    'who',
  ]);
  // an OpenVPN tunnel's settings aren't any of a profile's
  assert.ok(!('ovpnConfig' in p.form) && !('username' in p.form));
});

test('a section missing options takes the blank tunnel’s values; unknown guest networks are dropped', () => {
  const d = data();
  const got = sectionToProfile(section('vpn_profile', 'vpnp_3', { name: 'Bare', guests: ['guest', 'guest2'] }), d);
  assert.deepEqual(got, {
    id: 'vpnp_3',
    name: 'Bare',
    form: { ...formOf(blankTunnel('wireguard', 'wg_out', 1, d)), guests: ['guest'] },
  });
  assert.equal(sectionToProfile(section('vpn_profile', 'vpnp_4'), d).name, 'vpnp_4');
  // a MAC kept in capitals is read as the page keeps them; “who” it doesn't know is everyone
  const odd = sectionToProfile(
    section('vpn_profile', 'vpnp_5', { who: 'nobody', macs: ['AA:BB:CC:DD:EE:01'], kill_switch: 'off' }),
    d,
  );
  assert.equal(odd.form.who, 'all');
  assert.deepEqual(odd.form.macs, ['aa:bb:cc:dd:ee:01']);
  assert.equal(odd.form.killSwitch, false, 'an option that is there and is no “on” word is off');
  assert.equal(
    sectionToProfile(section('vpn_profile', 'vpnp_6'), d).form.killSwitch,
    true,
    'one that isn’t there is the blank tunnel’s',
  );
});

test('nameError: blank, too long, duplicate in other case, control character, own name on rename', () => {
  const others = [profile('vpnp_1', 'France')];
  assert.notEqual(nameError('  ', others), undefined);
  assert.notEqual(nameError('x'.repeat(33), others), undefined);
  assert.equal(nameError('x'.repeat(32), others), undefined);
  assert.notEqual(nameError('FRANCE', others), undefined);
  assert.notEqual(nameError('a\u0007b', others), undefined);
  assert.equal(nameError('USA', others), undefined);
  assert.equal(nameError('france', others, 'vpnp_1'), undefined);
});

test('nextProfileId fills gaps, and never uses an id a pointer names', () => {
  assert.equal(nextProfileId([]), 'vpnp_1');
  assert.equal(nextProfileId([profile('vpnp_1', 'a'), profile('vpnp_3', 'c')]), 'vpnp_2');
  assert.equal(nextProfileId([profile('vpnp_1', 'a'), profile('vpnp_2', 'b')]), 'vpnp_3');
  assert.equal(nextProfileId([], ['vpnp_1']), 'vpnp_2');
  assert.equal(nextProfileId([profile('vpnp_2', 'b')], ['vpnp_1']), 'vpnp_3');
  // a stale pointer of any tunnel: wg_out's “active” or another's “active_<tunnel>”
  const d = data({
    present: pointers({ active: 'vpnp_1', active_wg_out2: 'vpnp_2', active_ovpn_out: 'vpnp_3', other: 'vpnp_4' }),
  });
  assert.equal(newProfileId(d), 'vpnp_4', 'vpnp_4 is in an option that isn’t a pointer');
  assert.equal(newProfileId(data({ profiles: [profile('vpnp_4', 'x')], present: d.present })), 'vpnp_5');
  const first = saveAsChanges('A', full(), d)[0];
  assert.ok(first?.op === 'add');
  assert.equal(first.name, 'vpnp_4');
});

test('create, rename, update and delete touch only the profile section (and the pointer of the tunnel running it)', () => {
  const p = profile('vpnp_1', 'France');
  assert.deepEqual(createChanges(' USA ', formOf(full()), data({ profiles: [p] })), [
    { op: 'add', config: 'milkflint', type: 'vpn_profile', name: 'vpnp_2', values: profileToSection('USA', formOf(full())) },
  ]);
  assert.deepEqual(renameChanges(p, 'Paris'), [{ op: 'set', config: 'milkflint', section: 'vpnp_1', values: { name: 'Paris' } }]);
  assert.deepEqual(renameChanges(p, ' France '), []);
  assert.deepEqual(updateChanges(p, formOf(full())), []);
  assert.deepEqual(updateChanges(p, formOf(full({ mtu: '', who: 'all', macs: [] }))), [
    { op: 'set', config: 'milkflint', section: 'vpnp_1', values: { who: 'all' } },
    { op: 'unset', config: 'milkflint', section: 'vpnp_1', options: ['mtu', 'macs'] },
  ]);
  // a profile no tunnel runs: only its own section goes
  assert.deepEqual(deleteChanges(p, data({ tunnels: [full()] })), [{ op: 'delete', config: 'milkflint', section: 'vpnp_1' }]);
});

test('which profile a tunnel runs: the pointer’s id, active for wg_out and active_<tunnel> for the others', () => {
  const d = data({
    tunnels: [full({}, 'wg_out', 1), full({}, 'wg_out2', 2), full({}, 'wg_out3', 3)],
    present: pointers({ active: 'vpnp_1', active_wg_out2: 'vpnp_2', active_wg_out9: 'vpnp_3' }),
  });
  assert.equal(pointedId(d, 'wg_out'), 'vpnp_1');
  assert.equal(pointedId(d, 'wg_out2'), 'vpnp_2');
  assert.equal(pointedId(d, 'wg_out3'), undefined);
  assert.equal(pointedId(data(), 'wg_out'), undefined);
  assert.equal(runsIn(profile('vpnp_1', 'a'), d), 'wg_out');
  assert.equal(runsIn(profile('vpnp_2', 'b'), d), 'wg_out2');
  // none runs it: not pointed at, or pointed at by a tunnel that isn't there
  assert.equal(runsIn(profile('vpnp_3', 'c'), d), undefined);
  assert.equal(runsIn(profile('vpnp_9', 'z'), d), undefined);
  assert.equal(runsIn(profile('vpnp_1', 'a'), data({ tunnels: [full({}, 'wg_out2', 2)], present: d.present })), undefined);
});

test('deleting a profile a tunnel runs unsets that tunnel’s pointer, and only that', () => {
  const d = data({
    tunnels: [full({}, 'wg_out', 1), full({}, 'wg_out2', 2)],
    present: pointers({ active: 'vpnp_1', active_wg_out2: 'vpnp_2' }),
  });
  assert.deepEqual(deleteChanges(profile('vpnp_1', 'a'), d), [
    { op: 'delete', config: 'milkflint', section: 'vpnp_1' },
    { op: 'unset', config: 'milkflint', section: 'vpn_profiles', options: ['active'] },
  ]);
  assert.deepEqual(deleteChanges(profile('vpnp_2', 'b'), d), [
    { op: 'delete', config: 'milkflint', section: 'vpnp_2' },
    { op: 'unset', config: 'milkflint', section: 'vpn_profiles', options: ['active_wg_out2'] },
  ]);
  assert.deepEqual(deleteChanges(profile('vpnp_3', 'c'), d), [{ op: 'delete', config: 'milkflint', section: 'vpnp_3' }]);
});

test('a pointer is set when there is none yet, set again when it names another, and left when it already names the profile', () => {
  assert.deepEqual(pointerChanges('vpnp_1', 'wg_out', data()), [
    { op: 'add', config: 'milkflint', type: 'vpn_profiles', name: 'vpn_profiles', values: { active: 'vpnp_1' } },
  ]);
  assert.deepEqual(pointerChanges('vpnp_2', 'wg_out2', data()), [
    { op: 'add', config: 'milkflint', type: 'vpn_profiles', name: 'vpn_profiles', values: { active_wg_out2: 'vpnp_2' } },
  ]);
  const d = data({ present: pointers({ active: 'vpnp_1' }) });
  assert.deepEqual(pointerChanges('vpnp_2', 'wg_out2', d), [
    { op: 'set', config: 'milkflint', section: 'vpn_profiles', values: { active_wg_out2: 'vpnp_2' } },
  ]);
  assert.deepEqual(pointerChanges('vpnp_3', 'wg_out', d), [
    { op: 'set', config: 'milkflint', section: 'vpn_profiles', values: { active: 'vpnp_3' } },
  ]);
  assert.deepEqual(pointerChanges('vpnp_1', 'wg_out', d), []);
});

test('saving a tunnel with a profile sets that tunnel’s pointer and updates the profile; without one it is toChanges', () => {
  const d = data({ profiles: [profile('vpnp_1', 'France')] });
  const p = profile('vpnp_1', 'France');
  const t = full({ endpointHost: 'de.example.com', enabled: false }, 'wg_out2', 2);
  assert.deepEqual(saveWithProfile(t, d, undefined), toChanges(withTunnel(d.tunnels, t), d.direct, d));
  const got = saveWithProfile(t, d, p);
  assert.deepEqual(got.slice(0, -2), toChanges([t], [], d));
  assert.deepEqual(got.slice(-2), [
    { op: 'add', config: 'milkflint', type: 'vpn_profiles', name: 'vpn_profiles', values: { active_wg_out2: 'vpnp_1' } },
    { op: 'set', config: 'milkflint', section: 'vpnp_1', values: { endpoint_host: 'de.example.com' } },
  ]);
  // the tunnel's own sections are in the save: it adds the interface and its peer
  assert.ok(got.some((c) => c.op === 'add' && c.config === 'network' && c.name === 'wg_out2'));
});

test('saving a tunnel that already runs its profile only keeps the profile in step; another tunnel’s pointer stays', () => {
  const p = profile('vpnp_1', 'France');
  const d = data({
    tunnels: [full({}, 'wg_out', 1), full({}, 'wg_out2', 2)],
    present: pointers({ active: 'vpnp_1', active_wg_out2: 'vpnp_2' }),
    profiles: [p, profile('vpnp_2', 'USA', full({ endpointHost: 'us.example.com' }))],
  });
  const same = saveWithProfile(full({}, 'wg_out', 1), d, p);
  assert.ok(!same.some((c) => c.config === 'milkflint' && 'section' in c && c.section === 'vpn_profiles'));
  assert.ok(!same.some((c) => c.config === 'milkflint' && 'section' in c && c.section === 'vpnp_1'));
  // a new server on wg_out: its profile follows; wg_out2's profile and pointer aren't touched
  const moved = saveWithProfile(full({ endpointHost: 'it.example.com' }, 'wg_out', 1), d, p);
  assert.ok(moved.some((c) => c.op === 'set' && c.section === 'vpnp_1' && c.values['endpoint_host'] === 'it.example.com'));
  assert.ok(!moved.some((c) => 'section' in c && (c.section === 'vpnp_2' || c.section === 'vpn_profiles')));
  // switching wg_out2 to France: its pointer moves
  const switched = saveWithProfile(full({}, 'wg_out2', 2), d, p);
  assert.ok(switched.some((c) => c.op === 'set' && c.section === 'vpn_profiles' && c.values['active_wg_out2'] === 'vpnp_1'));
});

test('a tunnel switched to a profile takes its settings and keeps its own name, slot, label and switch', () => {
  const p = profile('vpnp_1', 'France');
  const t = { ...blankTunnel('wireguard', 'wg_out3', 3, BASE), label: 'Mine', enabled: false };
  const got = withProfile(t, p);
  assert.deepEqual([got.name, got.slot, got.label, got.enabled, got.kind], ['wg_out3', 3, 'Mine', false, 'wireguard']);
  assert.deepEqual(formOf(got), p.form);
});

test('differs: false for the same settings, true after one field changes; the switch and the label don’t count', () => {
  const p = profile('vpnp_1', 'France');
  const d = data();
  assert.equal(differs(p, full({ enabled: false, label: 'Other' }, 'wg_out2', 2), d), false);
  assert.equal(
    differs(p, full({ macs: ['aa:bb:cc:dd:ee:02', 'aa:bb:cc:dd:ee:01'], addresses: [' 10.64.12.7/32', 'fc00:bbbb::7/128'] }), d),
    false,
  );
  assert.equal(differs(p, full({ keepalive: '25' }), d), true);
  assert.equal(differs(p, full({ dns: ['10.64.0.1'] }), d), true);
  assert.equal(differs(p, full({ endpointHost: 'de.example.com' }), d), true);
  assert.equal(differs(p, full({ killSwitch: true }), d), true);
});

// what loadClient builds from the config a save wrote: a list the “who” doesn't use is empty, a queue that
// wasn't written reads back off with the blank rates
const readback = (t: TunnelForm, d: ClientData): TunnelForm => {
  const blank = blankTunnel(t.kind, t.name, t.slot, d);
  const queue = t.shaper && d.sqm;
  return {
    ...t,
    macs: t.who === 'only' || t.who === 'except' ? t.macs : [],
    shaper: queue,
    downMbit: queue ? String(Number(t.downMbit)) : blank.downMbit,
    upMbit: queue ? String(Number(t.upMbit)) : blank.upMbit,
  };
};

test('differs: false right after the page’s own save, whatever the form held that the save doesn’t keep', () => {
  const d = data();
  const tunnels = [
    full({ who: 'all', macs: ['aa:bb:cc:dd:ee:01'] }),
    full({ who: 'none', macs: ['aa:bb:cc:dd:ee:01'] }),
    full({ shaper: false, downMbit: '12abc', upMbit: '' }),
    full({ shaper: true, downMbit: '100.0', upMbit: '0080' }),
  ];
  for (const t of tunnels) {
    // the profile holds the form as saved; the page reads back the live config
    assert.equal(differs(profile('vpnp_1', 'France', t), readback(t, d), d), false);
    assert.equal(differs(profile('vpnp_1', 'France', readback(t, d)), t, d), false);
  }
  // without Smart Queue installed the queue can't be there
  const bare = data({ sqm: false, wanRates: undefined });
  assert.equal(differs(profile('vpnp_1', 'France', full({ shaper: true })), readback(full({ shaper: true }), bare), bare), false);
  // numbers compare as numbers, and a real difference still shows
  assert.equal(differs(profile('vpnp_1', 'France'), full({ downMbit: '400.0' }), d), false);
  assert.equal(differs(profile('vpnp_1', 'France'), full({ downMbit: '300' }), d), true);
  assert.equal(differs(profile('vpnp_1', 'France'), full({ macs: ['aa:bb:cc:dd:ee:01'] }), d), true);
  assert.deepEqual(macsOf(full({ who: 'all' })), []);
  assert.deepEqual(macsOf(full({ who: 'only', macs: ['AA:BB:CC:DD:EE:01'] })), ['aa:bb:cc:dd:ee:01']);
});

test('profileSummary: server, who and kill switch; “Needs a server” only when it has none', () => {
  const d = data();
  assert.equal(
    profileSummary(profile('vpnp_1', 'France'), d),
    'fr.example.com:51821 · Every home device but 2 devices and Guest · Kill switch off',
  );
  assert.equal(
    profileSummary({ id: 'vpnp_2', name: 'Blank', form: formOf(blankTunnel('wireguard', 'wg_out', 1, d)) }, d),
    'Needs a server',
  );
  // a server, but nobody picked to use it: its summary says so
  assert.equal(
    profileSummary(profile('vpnp_3', 'Nobody', full({ who: 'none', guests: [] })), d),
    'fr.example.com:51821 · No one · Kill switch off',
  );
  assert.equal(
    profileSummary(profile('vpnp_4', 'Safe', full({ killSwitch: true, who: 'all', guests: [] })), d)
      .split(' · ')
      .at(-1),
    'Kill switch on',
  );
  // each of its three pieces is needed
  for (const over of [{ privateKey: '' }, { publicKey: '' }, { endpointHost: '  ' }])
    assert.ok(needsServer(profile('vpnp_5', 'x', full(over))), JSON.stringify(over));
  assert.ok(!needsServer(profile('vpnp_5', 'x')));
});

test('saveAsChanges: a new profile holding the tunnel, made the one it runs, in its own pointer', () => {
  const taken = profile('vpnp_1', 'USA');
  const d = data({ profiles: [taken] });
  const t = full({ endpointHost: 'de.example.com' });
  assert.deepEqual(saveAsChanges(' Germany ', t, d), [
    ...createChanges('Germany', formOf(t), d),
    { op: 'add', config: 'milkflint', type: 'vpn_profiles', name: 'vpn_profiles', values: { active: 'vpnp_2' } },
  ]);
  // a second tunnel's own option, beside the first's
  const stale = data({ profiles: [taken], present: pointers({ active: 'vpnp_1', active_wg_out3: 'vpnp_2' }) });
  const second = saveAsChanges('Germany', full({}, 'wg_out2', 2), stale);
  assert.deepEqual(second.at(-1), {
    op: 'set',
    config: 'milkflint',
    section: 'vpn_profiles',
    values: { active_wg_out2: 'vpnp_3' },
  });
  assert.equal(second[0]?.op === 'add' && second[0].name, 'vpnp_3', 'not vpnp_2, which a pointer names though no profile has it');
});
test('a saved AmneziaWG profile round-trips and switching profiles also switches the protocol', () => {
  const tunnel = full({ awg: newAwg() });
  const profileA = profile('vpnp_1', 'Home', tunnel);
  const profileB = profile('vpnp_2', 'Work');
  const reread = sectionToProfile(stored(profileA), data());
  assert.deepEqual(reread, profileA);
  assert.equal(differs(profileA, full(), data()), true);
  assert.equal(withProfile(tunnel, profileB).awg, undefined);
  assert.deepEqual(withProfile(full(), reread).awg, tunnel.awg);
  assert.ok(
    updateChanges(profileA, profileB.form).some(
      (c) => c.op === 'unset' && c.options.includes('awg_h1') && c.options.includes('proto'),
    ),
  );
});
