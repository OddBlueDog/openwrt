// Extra passwords by subnet: which Wi-Fi names and subnets take them, what
// saving writes (wifi-vlan and wifi-station sections that list their access
// points, WPA2 on the name), what LuCI or a hand made that stays, the checks
// on a password, what saving does to devices, and removing a subnet.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { type Change, list, type Section } from '../src/lib/api/uci.ts';
import { apInterfaces, type RadioStatus } from '../src/lib/api/wireless.ts';
import { formErrors } from '../src/lib/form/errors.ts';
import {
  bandsWithout,
  type ExtraPassword,
  passwordChanges,
  passwordErrors,
  namesLeadingTo,
  passwordsOf,
  passwordsSchema,
  passwordWarnings,
  type PpskData,
  subnetPasswordRemoval,
  subnetsOf,
  vlanIsolation,
  type WifiName,
  wifiNames,
} from '../src/features/ppsk/model.ts';
import { applied, presentOf, section } from './uci-fixture.ts';

const BOTH = ['default_radio0', 'default_radio1'];

/** MilkFlint's Wi-Fi on both bands under one name, a guest network's too, and `extra`. */
function wireless(extra: Section[] = [], ap: Record<string, string> = {}): Section[] {
  return [
    section('wifi-device', 'radio0', { band: '2g' }),
    section('wifi-device', 'radio1', { band: '5g' }),
    ...BOTH.map((id, i) =>
      section('wifi-iface', id, {
        device: `radio${String(i)}`,
        mode: 'ap',
        network: ['lan'],
        ssid: 'Home',
        encryption: 'sae-mixed',
        key: 'main password',
        ...ap,
      }),
    ),
    section('wifi-iface', 'guest_radio0', {
      device: 'radio0',
      mode: 'ap',
      network: ['guest'],
      ssid: 'Visitors',
      key: 'guest password',
    }),
    ...extra,
  ];
}

const network = [section('interface', 'lan'), section('interface', 'net1'), section('interface', 'net2')];
const subnets = subnetsOf(network, [section('vlan_network', 'net1', { label: 'Cameras' })]);

function home(sections: Section[]): WifiName {
  const name = wifiNames(sections).find((n) => n.ssid === 'Home');
  assert.ok(name);
  return name;
}

const entry = (net: string, key: string, at = ''): ExtraPassword => ({ section: at, net, key });

/** Set an option on a section that's there. */
function change(sections: readonly Section[], name: string, option: string, value: string): void {
  const s = get(sections, name);
  assert.ok(s);
  s[option] = value;
}

/** `sections` after saving `passwords` on Home. */
function save(sections: Section[], passwords: ExtraPassword[]): { sections: Section[]; changes: Change[] } {
  const changes = passwordChanges(sections, home(sections), passwords);
  return { changes, sections: applied({ wireless: sections }, changes)['wireless'] ?? [] };
}

const get = (sections: readonly Section[], name: string): Section | undefined => sections.find((s) => s['.name'] === name);

test('the main names are the ones offered, both bands together; subnets by their labels', () => {
  assert.deepEqual(wifiNames(wireless()), [{ ssid: 'Home', ifaces: BOTH, hidden: false }]);
  assert.deepEqual(
    wifiNames(wireless([], { hidden: '1' })).map((n) => n.hidden),
    [true],
  );
  assert.deepEqual(
    subnets.map((s) => s.id),
    ['net1', 'net2'],
  );
  assert.equal(subnets[0]?.label, 'Cameras');
  // one made in LuCI on a network of its own: its password doesn't join the main network
  const lab = section('wifi-iface', 'lab', { device: 'radio0', mode: 'ap', network: ['lab'], ssid: 'Lab', key: 'lab password' });
  assert.deepEqual(
    wifiNames(wireless([lab])).map((n) => n.ssid),
    ['Home'],
  );
});

