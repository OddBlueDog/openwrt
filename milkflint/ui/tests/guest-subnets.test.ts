// Guest networks as subnets (2026-12-04): Guest Wi-Fi and Subnets & VLANs edit
// them with one model (src/features/vlans/vnet.ts). What Guest Wi-Fi's own
// model did before is checked here against it: a guest network an earlier
// version made is read as it is and settles after one save, a new one is
// made the same way (plus its label section), off keeps everything, each band
// its own name, the speed limit's queue (and one LuCI set up), Remove, the
// QR codes; and any subnet gets a speed limit the same way.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { reconcile } from '../src/lib/api/owned.ts';
import type { Change, Section } from '../src/lib/api/uci.ts';
import { type VlanSources, vlanDataOf } from '../src/features/vlans/api.ts';
import {
  saveChanges,
  toForm,
  type VlanData,
  type VlanForm,
  vlanFor,
  vlanFormSchema,
  withoutNetwork,
  withPlugged,
} from '../src/features/vlans/model.ts';
import { wifiChange } from '../src/features/vlans/risks.ts';
import { formErrors } from '../src/lib/form/errors.ts';
import { freeAddress, joinCodesOf, newVnet, type VnetForm, vnetWanted } from '../src/features/vlans/vnet.ts';
import { isSubnetShaper } from '../src/features/wifi-guest/guest.ts';
import { applied, section } from './uci-fixture.ts';

const PORTS = ['lan1', 'lan2', 'lan3', 'lan4', 'lan5'];

/** A Flint 2 with, if asked, a guest network as the earlier Guest Wi-Fi made it (no label section), and SQM installed or not. */
function flint(opts: { guest?: boolean; sqm?: Section[] | undefined } = {}): VlanSources {
  const guest = opts.guest === true;
  return {
    network: [
      section('interface', 'loopback', { device: 'lo', proto: 'static', ipaddr: ['127.0.0.1/8'] }),
      section('device', 'cfg030f15', { name: 'br-lan', type: 'bridge', ports: [...PORTS] }),
      section('interface', 'lan', { device: 'br-lan', proto: 'static', ipaddr: ['192.168.1.1/24'] }),
      section('interface', 'wan', { device: 'eth1', proto: 'dhcp' }),
      ...(guest
        ? [
            section('device', 'guest_dev', { name: 'br-guest', type: 'bridge', bridge_empty: '1' }),
            section('interface', 'guest', { proto: 'static', device: 'br-guest', ipaddr: ['192.168.9.1/24'] }),
          ]
        : []),
    ],
    wireless: [
      section('wifi-device', 'radio0', { band: '2g' }),
      section('wifi-device', 'radio1', { band: '5g' }),
      section('wifi-iface', 'default_radio0', { device: 'radio0', mode: 'ap', network: ['lan'], ssid: 'Home', dtim_period: '1' }),
      section('wifi-iface', 'default_radio1', { device: 'radio1', mode: 'ap', network: ['lan'], ssid: 'Home' }),
      ...(guest
        ? [
            section('wifi-iface', 'guest_radio0', {
              device: 'radio0',
              mode: 'ap',
              network: 'guest',
              ssid: 'Home-Guest',
              encryption: 'sae-mixed',
              key: 'abcd-efgh-jkmn',
              isolate: '1',
              bridge_isolate: '1',
              disabled: '0',
            }),
            section('wifi-iface', 'guest_radio1', {
              device: 'radio1',
              mode: 'ap',
              network: 'guest',
              ssid: 'Home-Guest',
              encryption: 'sae-mixed',
              key: 'abcd-efgh-jkmn',
              isolate: '1',
              bridge_isolate: '1',
              disabled: '0',
            }),
          ]
        : []),
    ],
    dhcp: [
      section('dhcp', 'lan', { interface: 'lan', start: '100', limit: '150', leasetime: '12h' }),
      ...(guest ? [section('dhcp', 'guest', { interface: 'guest', start: '100', limit: '150', leasetime: '1h' })] : []),
    ],
    firewall: [
      section('defaults', 'cfg01e63d', { input: 'REJECT', output: 'ACCEPT', forward: 'REJECT' }),
      section('zone', 'lan_zone', { name: 'lan', network: ['lan'], input: 'ACCEPT', output: 'ACCEPT', forward: 'ACCEPT' }),
      section('zone', 'wan_zone', { name: 'wan', network: ['wan'], input: 'REJECT', output: 'ACCEPT', forward: 'REJECT' }),
      section('forwarding', 'lan_wan', { src: 'lan', dest: 'wan' }),
      ...(guest
        ? [
            section('zone', 'guest', { name: 'guest', network: ['guest'], input: 'REJECT', output: 'ACCEPT', forward: 'REJECT' }),
            section('forwarding', 'guest_wan', { src: 'guest', dest: 'wan' }),
            section('rule', 'guest_dns', {
              name: 'Allow-DNS-Guest',
              src: 'guest',
              dest_port: '53',
              proto: ['tcp', 'udp'],
              target: 'ACCEPT',
            }),
            section('rule', 'guest_dhcp', {
              name: 'Allow-DHCP-Guest',
              src: 'guest',
              dest_port: '67',
              proto: ['udp'],
              family: 'ipv4',
              target: 'ACCEPT',
            }),
          ]
        : []),
    ],
    milkflint: [],
    interfaces: [],
    builtin: [...PORTS.map((device) => ({ role: 'lan', device })), { role: 'wan', device: 'eth1' }],
    sqm: opts.sqm,
  };
}