test('a first password: a wifi-vlan and a wifi-station on both bands, and WPA2 on the name', () => {
  const { sections } = save(wireless(), [entry('net1', 'camera password')]);
  assert.deepEqual(
    get(sections, 'ppsk_net1_1'),
    section('wifi-vlan', 'ppsk_net1_1', { iface: BOTH, name: 'net1', vid: '1', network: ['net1'] }),
  );
  assert.deepEqual(
    get(sections, 'ppsk_net1_2'),
    section('wifi-station', 'ppsk_net1_2', { iface: BOTH, vid: '1', key: 'camera password' }),
  );
  for (const id of BOTH) {
    assert.equal(get(sections, id)?.['encryption'], 'psk2+ccmp');
    assert.equal(get(sections, id)?.['ieee80211w'], '1');
    assert.equal(get(sections, id)?.['key'], 'main password');
    assert.equal(get(sections, id)?.['ppsk'], undefined);
  }
  assert.equal(get(sections, 'guest_radio0')?.['encryption'], undefined);
  assert.deepEqual(passwordsOf(sections, home(sections)), [entry('net1', 'camera password', 'ppsk_net1_2')]);
  // nothing left to write
  assert.deepEqual(passwordChanges(sections, home(sections), passwordsOf(sections, home(sections))), []);
});

test('WPA2 already set, its cipher and its frame protection stay', () => {
  for (const encryption of ['psk2', 'psk2+ccmp']) {
    const { sections } = save(wireless([], { encryption, ieee80211w: '2' }), [entry('net1', 'camera password')]);
    assert.equal(get(sections, 'default_radio0')?.['encryption'], encryption);
    assert.equal(get(sections, 'default_radio0')?.['ieee80211w'], '2');
  }
  const mixed = save(wireless([], { encryption: 'psk2+tkip+ccmp' }), [entry('net1', 'camera password')]);
  assert.equal(get(mixed.sections, 'default_radio0')?.['encryption'], 'psk2+ccmp');
});

test('frame protection turned off for an old device stays off on a WPA2 name', () => {
  const { sections, changes } = save(wireless([], { encryption: 'psk2', ieee80211w: '0' }), [entry('net1', 'camera password')]);
  assert.equal(get(sections, 'default_radio0')?.['ieee80211w'], '0');
  assert.equal(
    changes.some((c) => c.op !== 'add'),
    false,
  );
});

test('two passwords for a subnet share its wifi-vlan; each subnet has a VLAN ID of its own', () => {
  const { sections } = save(wireless(), [
    entry('net2', 'work password'),
    entry('net1', 'camera password'),
    entry('net1', 'other camera'),
  ]);
  const vlans = sections.filter((s) => s['.type'] === 'wifi-vlan');
  assert.deepEqual(
    vlans.map((v) => [v['network'], v['vid']]),
    [
      [['net2'], '2'],
      [['net1'], '1'],
    ],
  );
  assert.equal(sections.filter((s) => s['.type'] === 'wifi-station').length, 3);
});

test('a VLAN ID one made elsewhere has isn’t taken again', () => {
  const theirs = section('wifi-vlan', 'mine', { iface: ['guest_radio0'], name: 'x', vid: '1', network: ['guest'] });
  const { sections } = save(wireless([theirs]), [entry('net1', 'camera password')]);
  assert.equal(sections.find((s) => s['.type'] === 'wifi-vlan' && s['.name'] !== 'mine')?.['vid'], '2');
  assert.deepEqual(get(sections, 'mine'), theirs);
  // nor one a station names with no wifi-vlan behind it: it would start leading to the subnet
  const stray = section('wifi-station', 'stray', { iface: BOTH, vid: '1', key: 'stray password' });
  const beside = save(wireless([stray]), [entry('net1', 'camera password')]).sections;
  assert.equal(beside.find((s) => s['.type'] === 'wifi-vlan')?.['vid'], '2');
});

test('a wifi-vlan made elsewhere with no VLAN ID isn’t used: its passwords would lead to the main network', () => {
  const half = section('wifi-vlan', 'half', { iface: BOTH, name: 'cam', network: ['net1'] });
  const { sections } = save(wireless([half]), [entry('net1', 'camera password')]);
  assert.deepEqual(get(sections, 'half'), half);
  assert.equal(sections.find((s) => s['key'] === 'camera password')?.['vid'], '1');
  assert.deepEqual(
    passwordsOf(sections, home(sections)).map((p) => p.net),
    ['net1'],
  );
});

test('a subnet that keeps its Wi-Fi devices apart keeps those on extra passwords from them too', () => {
  const own = (isolate: string): Section =>
    section('wifi-iface', 'net1_radio0', {
      device: 'radio0',
      mode: 'ap',
      network: ['net1'],
      ssid: 'Cams',
      bridge_isolate: isolate,
    });
  const passwords = [entry('net1', 'camera password'), entry('net2', 'work password')];
  const vlan = (sections: Section[], net: string): Section | undefined => get(sections, `ppsk_${net}_1`);

  const apart = save(wireless([own('1')]), passwords).sections;
  assert.equal(vlan(apart, 'net1')?.['bridge_isolate'], '1');
  assert.equal(vlan(apart, 'net2')?.['bridge_isolate'], undefined);
  assert.equal(vlan(save(wireless([own('0')]), passwords).sections, 'net1')?.['bridge_isolate'], undefined);

  // the switch turned later: only this subnet's
  assert.deepEqual(presentOf(vlanIsolation(apart, 'net1', true)), {
    wireless: [section('wifi-vlan', 'ppsk_net1_1', { bridge_isolate: '1' })],
  });
  assert.deepEqual(
    vlanIsolation(apart, 'net1', false).map((w) => w.values),
    [{ bridge_isolate: undefined }],
  );
});

test('changing, moving and removing: only what changed, and a wifi-vlan goes with its last password', () => {
  const first = save(wireless(), [entry('net1', 'camera password'), entry('net2', 'work password')]).sections;
  const [camera, work] = passwordsOf(first, home(first));
  assert.ok(camera && work);

  const changed = save(first, [{ ...camera, key: 'new camera word' }, work]);
  assert.deepEqual(changed.changes, [
    { op: 'set', config: 'wireless', section: camera.section, values: { key: 'new camera word' } },
  ]);

  const moved = save(first, [{ ...camera, net: 'net2' }, work]);
  assert.equal(get(moved.sections, camera.section)?.['vid'], '2');
  assert.equal(moved.sections.filter((s) => s['.type'] === 'wifi-vlan').length, 1);

  const none = save(first, []);
  assert.deepEqual(
    none.sections.filter((s) => s['.type'] === 'wifi-vlan' || s['.type'] === 'wifi-station'),
    [],
  );
  // the name stays on WPA2: turning it back is Networks & radios'
  assert.equal(get(none.sections, 'default_radio0')?.['encryption'], 'psk2+ccmp');
});

test('a band renamed to match gets the passwords on the next save', () => {
  const one = wireless();
  change(one, 'default_radio1', 'ssid', 'Home-5G');
  const saved = save(one, [entry('net1', 'camera password')]).sections;
  assert.deepEqual(get(saved, 'ppsk_net1_2')?.['iface'], ['default_radio0']);
  assert.equal(bandsWithout(saved, home(saved)), undefined);
  change(saved, 'default_radio1', 'ssid', 'Home');
  // the card and the sheet say so, as saving is what's missing
  assert.equal(bandsWithout(saved, home(saved)), '5 GHz');
  assert.match(passwordWarnings(saved, home(saved), passwordsOf(saved, home(saved))).join(' '), /don’t work on 5 GHz yet/);
  const both = save(saved, passwordsOf(saved, home(saved))).sections;
  assert.equal(bandsWithout(both, home(both)), undefined);
  assert.deepEqual(get(both, 'ppsk_net1_2')?.['iface'], BOTH);
  assert.deepEqual(get(both, 'ppsk_net1_1')?.['iface'], BOTH);
});