/** The sources after `changes`, as the pages' next load reads them. */
function after(src: VlanSources, changes: readonly Change[]): VlanSources {
  const configs = applied(
    {
      network: src.network,
      wireless: src.wireless,
      dhcp: src.dhcp,
      firewall: src.firewall,
      milkflint: src.milkflint,
      ...(src.sqm === undefined ? {} : { sqm: src.sqm }),
    },
    changes,
  );
  return {
    ...src,
    network: configs['network'] ?? [],
    wireless: configs['wireless'] ?? [],
    dhcp: configs['dhcp'] ?? [],
    firewall: configs['firewall'] ?? [],
    milkflint: configs['milkflint'] ?? [],
    sqm: src.sqm === undefined ? undefined : (configs['sqm'] ?? []),
  };
}

const sectionOf = (configs: readonly Section[] | undefined, name: string): Section | undefined =>
  configs?.find((s) => s['.name'] === name);

/** Nothing left to write for any subnet: what the router holds is what each one's settings say. */
function settled(d: VlanData): void {
  const form = toForm(d);
  for (const f of form.nets) {
    const net = d.nets.find((n) => n.id === f.id);
    assert.ok(net !== undefined);
    const vid = form.vlans.find((v) => v.owner.kind === 'extra' && v.owner.id === f.id)?.vid ?? '';
    const part = vnetWanted(f, net, vid, d.ctx);
    assert.deepEqual(reconcile(part.wanted, part.owned, d.present), [], `${f.id} is as its settings say`);
  }
}

/** The form with a new guest network (guest, VLAN 9) from the Guests kind. */
function withGuest(d: VlanData, form: VlanForm): VlanForm {
  const f = newVnet('guest', 'visitors', freeAddress(9, d.used), d.ctx, { labels: [], ssids: ['Home'] });
  return { nets: [...form.nets, f], vlans: [...form.vlans, vlanFor('guest', form.vlans)] };
}

/** A Flint 2 whose guest network LuCI moved off its bridge onto VLAN 3's device (br-lan.3), with LAN 4 on that VLAN. */
function onLuciVlan(): VlanSources {
  const src = flint({ guest: true });
  src.network = src.network
    .filter((s) => s['.name'] !== 'guest_dev' && s['.name'] !== 'guest')
    .concat(
      section('interface', 'guest', { proto: 'static', device: 'br-lan.3', ipaddr: ['192.168.9.1/24'] }),
      section('bridge-vlan', 'vlan1', { device: 'br-lan', vlan: '1', ports: ['lan1:u*', 'lan2:u*', 'lan3:u*', 'lan5:u*'] }),
      section('bridge-vlan', 'vlan3', { device: 'br-lan', vlan: '3', ports: ['lan4:u*'] }),
    );
  const cfg = src.network.find((s) => s['.name'] === 'cfg030f15');
  if (cfg !== undefined) cfg['vlan_filtering'] = '1';
  return src;
}

const guestOf = (form: VlanForm): VnetForm => {
  const f = form.nets.find((n) => n.id === 'guest');
  assert.ok(f !== undefined);
  return f;
};

const withNet = (form: VlanForm, f: VnetForm): VlanForm => ({ ...form, nets: form.nets.map((n) => (n.id === f.id ? f : n)) });

test('a guest network an earlier Guest Wi-Fi made (no label section) reads as a Guests subnet, as it is', () => {
  const d = vlanDataOf(flint({ guest: true }));
  const g = guestOf(toForm(d));
  assert.equal(g.label, 'Guests');
  assert.equal(g.kind, 'visitors');
  assert.equal(g.ipaddr, '192.168.9.1');
  assert.equal(g.leasetime, '1h');
  assert.deepEqual([g.wifi.enabled, g.wifi.same, g.wifi.creds.ssid, g.wifi.isolate], [true, true, 'Home-Guest', true]);
  assert.deepEqual([g.internet, g.toLan, g.fromLan, g.router], ['full', false, false, false]);
  assert.equal(d.freeGuestIds[0], 'guest2');
});

test('saved once from the new sheet, an earlier guest network keeps its parts and settles; its forwarding isn’t doubled', () => {
  const src = flint({ guest: true });
  // the Firewall page (or LuCI) made the way out under a name of its own
  src.firewall = src.firewall
    .filter((s) => s['.name'] !== 'guest_wan')
    .concat(section('forwarding', 'cfg99', { src: 'guest', dest: 'wan' }));
  const d = vlanDataOf(src);
  const form = toForm(d);
  const changes = saveChanges(withNet(form, { ...guestOf(form), label: 'Visitors' }), form, d);
  const next = after(src, changes);
  assert.equal(sectionOf(next.firewall, 'guest_wan'), undefined, 'no second forwarding');
  assert.ok(sectionOf(next.firewall, 'cfg99') !== undefined);
  assert.equal(sectionOf(next.milkflint, 'guest')?.['label'], 'Visitors');
  assert.equal(sectionOf(next.milkflint, 'guest')?.['.type'], 'guest_network');
  assert.deepEqual(sectionOf(next.network, 'guest')?.['ipaddr'], ['192.168.9.1/24']);
  settled(vlanDataOf(next));
});