test('a name split in two: what’s changed or removed on one stays as it was on the other', () => {
  const two = save(wireless(), [entry('net1', 'camera password')]).sections;
  change(two, 'default_radio1', 'ssid', 'Home-5G');
  const [camera] = passwordsOf(two, home(two));
  assert.ok(camera);
  assert.deepEqual(save(two, [camera]).changes, []);

  const removed = save(two, []).sections;
  assert.deepEqual(get(removed, camera.section)?.['iface'], ['default_radio1']);
  assert.deepEqual(get(removed, 'ppsk_net1_1')?.['iface'], ['default_radio1']);

  const edits: [ExtraPassword, string][] = [
    [{ ...camera, key: 'new camera word' }, 'net1'],
    [{ ...camera, net: 'net2' }, 'net2'],
  ];
  for (const [edit, net] of edits) {
    const { sections } = save(two, [edit]);
    assert.deepEqual(
      passwordsOf(sections, home(sections)).map((p) => [p.net, p.key]),
      [[net, edit.key]],
    );
    assert.deepEqual(passwordsOf(sections, { ifaces: ['default_radio1'] }), [camera]);
  }
});

test('stations made elsewhere are left alone: a device’s own, one with no VLAN, one for another network', () => {
  const theirs = [
    section('wifi-vlan', 'their_vlan', { iface: BOTH, name: 'iot', vid: '9', network: ['iot'] }),
    section('wifi-vlan', 'their_net1', { iface: BOTH, name: 'cam', vid: '7', network: ['net1'] }),
    section('wifi-station', 'per_device', { iface: BOTH, vid: '7', key: 'device password', mac: ['AA:BB:CC:DD:EE:FF'] }),
    section('wifi-station', 'main_one', { iface: BOTH, key: 'second main' }),
    section('wifi-station', 'iot_one', { iface: BOTH, vid: '9', key: 'iot password' }),
  ];
  const before = wireless(theirs);
  assert.deepEqual(passwordsOf(before, home(before)), []);
  const { sections } = save(before, [entry('net1', 'camera password')]);
  for (const s of theirs.filter((t) => t['.type'] === 'wifi-station')) assert.deepEqual(get(sections, s['.name']), s);
  // the subnet's wifi-vlan made elsewhere is the one used, and stays when the last password goes
  assert.equal(sections.find((s) => s['.type'] === 'wifi-station' && s['key'] === 'camera password')?.['vid'], '7');
  const none = save(sections, []).sections;
  assert.equal(get(none, 'their_net1')?.['vid'], '7');
});

test('a station with no access point list is on every one', () => {
  const sections = wireless([
    section('wifi-vlan', 'v', { name: 'net1', vid: '1', network: ['net1'] }),
    section('wifi-station', 's', { vid: '1', key: 'camera password' }),
  ]);
  assert.deepEqual(passwordsOf(sections, home(sections)), [entry('net1', 'camera password', 's')]);
});

test('passwords: their length, their characters, one of a kind, and a subnet that exists', () => {
  const taken = wireless([section('wifi-station', 'main_one', { iface: BOTH, key: 'second main' })]);
  const data = { wireless: taken, subnets };
  const errors = (...list: ExtraPassword[]): string[] =>
    passwordErrors(data, home(taken), list).map((e) => `${String(e.index)} ${e.field}`);
  assert.deepEqual(errors(entry('net1', 'fine password'), entry('net2', 'another one')), []);
  assert.equal(errors(entry('net1', 'short')).length, 1);
  assert.equal(errors(entry('net1', 'x'.repeat(64))).length, 1);
  // a raw key
  assert.deepEqual(errors(entry('net1', '0123456789abcdef'.repeat(4))), []);
  assert.equal(errors(entry('net1', 'pässword long')).length, 1);
  assert.equal(errors(entry('net1', 'two\nlines of it')).length, 1);
  assert.equal(errors(entry('net1', 'main password')).length, 1);
  assert.equal(errors(entry('net1', 'second main')).length, 1);
  assert.deepEqual(errors(entry('net1', 'same password'), entry('net2', 'same password')), ['0 key', '1 key']);
  // the guest network's own password is its own
  assert.deepEqual(errors(entry('net1', 'guest password')), []);
  assert.deepEqual(errors(entry('net1', 'another one'), entry('net8', 'fine password')), ['1 net']);
});

test('with WED on, passwords can be removed but not saved', () => {
  const sections = wireless();
  const data: PpskData = { wireless: sections, names: wifiNames(sections), subnets, wed: true };
  const schema = passwordsSchema(data, home(sections));
  assert.notEqual(formErrors(schema, { passwords: [entry('net1', 'camera password')] })['passwords'], undefined);
  assert.deepEqual(formErrors(schema, { passwords: [] }), {});
  // one of two removed, the other as saved
  const saved = save(sections, [entry('net1', 'camera password'), entry('net2', 'work password')]).sections;
  const [kept] = passwordsOf(saved, home(saved));
  assert.ok(kept);
  const on = passwordsSchema({ ...data, wireless: saved }, home(saved));
  assert.deepEqual(formErrors(on, { passwords: [kept] }), {});
});

test('a name that can’t take passwords says why', () => {
  const unusable: [Record<string, string>, RegExp][] = [
    [{ encryption: 'none' }, /password of its own first/],
    [{ encryption: 'wpa2' }, /password of its own first/],
    [{ key: 'short' }, /password of its own first/],
    // hostapd forgets a raw key when it reads the passwords again
    [{ encryption: 'psk2', key: '0123456789abcdef'.repeat(4) }, /64-digit/],
    // its VLAN's interface, guest-house-net1, would be too long a name
    [{ ifname: 'guest-house' }, /guest-house/],
  ];
  for (const [ap, why] of unusable) {
    const sections = wireless([], ap);
    const data: PpskData = { wireless: sections, names: wifiNames(sections), subnets, wed: false };
    const errors = formErrors(passwordsSchema(data, home(sections)), { passwords: [entry('net1', 'camera password')] });
    assert.match(errors['passwords'] ?? '', why, JSON.stringify(ap));
  }
  const fits = wireless([], { ifname: 'phy0-ap0' });
  const data: PpskData = { wireless: fits, names: wifiNames(fits), subnets, wed: false };
  assert.deepEqual(formErrors(passwordsSchema(data, home(fits)), { passwords: [entry('net1', 'camera password')] }), {});
});

test('what saving says: WPA3 goes, bands restart, devices move or drop', () => {
  const before = wireless();
  const first = passwordWarnings(before, home(before), [entry('net1', 'camera password')]);
  assert.equal(first.length, 2);
  assert.match(first[0] ?? '', /will use WPA2\./);
  assert.match(first[1] ?? '', /2\.4 GHz and 5 GHz/);
  assert.deepEqual(passwordWarnings(before, home(before), []), []);

  const saved = save(before, [entry('net1', 'camera password'), entry('net2', 'work password')]).sections;
  const [camera, work] = passwordsOf(saved, home(saved));
  assert.ok(camera && work);
  const warn = (list: ExtraPassword[]): string => passwordWarnings(saved, home(saved), list).join(' ');
  assert.equal(warn([camera, work]), '');
  assert.match(warn([{ ...camera, key: 'new camera word' }, work]), /disconnected\./);
  assert.match(warn([camera, work, entry('net1', 'third password')]), /^$/);
  // both subnets still have a password: no restart, the moved devices reconnect
  const moved = warn([{ ...camera, net: 'net2' }, work, entry('net1', 'third password')]);
  assert.match(moved, /reconnect/);
  assert.doesNotMatch(moved, /restarts/);
  // a subnet's last password goes: its VLAN goes, and the bands restart
  assert.match(warn([work]), /restarts/);
  assert.doesNotMatch(warn([work]), /WPA3/);
  // the last one goes: WPA3 doesn't come back by itself
  assert.match(warn([]), /Home stays on WPA2\. .*WPA3/);
  // a band that's off has nobody to drop
  const off = wireless([], { disabled: '1' });
  assert.doesNotMatch(passwordWarnings(off, home(off), [entry('net1', 'camera password')]).join(' '), /restarts/);
});