test('a new guest network: what Guest Wi-Fi made, as a subnet, with its label section', () => {
  const src = flint();
  const d = vlanDataOf(src);
  const next = after(src, saveChanges(withGuest(d, toForm(d)), toForm(d), d));
  assert.deepEqual(
    [sectionOf(next.network, 'guest_dev')?.['name'], sectionOf(next.network, 'guest_dev')?.['bridge_empty']],
    ['br-guest', '1'],
  );
  assert.deepEqual(sectionOf(next.network, 'guest')?.['ipaddr'], ['192.168.9.1/24']);
  assert.deepEqual(
    ['start', 'limit', 'leasetime'].map((o) => sectionOf(next.dhcp, 'guest')?.[o]),
    ['100', '150', '1h'],
  );
  assert.equal(sectionOf(next.firewall, 'guest')?.['input'], 'REJECT');
  assert.equal(sectionOf(next.firewall, 'guest_wan')?.['dest'], 'wan');
  assert.equal(sectionOf(next.firewall, 'guest_dns')?.['name'], 'Allow-DNS-Guest');
  assert.equal(sectionOf(next.firewall, 'guest_dhcp')?.['dest_port'], '67');
  assert.equal(sectionOf(next.firewall, 'guest_lan'), undefined);
  for (const r of ['radio0', 'radio1']) {
    const ap = sectionOf(next.wireless, `guest_${r}`);
    assert.deepEqual(
      [ap?.['encryption'], ap?.['isolate'], ap?.['bridge_isolate'], ap?.['dtim_period'], ap?.['disabled']],
      ['sae-mixed', '1', '1', '1', '0'],
      r,
    );
  }
  assert.deepEqual(
    ['label', 'kind', 'vid'].map((o) => sectionOf(next.milkflint, 'guest')?.[o]),
    ['Guests', 'visitors', '9'],
  );
  settled(vlanDataOf(next));
});

test('off: its access points stop and everything else stays, for next time', () => {
  const src = flint({ guest: true });
  const d = vlanDataOf(src);
  const form = toForm(d);
  const g = guestOf(form);
  const next = after(src, saveChanges(withNet(form, { ...g, wifi: { ...g.wifi, enabled: false } }), form, d));
  assert.equal(sectionOf(next.wireless, 'guest_radio0')?.['disabled'], '1');
  assert.equal(sectionOf(next.wireless, 'guest_radio1')?.['disabled'], '1');
  assert.equal(sectionOf(next.wireless, 'guest_radio1')?.['ssid'], 'Home-Guest');
  assert.ok(sectionOf(next.network, 'guest') !== undefined && sectionOf(next.firewall, 'guest') !== undefined);
  const back = guestOf(toForm(vlanDataOf(next)));
  assert.equal(back.wifi.enabled, false);
  // on again: the bands it had
  assert.deepEqual(back.wifi.bands, { radio0: true, radio1: true });
});

test('a band taken off has no access point, so off and on again brings back only the bands picked', () => {
  const src = flint({ guest: true });
  const d = vlanDataOf(src);
  const form = toForm(d);
  const g = guestOf(form);
  const one = after(
    src,
    saveChanges(withNet(form, { ...g, wifi: { ...g.wifi, bands: { radio0: true, radio1: false } } }), form, d),
  );
  assert.equal(sectionOf(one.wireless, 'guest_radio1'), undefined);
  assert.equal(sectionOf(one.wireless, 'guest_radio0')?.['disabled'], '0');
  settled(vlanDataOf(one));
  // off, then on, each read from the router as the Guest Wi-Fi switch does
  let now = one;
  for (const enabled of [false, true]) {
    const data = vlanDataOf(now);
    const saved = toForm(data);
    const net = guestOf(saved);
    assert.deepEqual(net.wifi.bands, { radio0: true, radio1: false });
    now = after(now, saveChanges(withNet(saved, { ...net, wifi: { ...net.wifi, enabled } }), saved, data));
  }
  assert.equal(sectionOf(now.wireless, 'guest_radio0')?.['disabled'], '0');
  assert.equal(sectionOf(now.wireless, 'guest_radio1'), undefined);
});

test('each band its own name and password', () => {
  const src = flint({ guest: true });
  const d = vlanDataOf(src);
  const form = toForm(d);
  const g = guestOf(form);
  const own = {
    radio0: { ssid: 'Guest-2G', encryption: 'psk2', cipher: '', key: 'twotwotwo2' },
    radio1: { ssid: 'Guest-5G', encryption: 'sae-mixed', cipher: '', key: 'fivefivefive' },
  };
  const next = after(src, saveChanges(withNet(form, { ...g, wifi: { ...g.wifi, same: false, own } }), form, d));
  assert.equal(sectionOf(next.wireless, 'guest_radio0')?.['ssid'], 'Guest-2G');
  assert.equal(sectionOf(next.wireless, 'guest_radio0')?.['encryption'], 'psk2');
  assert.equal(sectionOf(next.wireless, 'guest_radio1')?.['ssid'], 'Guest-5G');
  const back = guestOf(toForm(vlanDataOf(next)));
  assert.equal(back.wifi.same, false);
  assert.equal(back.wifi.own['radio1']?.key, 'fivefivefive');
  settled(vlanDataOf(next));
});