test('removing a subnet removes its passwords, and nobody else’s', () => {
  const saved = save(wireless(), [entry('net1', 'camera password'), entry('net2', 'work password')]).sections;
  const after = applied({ wireless: saved }, subnetPasswordRemoval(saved, 'net1'))['wireless'] ?? [];
  assert.deepEqual(
    passwordsOf(after, home(after)).map((p) => p.net),
    ['net2'],
  );
  assert.equal(after.filter((s) => s['.type'] === 'wifi-vlan').length, 1);
  assert.equal(after.filter((s) => s['.type'] === 'wifi-station').length, 1);
  assert.deepEqual(subnetPasswordRemoval(after, 'net1'), []);
  // one made by hand on two networks: its passwords lead to the first, and mustn't start leading to the other
  const shared = wireless([
    section('wifi-vlan', 'v', { iface: BOTH, name: 'x', vid: '3', network: ['net1', 'lan'] }),
    section('wifi-station', 's', { iface: BOTH, vid: '3', key: 'camera password' }),
  ]);
  const left = applied({ wireless: shared }, subnetPasswordRemoval(shared, 'net1'))['wireless'] ?? [];
  assert.deepEqual([get(left, 'v'), get(left, 's')], [undefined, undefined]);
  const second = wireless([section('wifi-vlan', 'v', { iface: BOTH, name: 'x', vid: '3', network: ['net2', 'net1'] })]);
  assert.deepEqual(subnetPasswordRemoval(second, 'net1'), [
    { op: 'set', config: 'wireless', section: 'v', values: { network: ['net2'] } },
  ]);
});

test('netifd’s answer: each access point with its VLAN interfaces and their networks', () => {
  const status: Record<string, RadioStatus> = {
    radio0: {
      up: true,
      interfaces: [
        {
          ifname: 'phy0-ap0',
          config: { mode: 'ap', ssid: 'Home', network: ['lan'] },
          vlans: [{ ifname: 'phy0-ap0-net1', config: { network: ['net1'] } }, { config: { network: ['net2'] } }],
        },
        { ifname: 'phy0-sta0', config: { mode: 'sta' } },
        { ifname: 'phy0-ap1', config: { mode: 'ap', disabled: true } },
      ],
    },
    radio1: { up: false, disabled: true, interfaces: [{ ifname: 'phy1-ap0', config: { mode: 'ap' } }] },
  };
  assert.deepEqual(apInterfaces(status), [
    {
      radio: 'radio0',
      ifname: 'phy0-ap0',
      ssid: 'Home',
      networks: ['lan'],
      vlans: [{ ifname: 'phy0-ap0-net1', network: 'net1' }],
    },
  ]);
});

test('a subnet is joined by the names with a password leading to it', () => {
  const saved = save(wireless(), [entry('net2', 'work password')]).sections;
  assert.deepEqual(namesLeadingTo(saved, 'net2'), ['Home']);
  assert.deepEqual(namesLeadingTo(saved, 'net1'), []);
});

test('the same VLAN ID on another access point does not extend this subnet to it', () => {
  const guest = section('wifi-vlan', 'visitors', { iface: ['guest_radio0'], name: 'visitors', vid: '7', network: ['guest'] });
  const other = section('wifi-station', 'visitor', { iface: ['guest_radio0'], vid: '7', key: 'visitor password' });
  const camera = section('wifi-vlan', 'ppsk_net1_1', { iface: BOTH, name: 'net1', vid: '7', network: ['net1'] });
  const { sections } = save(wireless([guest, other, camera]), [entry('net1', 'camera password')]);
  assert.deepEqual(get(sections, 'ppsk_net1_1'), camera);
  const removed = save(sections, []).sections;
  assert.equal(get(removed, 'ppsk_net1_1'), undefined);
  assert.deepEqual(get(removed, 'visitors'), guest);
  assert.deepEqual(get(removed, 'visitor'), other);
});

test('a subnet VLAN cannot be extended onto a band where its ID already means another network', () => {
  const remote = section('wifi-vlan', 'existing', { iface: ['guest_radio0'], name: 'other', vid: '7', network: ['net1'] });
  const local = section('wifi-vlan', 'existing2', { iface: BOTH, name: 'other2', vid: '7', network: ['net2'] });
  const { sections } = save(wireless([remote, local]), [entry('net1', 'camera password')]);
  assert.deepEqual(get(sections, 'existing'), remote);
  assert.deepEqual(get(sections, 'existing2'), local);
  assert.equal(passwordsOf(sections, home(sections))[0]?.net, 'net1');
  assert.deepEqual(save(sections, passwordsOf(sections, home(sections))).changes, []);
});