test('the speed limit: a queue of its own on its bridge, each way as its devices see it, fair per device', () => {
  const src = flint({ guest: true, sqm: [] });
  const d = vlanDataOf(src);
  const form = toForm(d);
  const next = after(src, saveChanges(withNet(form, { ...guestOf(form), downMbit: '20', upMbit: '5' }), form, d));
  const q = sectionOf(next.sqm, 'guest');
  assert.deepEqual(
    ['interface', 'upload', 'download', 'enabled', 'iqdisc_opts', 'eqdisc_opts', 'qdisc'].map((o) => q?.[o]),
    ['br-guest', '20000', '5000', '1', 'nonat dual-srchost', 'nonat dual-dsthost', 'cake'],
  );
  const back = guestOf(toForm(vlanDataOf(next)));
  assert.deepEqual([back.downMbit, back.upMbit], ['20', '5']);
  settled(vlanDataOf(next));
  // cleared: turned off, its settings kept for next time
  const f2 = toForm(vlanDataOf(next));
  const off = after(next, saveChanges(withNet(f2, { ...guestOf(f2), downMbit: '', upMbit: '' }), f2, vlanDataOf(next)));
  assert.equal(sectionOf(off.sqm, 'guest')?.['enabled'], '0');
  assert.equal(sectionOf(off.sqm, 'guest')?.['upload'], '20000');
  settled(vlanDataOf(off));
});

test('a queue LuCI set up for the bridge keeps its own options: only its speeds and switch are written', () => {
  const sqm = [section('queue', 'cfg5', { interface: 'br-guest', enabled: '0', qdisc: 'fq_codel', script: 'simple.qos' })];
  const src = flint({ guest: true, sqm });
  const d = vlanDataOf(src);
  const form = toForm(d);
  const next = after(src, saveChanges(withNet(form, { ...guestOf(form), downMbit: '50' }), form, d));
  const q = sectionOf(next.sqm, 'cfg5');
  assert.deepEqual(
    ['enabled', 'upload', 'download', 'qdisc', 'script'].map((o) => q?.[o]),
    ['1', '50000', '0', 'fq_codel', 'simple.qos'],
  );
  assert.equal(sectionOf(next.sqm, 'guest'), undefined);
});

test('without SQM there’s no speed limit to write; any subnet gets one the same way', () => {
  const plain = flint({ guest: true });
  const d = vlanDataOf(plain);
  const form = toForm(d);
  const none = saveChanges(withNet(form, { ...guestOf(form), downMbit: '20' }), form, d);
  assert.ok(!none.some((c) => c.config === 'sqm'));
  // a cameras subnet, net1, on its own bridge
  const src = flint({ sqm: [] });
  const d2 = vlanDataOf(src);
  const f = { ...newVnet('net1', 'cameras', '192.168.30.1', d2.ctx, { labels: [], ssids: [] }), upMbit: '2' };
  const form2 = toForm(d2);
  const next = after(src, saveChanges({ nets: [f], vlans: [...form2.vlans, vlanFor('net1', form2.vlans)] }, form2, d2));
  assert.deepEqual(
    ['interface', 'download', 'upload'].map((o) => sectionOf(next.sqm, 'net1')?.[o]),
    ['br-net1', '2000', '0'],
  );
  // Smart Queue, which is about the internet port, leaves both out
  assert.ok(isSubnetShaper('br-net1') && isSubnetShaper('ifb4br-guest') && !isSubnetShaper('eth1'));
});

test('Remove takes everything a guest network is made of, its queue too, and nothing else', () => {
  const sqm = [section('queue', 'guest', { interface: 'br-guest', enabled: '1', upload: '20000', download: '0' })];
  const src = flint({ guest: true, sqm });
  const d = vlanDataOf(src);
  const form = toForm(d);
  const gone = saveChanges(withoutNetwork(form, 'guest'), form, d)
    .flatMap((c) => (c.op === 'delete' ? [`${c.config}.${c.section}`] : []))
    .sort();
  assert.deepEqual(gone, [
    'dhcp.guest',
    'firewall.guest',
    'firewall.guest_dhcp',
    'firewall.guest_dns',
    'firewall.guest_wan',
    'network.guest',
    'network.guest_dev',
    'sqm.guest',
    'wireless.guest_radio0',
    'wireless.guest_radio1',
  ]);
});

test('Remove also takes what only names the network: LuCI’s second access point, and its place in a VPN tunnel', () => {
  const src = flint({ guest: true });
  src.wireless.push(
    section('wifi-iface', 'cfg0a1b2c', { device: 'radio0', mode: 'ap', network: ['guest'], ssid: 'Second' }),
    // one that's on the home network too is the home network's
    section('wifi-iface', 'cfg0d4e5f', { device: 'radio1', mode: 'ap', network: ['lan', 'guest'], ssid: 'Both' }),
  );
  src.milkflint.push(
    section('vpn_tunnel', 'wg_out', { who: 'none', guests: ['guest', 'net2'] }),
    section('vpn_profile', 'vp_1', { guests: ['guest'] }),
  );
  const d = vlanDataOf(src);
  const form = toForm(d);
  const next = after(src, saveChanges(withoutNetwork(form, 'guest'), form, d));
  assert.deepEqual(
    next.wireless.filter((s) => s['.type'] === 'wifi-iface').map((s) => s['.name']),
    ['default_radio0', 'default_radio1', 'cfg0d4e5f'],
  );
  // a new subnet that takes the name later isn't sent through the tunnel
  assert.deepEqual(sectionOf(next.milkflint, 'wg_out')?.['guests'], ['net2']);
  assert.equal(sectionOf(next.milkflint, 'vp_1')?.['guests'], undefined);
});

test('Remove of a guest network LuCI put on a VLAN’s device takes its interface and that VLAN; its port is the main network’s again', () => {
  const src = onLuciVlan();
  const d = vlanDataOf(src);
  const form = toForm(d);
  const next = after(src, saveChanges(withoutNetwork(form, 'guest'), form, d));
  assert.equal(sectionOf(next.network, 'guest'), undefined);
  assert.equal(sectionOf(next.network, 'vlan3'), undefined);
  assert.equal(
    next.firewall.some((s) => s['src'] === 'guest' || s['name'] === 'guest'),
    false,
  );
  // one network on every port again: the bridge is plain, the LAN back on it
  assert.equal(sectionOf(next.network, 'lan')?.['device'], 'br-lan');
  assert.deepEqual(sectionOf(next.network, 'cfg030f15')?.['ports'], PORTS);
});

test('a subnet on LuCI’s device has no bridge to limit: no speed limit is offered or written', () => {
  const src = { ...onLuciVlan(), sqm: [] };
  const d = vlanDataOf(src);
  assert.equal(d.nets.find((n) => n.id === 'guest')?.shaper, undefined);
  const form = toForm(d);
  const changes = saveChanges(withNet(form, { ...guestOf(form), downMbit: '20' }), form, d);
  assert.deepEqual(
    changes.filter((c) => c.config === 'sqm'),
    [],
  );
});

test('the QR codes to join: one when the bands share a name, one per band when not, none off or with a username', () => {
  const d = vlanDataOf(flint({ guest: true }));
  const g = guestOf(toForm(d));
  assert.deepEqual(
    joinCodesOf(g, d.ctx.radios).map((c) => [c.ssid, c.band]),
    [['Home-Guest', undefined]],
  );
  const own = {
    radio0: { ssid: 'G2', encryption: 'psk2', cipher: '', key: 'aaaaaaaa' },
    radio1: { ssid: 'G5', encryption: 'owe', cipher: '', key: '' },
  };
  assert.deepEqual(
    joinCodesOf({ wifi: { ...g.wifi, same: false, own } }, d.ctx.radios).map((c) => [c.ssid, c.band, c.encryption]),
    [
      ['G2', '2.4 GHz', 'psk2'],
      ['G5', '5 GHz', 'none'],
    ],
  );
  assert.deepEqual(joinCodesOf({ wifi: { ...g.wifi, enabled: false } }, d.ctx.radios), []);
  assert.deepEqual(joinCodesOf({ wifi: { ...g.wifi, creds: { ...g.wifi.creds, encryption: 'wpa2' } } }, d.ctx.radios), []);
});

test('a hidden name: on each access point once chosen, read back, in the QR code, a restart; left alone by other saves', () => {
  const src = flint({ guest: true });
  const d = vlanDataOf(src);
  const form = toForm(d);
  const g = guestOf(form);
  assert.equal(g.wifi.hidden, false);
  assert.deepEqual(
    joinCodesOf(g, d.ctx.radios).map((c) => c.hidden),
    [false],
  );
  const hidden = { ...g, wifi: { ...g.wifi, hidden: true } };
  assert.match(wifiChange(hidden, g, d.ctx.radios) ?? '', /Wi-Fi restarts where it changes/);
  const next = after(src, saveChanges(withNet(form, hidden), form, d));
  for (const r of ['radio0', 'radio1']) assert.equal(sectionOf(next.wireless, `guest_${r}`)?.['hidden'], '1', r);
  const d2 = vlanDataOf(next);
  settled(d2);
  const form2 = toForm(d2);
  const g2 = guestOf(form2);
  assert.equal(g2.wifi.hidden, true);
  assert.deepEqual(
    joinCodesOf(g2, d2.ctx.radios).map((c) => c.hidden),
    [true],
  );
  // shown again: the option goes, as on an access point that never had it
  const shown = after(next, saveChanges(withNet(form2, { ...g2, wifi: { ...g2.wifi, hidden: false } }), form2, d2));
  for (const r of ['radio0', 'radio1']) assert.equal(sectionOf(shown.wireless, `guest_${r}`)?.['hidden'], undefined, r);
  settled(vlanDataOf(shown));
  // one band hidden in LuCI: a save of something else keeps each band as it is
  const mixed = after(next, [{ op: 'set', config: 'wireless', section: 'guest_radio1', values: { hidden: '0' } }]);
  const d3 = vlanDataOf(mixed);
  const form3 = toForm(d3);
  const kept = after(mixed, saveChanges(withNet(form3, { ...guestOf(form3), label: 'Visitors' }), form3, d3));
  assert.deepEqual(
    ['radio0', 'radio1'].map((r) => sectionOf(kept.wireless, `guest_${r}`)?.['hidden']),
    ['1', '0'],
  );
});