test('one hand-written password on two VLANs is left alone and shrinks only on the removed subnet', () => {
  const camera = section('wifi-vlan', 'cams', { iface: BOTH, name: 'net1', vid: '7', network: ['net1'] });
  const guest = section('wifi-vlan', 'visitors', { iface: ['guest_radio0'], name: 'visitors', vid: '7', network: ['guest'] });
  const shared = section('wifi-station', 'shared', { vid: '7', key: 'shared password' });
  for (const order of [
    [camera, guest],
    [guest, camera],
  ]) {
    const before = wireless([...order, shared]);
    assert.deepEqual(passwordsOf(before, home(before)), []);
    assert.deepEqual(save(before, []).changes, []);
    const after = applied({ wireless: before }, subnetPasswordRemoval(before, 'net1'))['wireless'] ?? [];
    assert.deepEqual(get(after, 'shared'), { ...shared, iface: ['guest_radio0'] });
    assert.deepEqual(get(after, 'visitors'), guest);
    assert.deepEqual(subnetPasswordRemoval(after, 'net1'), []);
  }
});

test('merging bands with a conflicting VLAN ID leaves just one VLAN for the password', () => {
  const one = wireless();
  change(one, 'default_radio1', 'ssid', 'Home-5G');
  const saved = save(one, [entry('net1', 'camera password')]).sections;
  const other = section('wifi-vlan', 'manual', { iface: ['default_radio1'], vid: '1', name: 'office', network: ['net2'] });
  saved.push(other);
  change(saved, 'default_radio1', 'ssid', 'Home');
  const both = save(saved, passwordsOf(saved, home(saved))).sections;
  const cameras = both.filter((s) => s['.type'] === 'wifi-vlan' && s['.name'] !== 'manual');
  assert.equal(cameras.length, 1);
  assert.deepEqual(cameras[0]?.['iface'], BOTH);
  assert.notEqual(cameras[0]['vid'], '1');
  assert.deepEqual(get(both, 'manual'), other);
  assert.equal(passwordsOf(both, home(both))[0]?.net, 'net1');
  assert.deepEqual(save(both, passwordsOf(both, home(both))).changes, []);
  assert.deepEqual(
    save(both, []).sections.filter((s) => s['.type'] === 'wifi-vlan'),
    [other],
  );
});

test('a new VLAN avoids an interface name already in use on a band', () => {
  const other = section('wifi-vlan', 'manual', { iface: ['default_radio0'], vid: '4', name: 'net1', network: ['net2'] });
  const { sections } = save(wireless([other]), [entry('net1', 'camera password')]);
  const fresh = get(sections, 'ppsk_net1_1');
  assert.ok(fresh);
  assert.notEqual(fresh['name'], 'net1');
  assert.ok(String(fresh['name']).length <= 4);
  assert.deepEqual(get(sections, 'manual'), other);
  assert.equal(passwordsOf(sections, home(sections))[0]?.net, 'net1');
  assert.deepEqual(save(sections, passwordsOf(sections, home(sections))).changes, []);
});

test('two VLANs from separate access points cannot bring the same ID or name onto a third', () => {
  for (const [vid, name] of [
    ['7', 'more'],
    ['9', 'elsewhere'],
  ] as const) {
    const one = section('wifi-vlan', 'one', { iface: ['other1'], name: 'elsewhere', vid: '7', network: ['net1'] });
    const two = section('wifi-vlan', 'two', { iface: ['other2'], name, vid, network: ['net2'] });
    const { sections } = save(wireless([one, two]), [entry('net1', 'camera password'), entry('net2', 'office password')]);
    const local = sections.filter((s) => s['.type'] === 'wifi-vlan' && list(s, 'iface').includes('default_radio0'));
    assert.equal(new Set(local.map((s) => s['vid'])).size, 2);
    assert.equal(new Set(local.map((s) => s['name'])).size, 2);
    const saved = passwordsOf(sections, home(sections));
    assert.deepEqual(saved.map((p) => p.net).sort(), ['net1', 'net2']);
    assert.deepEqual(save(sections, saved).changes, []);
  }
});