// From the review (2026-12-04): each case that went wrong before its fix.

/** The guest network's Wi-Fi switch flipped, as Guest Wi-Fi's list does, and what that save writes. */
function toggled(src: VlanSources): { next: VlanSources; changes: Change[]; d: VlanData } {
  const d = vlanDataOf(src);
  const form = toForm(d);
  const g = guestOf(form);
  const changes = saveChanges(withNet(form, { ...g, wifi: { ...g.wifi, enabled: !g.wifi.enabled } }), form, d);
  return { next: after(src, changes), changes, d };
}

test('a guest network LuCI put on another device (br-lan.3) stays there: no bridge made, its ports are LuCI’s', () => {
  const { next, d } = toggled(onLuciVlan());
  assert.equal(sectionOf(next.network, 'guest')?.['device'], 'br-lan.3');
  assert.equal(sectionOf(next.network, 'guest_dev'), undefined);
  assert.equal(d.nets.find((n) => n.id === 'guest')?.deviceFixed, true);
  // its VLAN is LuCI's row, not one of its own
  assert.equal(toForm(d).vlans.filter((v) => v.owner.kind === 'extra' && v.owner.id === 'guest').length, 0);
});

test('a zone renamed in LuCI is read under its new name and left as it is; Remove still takes it', () => {
  const src = flint({ guest: true });
  // LuCI's rename: the zone's name, and every forwarding and rule that names it
  src.firewall = src.firewall.map((s) => {
    const renamed = { ...s };
    for (const o of ['name', 'src', 'dest'])
      if (renamed[o] === 'guest' && (o !== 'name' || s['.type'] === 'zone')) renamed[o] = 'visitors';
    return renamed;
  });
  const d = vlanDataOf(src);
  const form = toForm(d);
  const g = guestOf(form);
  assert.equal(d.nets.find((n) => n.id === 'guest')?.zoneFixed, true);
  // what it can reach, as LuCI has it
  assert.equal(g.internet, 'full');
  // a Wi-Fi switch, or anything else: nothing of the firewall's is written
  const changes = saveChanges(withNet(form, { ...g, internet: 'none', wifi: { ...g.wifi, enabled: false } }), form, d);
  assert.deepEqual(
    changes.filter((c) => c.config === 'firewall'),
    [],
  );
  assert.ok(changes.some((c) => c.config === 'wireless'));
  // Remove: its zone under that name, and what names it
  const gone = after(src, saveChanges(withoutNetwork(form, 'guest'), form, d));
  assert.equal(
    gone.firewall.some((s) => [s['name'], s['src'], s['dest']].includes('visitors')),
    false,
  );
});

test('a firewall that forwards everything by default: a save writes no forwardings from it', () => {
  const src = flint({ guest: true });
  src.firewall = src.firewall.map((s) =>
    s['.type'] === 'defaults' ? section('defaults', s['.name'], { input: 'REJECT', output: 'ACCEPT', forward: 'accept' }) : s,
  );
  const { changes, d } = toggled(src);
  assert.equal(d.ctx.forwardAll, true, 'noticed, whatever its case');
  const g = guestOf(toForm(d));
  assert.deepEqual([g.toLan, g.fromLan, g.internet], [false, false, 'full'], 'read from the forwardings set up');
  assert.ok(!changes.some((c) => c.config === 'firewall'), JSON.stringify(changes));
});

test('an old guest network with no bridge section, given a port: its bridge is made whole in the same save', () => {
  const src = flint();
  src.network.push(section('interface', 'guest', { proto: 'static', ipaddr: '192.168.9.1', netmask: '255.255.255.0' }));
  src.dhcp.push(section('dhcp', 'guest', { interface: 'guest', start: '100', limit: '150', leasetime: '1h' }));
  src.firewall.push(section('zone', 'guest', { name: 'guest', network: ['guest'], input: 'REJECT', forward: 'REJECT' }));
  const d = vlanDataOf(src);
  const form = toForm(d);
  const key = form.vlans.find((v) => v.owner.kind === 'extra' && v.owner.id === 'guest')?.key ?? '';
  const next = after(src, saveChanges({ ...form, vlans: withPlugged(form.vlans, key, 'lan3', true) }, form, d));
  assert.deepEqual(
    ['name', 'type', 'ports'].map((o) => sectionOf(next.network, 'guest_dev')?.[o]),
    ['br-guest', 'bridge', ['br-lan.9']],
  );
  assert.equal(sectionOf(next.network, 'guest')?.['device'], 'br-guest');
  // a save that doesn't give it a port leaves it as it was: no empty bridge
  const cam = newVnet('net1', 'cameras', '192.168.30.1', d.ctx, { labels: [], ssids: [] });
  const other = after(
    src,
    saveChanges({ nets: [...form.nets, cam], vlans: [...form.vlans, vlanFor('net1', form.vlans)] }, form, d),
  );
  assert.equal(sectionOf(other.network, 'guest_dev'), undefined);
});

test('what LuCI allows and these pages don’t offer blocks no save: OWE, a pool to the end, three DNS servers, a queue’s own speed', () => {
  const src = flint({
    guest: true,
    sqm: [section('queue', 'cfg5', { interface: 'br-guest', enabled: '1', upload: '12345', download: '0' })],
  });
  for (const s of src.wireless)
    if (s['.name'].startsWith('guest_')) {
      s['encryption'] = 'owe';
      delete s['key'];
    }
  const pool = src.dhcp.find((s) => s['.name'] === 'guest');
  if (pool !== undefined) {
    pool['limit'] = '250';
    pool['dhcp_option'] = ['6,1.1.1.1,8.8.8.8,9.9.9.9'];
  }
  const d = vlanDataOf(src);
  const form = toForm(d);
  assert.equal(guestOf(form).downMbit, '12.345');
  assert.deepEqual(formErrors(vlanFormSchema(d), form), {});
  // and a change elsewhere in it still saves
  const renamed = withNet(form, { ...guestOf(form), label: 'Visitors' });
  assert.deepEqual(formErrors(vlanFormSchema(d), renamed), {});
});

test('a save leaves the zone’s DROP, LuCI’s own DNS and DHCP rules, and a forwarding turned off, as they are', () => {
  const src = flint({ guest: true });
  for (const s of src.firewall) {
    if (s['.name'] === 'guest') s['input'] = 'DROP';
    if (s['.name'] === 'guest_wan') s['enabled'] = '0';
  }
  src.firewall = src.firewall
    .filter((s) => s['.name'] !== 'guest_dns' && s['.name'] !== 'guest_dhcp')
    .concat(
      section('rule', 'cfg7', {
        name: 'Allow-DNS-Guest',
        src: 'guest',
        dest_port: '53',
        proto: ['tcp', 'udp'],
        target: 'ACCEPT',
      }),
      section('rule', 'cfg8', { name: 'Allow-DHCP-Guest', src: 'guest', dest_port: '67', proto: ['udp'], target: 'ACCEPT' }),
    );
  const { next } = toggled(src);
  assert.equal(sectionOf(next.firewall, 'guest')?.['input'], 'DROP');
  assert.equal(sectionOf(next.firewall, 'guest_dns'), undefined);
  assert.equal(sectionOf(next.firewall, 'guest_dhcp'), undefined);
  assert.equal(sectionOf(next.firewall, 'guest_wan')?.['enabled'], '0');
});

test('what a save does to the devices on a guest network’s Wi-Fi: off the air, join again, or a restart', () => {
  const d = vlanDataOf(flint({ guest: true }));
  const g = guestOf(toForm(d));
  const r = d.ctx.radios;
  assert.equal(
    wifiChange({ ...g, wifi: { ...g.wifi, enabled: false } }, g, r),
    'Guests’s Wi-Fi goes off the air: its devices lose it.',
  );
  assert.equal(
    wifiChange({ ...g, wifi: { ...g.wifi, creds: { ...g.wifi.creds, key: 'new-pass-word' } } }, g, r),
    'Devices on Guests have to join again with its new password.',
  );
  assert.match(wifiChange({ ...g, wifi: { ...g.wifi, isolate: false } }, g, r) ?? '', /Wi-Fi restarts where it changes/);
  assert.equal(wifiChange({ ...g, label: 'Visitors' }, g, r), undefined);
});

test('the Wi-Fi standard: Wi-Fi 4 leaves Wi-Fi 6 and 5 out of each of its access points, beside raw lines of LuCI’s; back to Wi-Fi 6 takes only its own', () => {
  const src = flint({ guest: true });
  const g0 = src.wireless.find((s) => s['.name'] === 'guest_radio0');
  if (g0 !== undefined) g0['hostapd_bss_options'] = ['ap_max_inactivity=600'];
  const d = vlanDataOf(src);
  const form = toForm(d);
  assert.equal(guestOf(form).wifi.standard, 'ax');
  const g = guestOf(form);
  const next = after(src, saveChanges(withNet(form, { ...g, wifi: { ...g.wifi, standard: 'n' } }), form, d));
  assert.deepEqual(sectionOf(next.wireless, 'guest_radio0')?.['hostapd_bss_options'], [
    'ap_max_inactivity=600',
    'disable_11ax=1',
    'disable_11ac=1',
  ]);
  assert.deepEqual(sectionOf(next.wireless, 'guest_radio1')?.['hostapd_bss_options'], ['disable_11ax=1', 'disable_11ac=1']);
  // the main network's are untouched
  assert.equal(sectionOf(next.wireless, 'default_radio0')?.['hostapd_bss_options'], undefined);
  const d2 = vlanDataOf(next);
  assert.equal(guestOf(toForm(d2)).wifi.standard, 'n');
  settled(d2);

  const form2 = toForm(d2);
  const back = after(
    next,
    saveChanges(withNet(form2, { ...guestOf(form2), wifi: { ...guestOf(form2).wifi, standard: 'ax' } }), form2, d2),
  );
  assert.deepEqual(sectionOf(back.wireless, 'guest_radio0')?.['hostapd_bss_options'], ['ap_max_inactivity=600']);
  assert.equal(sectionOf(back.wireless, 'guest_radio1')?.['hostapd_bss_options'], undefined);
  settled(vlanDataOf(back));
});

test('the Wi-Fi standard is written only when changed, and a band added later gets it', () => {
  const src = flint({ guest: true });
  // LuCI left Wi-Fi 6 out on 5 GHz only: the first band reads Wi-Fi 6, and a save of something else keeps 5 GHz's
  const g1 = src.wireless.find((s) => s['.name'] === 'guest_radio1');
  if (g1 !== undefined) g1['hostapd_bss_options'] = ['disable_11ax=1'];
  const d = vlanDataOf(src);
  const form = toForm(d);
  const next = after(src, saveChanges(withNet(form, { ...guestOf(form), label: 'Visitors' }), form, d));
  assert.deepEqual(sectionOf(next.wireless, 'guest_radio1')?.['hostapd_bss_options'], ['disable_11ax=1']);

  // a Wi-Fi 4 network on 2.4 GHz only, then given 5 GHz too: the new access point is Wi-Fi 4 as well
  const d2 = vlanDataOf(flint({ guest: true }));
  const f2 = toForm(d2);
  const g = guestOf(f2);
  const only2g = { ...g, wifi: { ...g.wifi, standard: 'n' as const, bands: { radio0: true, radio1: false } } };
  const s1 = after(flint({ guest: true }), saveChanges(withNet(f2, only2g), f2, d2));
  assert.equal(sectionOf(s1.wireless, 'guest_radio1'), undefined);
  const d3 = vlanDataOf(s1);
  const f3 = toForm(d3);
  const g3 = guestOf(f3);
  const both = after(
    s1,
    saveChanges(withNet(f3, { ...g3, wifi: { ...g3.wifi, bands: { radio0: true, radio1: true } } }), f3, d3),
  );
  assert.deepEqual(sectionOf(both.wireless, 'guest_radio1')?.['hostapd_bss_options'], ['disable_11ax=1', 'disable_11ac=1']);
});

test('a band that lets only newer devices join (require_mode) can’t carry an older network: no device could join it', () => {
  const src = flint({ guest: true });
  const r1 = src.wireless.find((s) => s['.name'] === 'radio1');
  if (r1 !== undefined) r1['require_mode'] = 'ac';
  const d = vlanDataOf(src);
  const form = toForm(d);
  const g = guestOf(form);
  const errs = (f: VnetForm): Partial<Record<string, string>> => formErrors(vlanFormSchema(d), withNet(form, f));
  // Wi-Fi 5 is fine on a band that needs Wi-Fi 5
  assert.deepEqual(errs({ ...g, wifi: { ...g.wifi, standard: 'ac' } }), {});
  // Wi-Fi 4 isn't on 5 GHz; on 2.4 GHz alone it is
  const e = errs({ ...g, wifi: { ...g.wifi, standard: 'n' } });
  const at = Object.keys(e).find((k) => k.endsWith('wifi.standard'));
  assert.ok(at !== undefined);
  assert.match(e[at] ?? '', /Only Wi-Fi 5 and newer devices may join 5 GHz/);
  assert.deepEqual(errs({ ...g, wifi: { ...g.wifi, standard: 'n', bands: { radio0: true, radio1: false } } }), {});
  // a restart for the devices on it
  assert.match(
    wifiChange({ ...g, wifi: { ...g.wifi, standard: 'n' } }, g, d.ctx.radios) ?? '',
    /Wi-Fi restarts where it changes/,
  );
});

test('a subnet’s address, DHCP range or DNS server written with leading zeros says how to write it, as saved too', () => {
  const src = flint({ guest: true });
  const d = vlanDataOf(src);
  const form = toForm(d);
  const g = guestOf(form);
  const errs = (f: VnetForm): string[] =>
    Object.values(formErrors(vlanFormSchema(d), withNet(form, f))).filter((m) => m !== undefined);
  assert.deepEqual(errs(g), []);
  assert.deepEqual(errs({ ...g, ipaddr: '192.168.09.1' }), ['Write it without leading zeros: 192.168.9.1.']);
  assert.deepEqual(errs({ ...g, dhcpFrom: '192.168.9.010' }), ['Write it without leading zeros: 192.168.9.10.']);
  assert.deepEqual(errs({ ...g, dhcpTo: '192.168.9.0200' }), ['Write it without leading zeros: 192.168.9.200.']);
  assert.deepEqual(errs({ ...g, dns: '9.9.9.09' }), ['Write it without leading zeros: 9.9.9.9.']);
  // one LuCI saved that way is caught without a change here: netifd wouldn't bring the network up
  const saved = flint({ guest: true });
  const iface = saved.network.find((s) => s['.name'] === 'guest');
  if (iface !== undefined) iface['ipaddr'] = ['192.168.09.1/24'];
  const ds = vlanDataOf(saved);
  assert.deepEqual(Object.values(formErrors(vlanFormSchema(ds), toForm(ds))), ['Write it without leading zeros: 192.168.9.1.']);
});
