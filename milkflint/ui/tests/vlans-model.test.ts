// The VLANs page's model on a Flint 2 as OpenWrt sets it up (five LAN ports
// on br-lan, WAN on eth1): ports as tagged/untagged/primary flags and as the
// page's views, the switch side read and written (plain until a port needs a
// VLAN, back to plain after), VLAN networks' sections, guest networks on a
// VLAN, LuCI's own VLAN networks, the form's checks and the save's warnings.
// Most tests go round: load, edit, save, apply the changes as uci would, load
// again, and check the router holds what the form said with nothing left to write.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { reconcile } from '../src/lib/api/owned.ts';
import type { Change, Section } from '../src/lib/api/uci.ts';
import { formErrors } from '../src/lib/form/errors.ts';
import { type VlanSources, vlanDataOf } from '../src/features/vlans/api.ts';
import { l2Wanted, mainVlan, needsFiltering, netKey, type VlanEntry, vlanOf } from '../src/features/vlans/bridge.ts';
import {
  l2Changed,
  passThrough,
  rangesBesides,
  saveChanges,
  saveWarnings,
  toForm,
  type VlanData,
  type VlanForm,
  vlanFor,
  vlanFormSchema,
  withoutNetwork,
  withoutVlan,
} from '../src/features/vlans/model.ts';
import { membersOf, parseSpec, portView, specOf, specsOf, withMember, withPortView } from '../src/features/vlans/ports.ts';
import { freeAddress, newVnet, poolOptions, type VnetForm, vnetWanted, withAddress } from '../src/features/vlans/vnet.ts';
import { extraForward, OVPN } from '../src/features/remote-access/sections.ts';
import { applied, section } from './uci-fixture.ts';

const PORTS = ['lan1', 'lan2', 'lan3', 'lan4', 'lan5'];

/** A Flint 2 as OpenWrt sets it up, with MilkFlint's Wi-Fi on both bands and, if asked, a guest network. */
function flint(over: Partial<VlanSources> = {}, guest = false): VlanSources {
  return {
    network: [
      section('interface', 'loopback', { device: 'lo', proto: 'static', ipaddr: ['127.0.0.1/8'] }),
      section('device', 'cfg030f15', { name: 'br-lan', type: 'bridge', ports: [...PORTS] }),
      section('interface', 'lan', { device: 'br-lan', proto: 'static', ipaddr: ['192.168.1.1/24'], ip6assign: '60' }),
      section('interface', 'wan', { device: 'eth1', proto: 'dhcp' }),
      section('interface', 'wan6', { device: 'eth1', proto: 'dhcpv6' }),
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
        ? [section('wifi-iface', 'guest_radio1', { device: 'radio1', mode: 'ap', network: ['guest'], ssid: 'Home-Guest' })]
        : []),
    ],
    dhcp: [
      section('dhcp', 'lan', { interface: 'lan', start: '100', limit: '150', leasetime: '12h' }),
      ...(guest ? [section('dhcp', 'guest', { interface: 'guest', start: '100', limit: '150', leasetime: '1h' })] : []),
    ],
    firewall: [
      section('defaults', 'cfg01e63d', { input: 'REJECT', output: 'ACCEPT', forward: 'DROP' }),
      section('zone', 'lan_zone', { name: 'lan', network: ['lan'], input: 'ACCEPT', output: 'ACCEPT', forward: 'ACCEPT' }),
      section('zone', 'wan_zone', {
        name: 'wan',
        network: ['wan', 'wan6'],
        input: 'REJECT',
        output: 'ACCEPT',
        forward: 'REJECT',
      }),
      section('forwarding', 'lan_wan', { src: 'lan', dest: 'wan' }),
      ...(guest
        ? [
            section('zone', 'guest', { name: 'guest', network: ['guest'], input: 'REJECT', output: 'ACCEPT', forward: 'REJECT' }),
            section('forwarding', 'guest_wan', { src: 'guest', dest: 'wan' }),
          ]
        : []),
    ],
    milkflint: [],
    interfaces: [],
    builtin: [...PORTS.map((device) => ({ role: 'lan', device })), { role: 'wan', device: 'eth1' }],
    ...over,
  };
}

/** The sources after `changes`, as the page's next load reads them. */
function after(src: VlanSources, changes: readonly Change[]): VlanSources {
  const configs = applied(
    { network: src.network, wireless: src.wireless, dhcp: src.dhcp, firewall: src.firewall, milkflint: src.milkflint },
    changes,
  );
  return {
    ...src,
    network: configs['network'] ?? [],
    wireless: configs['wireless'] ?? [],
    dhcp: configs['dhcp'] ?? [],
    firewall: configs['firewall'] ?? [],
    milkflint: configs['milkflint'] ?? [],
  };
}

/** A section's options, without uci's own fields. */
const dhcpValues = (s: Section): Record<string, string | string[]> =>
  Object.fromEntries(Object.entries(s).filter((e): e is [string, string | string[]] => !e[0].startsWith('.')));

const sectionOf = (configs: readonly Section[], name: string): Section | undefined => configs.find((s) => s['.name'] === name);

/** The VLANs as the router decides them: by ID, owner, ports (the page's keys aside). */
const l2 = (vlans: readonly VlanEntry[]): unknown =>
  vlans
    .map((v) => ({ vid: v.vid, owner: v.owner, local: v.local, members: v.members }))
    .sort((a, b) => Number(a.vid) - Number(b.vid));

/** Nothing left to write: every part of the form, as saved, is what the router holds. */
function settled(d: VlanData): void {
  const form = toForm(d);
  const vlanBridges = d.l2.extraBridges;
  const l2Part = l2Wanted(d.l2, form.vlans, vlanBridges, d.present.network, d.present.milkflint);
  assert.deepEqual(reconcile(l2Part.wanted, l2Part.owned, d.present), [], 'the switch side is as the form says');
  for (const f of form.nets) {
    const net = d.nets.find((n) => n.id === f.id);
    assert.ok(net !== undefined);
    const part = vnetWanted(f, net, vlanOf(form.vlans, f.id)?.vid ?? '', d.ctx);
    assert.deepEqual(reconcile(part.wanted, part.owned, d.present), [], `${f.id} is as its settings say`);
    assert.deepEqual(part.deleted, []);
  }
}

/** A new network for `kind` on VLAN `vid`, with `ports` as its access ports. */
function withNetwork(
  d: VlanData,
  form: VlanForm,
  kind: 'visitors' | 'devices' | 'cameras' | 'work' | 'custom',
  vid: string,
  ports: string[],
): VlanForm {
  const pool = kind === 'visitors' ? d.freeGuestIds : d.freeIds;
  const id = pool.find((x) => !form.nets.some((n) => n.id === x));
  assert.ok(id !== undefined);
  const f = newVnet(id, kind, freeAddress(Number(vid), rangesBesides(d, form.nets, undefined)), d.ctx, { labels: [], ssids: [] });
  let vlans: VlanEntry[] = [...form.vlans, { ...vlanFor(id, form.vlans), vid }];
  for (const p of ports) vlans = withPortView(vlans, p, { mode: 'access', vlan: netKey(id) });
  return { vlans, nets: [...form.nets, f] };
}

// ---- ports ------------------------------------------------------------------

test('port specs: no flag is untagged; the page always writes the flags', () => {
  assert.deepEqual(parseSpec('lan1:u*'), { port: 'lan1', member: { tagged: false, pvid: true } });
  assert.deepEqual(parseSpec('lan2:t'), { port: 'lan2', member: { tagged: true, pvid: false } });
  assert.deepEqual(parseSpec('lan3'), { port: 'lan3', member: { tagged: false, pvid: false } });
  assert.deepEqual(parseSpec('lan4:*'), { port: 'lan4', member: { tagged: false, pvid: true } });
  assert.deepEqual(parseSpec('lan5:t*'), { port: 'lan5', member: { tagged: true, pvid: true } });
  assert.equal(specOf('lan3', { tagged: false, pvid: false }), 'lan3:u');
  // the board's order, then other ports by name
  assert.deepEqual(specsOf(membersOf(['veth9:t', 'lan2:t', 'lan1:u*']), PORTS), ['lan1:u*', 'lan2:t', 'veth9:t']);
});

test('a port is one network, a trunk, not used, or LuCI’s own', () => {
  const vlans = [
    { key: 'a', members: membersOf(['lan1:u*', 'lan2:u*', 'lan3:u', 'lan4:u*']) },
    { key: 'b', members: membersOf(['lan2:t', 'lan3:u*', 'lan5:t*']) },
    { key: 'c', members: membersOf(['lan2:t']) },
  ];
  assert.deepEqual(portView('lan1', vlans), { mode: 'access', vlan: 'a' });
  assert.deepEqual(portView('lan2', vlans), { mode: 'trunk', native: 'a', tagged: ['b', 'c'] });
  // untagged in two VLANs, and a tagged PVID: LuCI's
  assert.deepEqual(portView('lan3', vlans), { mode: 'custom' });
  assert.deepEqual(portView('lan5', vlans), { mode: 'custom' });
  assert.deepEqual(portView('eth9', vlans), { mode: 'off' });
  // a trunk with no untagged network drops untagged frames
  const t = withPortView(vlans, 'lan4', { mode: 'trunk', native: undefined, tagged: ['b'] });
  assert.deepEqual(portView('lan4', t), { mode: 'trunk', native: undefined, tagged: ['b'] });
  assert.equal(t[0]?.members['lan4'], undefined);
  // a custom view leaves the port alone
  assert.deepEqual(withPortView(vlans, 'lan3', { mode: 'custom' }), vlans);
});

test('LuCI’s table: a port’s primary VLAN is one, so setting it takes it from the others', () => {
  const vlans = [
    { key: 'a', members: membersOf(['lan1:u*']) },
    { key: 'b', members: membersOf(['lan1:t']) },
  ];
  const next = withMember(vlans, 'b', 'lan1', { tagged: false, pvid: true });
  assert.deepEqual(next[0]?.members['lan1'], { tagged: false, pvid: false });
  assert.deepEqual(next[1]?.members['lan1'], { tagged: false, pvid: true });
  assert.equal(withMember(vlans, 'a', 'lan1', undefined)[0]?.members['lan1'], undefined);
});

// ---- reading -----------------------------------------------------------------

test('a plain bridge is the main network on VLAN 1 with every port untagged', () => {
  const d = vlanDataOf(flint());
  assert.equal(d.l2.bridge?.name, 'br-lan');
  assert.equal(d.l2.bridge.filtering, false);
  assert.deepEqual(
    d.l2.ports.map((p) => p.label),
    ['LAN 1', 'LAN 2', 'LAN 3', 'LAN 4', 'LAN 5'],
  );
  assert.deepEqual(l2(d.l2.vlans), [
    {
      vid: '1',
      owner: { kind: 'lan' },
      local: true,
      members: Object.fromEntries(PORTS.map((p) => [p, { tagged: false, pvid: true }])),
    },
  ]);
  assert.equal(needsFiltering(d.l2.vlans), false);
  assert.deepEqual(d.main, { ipaddr: '192.168.1.1', prefix: 24, pool: '100–249', ssids: ['Home'] });
  assert.deepEqual(d.freeIds.slice(0, 2), ['net1', 'net2']);
});

test('LuCI’s VLANs are read as they are: its networks on a VLAN device, pass-through VLANs, tagged PVIDs', () => {
  const src = flint({
    network: [
      section('device', 'cfg030f15', { name: 'br-lan', type: 'bridge', ports: [...PORTS], vlan_filtering: '1' }),
      section('bridge-vlan', 'cfg1', { device: 'br-lan', vlan: '1', ports: ['lan1:u*', 'lan2:u*', 'lan3:u*', 'lan4:t'] }),
      section('bridge-vlan', 'cfg2', { device: 'br-lan', vlan: '3', ports: ['lan4:t', 'lan5:u*'] }),
      section('bridge-vlan', 'cfg3', { device: 'br-lan', vlan: '100', local: '0', ports: ['lan4:t', 'lan5:t'] }),
      section('interface', 'lan', { device: 'br-lan.1', proto: 'static', ipaddr: ['192.168.1.1/24'] }),
      section('interface', 'iot', { device: 'br-lan.3', proto: 'static', ipaddr: ['192.168.3.1/24'] }),
    ],
  });
  const d = vlanDataOf(src);
  assert.equal(d.l2.bridge?.filtering, true);
  const [lan, iot, pass] = d.l2.vlans;
  assert.deepEqual(lan?.owner, { kind: 'lan' });
  assert.deepEqual(iot?.owner, { kind: 'iface', name: 'iot' });
  assert.deepEqual(pass?.owner, { kind: 'none' });
  assert.equal(pass.local, false);
  assert.deepEqual(portView('lan4', d.l2.vlans), { mode: 'trunk', native: undefined, tagged: ['cfg1', 'cfg2', 'cfg3'] });
  // nothing changed: nothing to write
  assert.deepEqual(saveChanges(toForm(d), toForm(d), d), []);
  // a new VLAN ID for LuCI's network moves its interface with it
  const form = toForm(d);
  const moved = { ...form, vlans: form.vlans.map((v) => (v.key === 'cfg2' ? { ...v, vid: '33' } : v)) };
  const changes = saveChanges(moved, form, d);
  const next = after(src, changes);
  assert.equal(sectionOf(next.network, 'iot')?.['device'], 'br-lan.33');
  assert.equal(sectionOf(next.network, 'cfg2')?.['vlan'], '33');
  settled(vlanDataOf(next));
});

// ---- saving --------------------------------------------------------------------

test('a cameras network on LAN 3: the bridge filters, the LAN moves to br-lan.1, the network gets every part', () => {
  const src = flint();
  const d = vlanDataOf(src);
  const form = withNetwork(d, toForm(d), 'cameras', '30', ['lan3']);
  assert.deepEqual(formErrors(vlanFormSchema(d), form), {});
  const changes = saveChanges(form, toForm(d), d);
  const next = after(src, changes);
  const net = (name: string): Section | undefined => sectionOf(next.network, name);
  assert.equal(net('lan')?.['device'], 'br-lan.1');
  assert.equal(net('cfg030f15')?.['vlan_filtering'], '1');
  assert.deepEqual(net('vlan1')?.['ports'], ['lan1:u*', 'lan2:u*', 'lan4:u*', 'lan5:u*']);
  assert.deepEqual(net('vlan30')?.['ports'], ['lan3:u*']);
  assert.equal(net('vlan30')?.['local'], undefined);
  // its own bridge, with its VLAN's device as a port
  assert.deepEqual(
    net('net1_dev'),
    section('device', 'net1_dev', { name: 'br-net1', type: 'bridge', bridge_empty: '1', ports: ['br-lan.30'] }),
  );
  assert.deepEqual(net('net1')?.['ipaddr'], ['192.168.30.1/24']);
  assert.equal(net('net1')?.['device'], 'br-net1');
  // its pool: .100 to .249
  assert.deepEqual([sectionOf(next.dhcp, 'net1')?.['start'], sectionOf(next.dhcp, 'net1')?.['limit']], ['100', '150']);
  // cameras: no internet, the home network reaches them, DNS and DHCP of the router only
  const fw = (name: string): Section | undefined => sectionOf(next.firewall, name);
  assert.equal(fw('net1')?.['input'], 'REJECT');
  assert.equal(fw('net1_wan'), undefined);
  assert.deepEqual(fw('lan_net1'), section('forwarding', 'lan_net1', { src: 'lan', dest: 'net1' }));
  assert.equal(fw('net1_lan'), undefined);
  assert.equal(fw('net1_dns')?.['dest_port'], '53');
  assert.equal(fw('net1_dhcp')?.['dest_port'], '67');
  // no Wi-Fi for cameras, to start with
  assert.equal(next.wireless.filter((s) => s['.name'].startsWith('net1_')).length, 0);
  assert.deepEqual(
    sectionOf(next.milkflint, 'net1'),
    section('vlan_network', 'net1', { label: 'Cameras', kind: 'cameras', vid: '30' }),
  );
  const d2 = vlanDataOf(next);
  assert.deepEqual(l2(d2.l2.vlans), l2(form.vlans));
  // Wi-Fi never set up: a new password each load, the rest as saved
  const noKey = (nets: VlanForm['nets']): unknown =>
    nets.map((n) => ({
      ...n,
      wifi: {
        ...n.wifi,
        creds: { ...n.wifi.creds, key: '' },
        own: Object.fromEntries(Object.entries(n.wifi.own).map(([r, c]) => [r, { ...c, key: '' }])),
      },
    }));
  assert.deepEqual(noKey(toForm(d2).nets), noKey(form.nets));
  settled(d2);
});

test('a device section of the LAN’s VLAN device (its MTU, set in LuCI or on Interfaces & devices) isn’t taken for the bridge', () => {
  const src = flint();
  const d = vlanDataOf(src);
  const form = withNetwork(d, toForm(d), 'cameras', '30', ['lan3']);
  const next = after(src, saveChanges(form, toForm(d), d));
  const mtu = { ...next, network: [...next.network, section('device', 'cfg0mtu', { name: 'br-lan.1', mtu: '9000' })] };
  const d2 = vlanDataOf(mtu);
  assert.equal(d2.l2.bridge?.name, 'br-lan');
  assert.deepEqual(l2(d2.l2.vlans), l2(form.vlans));
  settled(d2);
});

test('back to one network: the bridge goes plain again, the LAN back on br-lan, the network off its VLAN', () => {
  const src = flint();
  const d = vlanDataOf(src);
  const next = after(src, saveChanges(withNetwork(d, toForm(d), 'devices', '20', ['lan3']), toForm(d), d));
  const d2 = vlanDataOf(next);
  const f2 = toForm(d2);
  const back = { ...f2, vlans: withPortView(f2.vlans, 'lan3', { mode: 'access', vlan: mainVlan(f2.vlans)?.key ?? '' }) };
  assert.equal(needsFiltering(back.vlans), false);
  assert.ok(saveWarnings(back, f2, d2).some((w) => w.startsWith('No port needs a VLAN any more')));
  const plain = after(next, saveChanges(back, f2, d2));
  assert.equal(sectionOf(plain.network, 'lan')?.['device'], 'br-lan');
  assert.equal(plain.network.filter((s) => s['.type'] === 'bridge-vlan').length, 0);
  assert.equal(sectionOf(plain.network, 'cfg030f15')?.['vlan_filtering'], undefined);
  assert.deepEqual(sectionOf(plain.network, 'cfg030f15')?.['ports'], PORTS);
  // the network stays, on Wi-Fi only, its VLAN ID kept for when it gets a port again
  assert.equal(sectionOf(plain.network, 'net1_dev')?.['ports'], undefined);
  assert.equal(sectionOf(plain.milkflint, 'net1')?.['vid'], '20');
  const d3 = vlanDataOf(plain);
  assert.equal(vlanOf(d3.l2.vlans, 'net1')?.vid, '20');
  settled(d3);
});

test('a guest network tagged on a trunk to an access point: br-guest takes br-lan.9, the first guest VLAN', () => {
  const src = flint({}, true);
  const d = vlanDataOf(src);
  // a guest network is a subnet like the others, with its VLAN (9) waiting for a port
  assert.equal(d.nets[0]?.id, 'guest');
  assert.deepEqual(d.nets[0].form.wifi.creds.ssid, 'Home-Guest');
  const form = toForm(d);
  const vlans = form.vlans;
  assert.equal(vlanOf(vlans, 'guest')?.vid, '9');
  const main = mainVlan(vlans)?.key ?? '';
  const trunk = withPortView(vlans, 'lan1', { mode: 'trunk', native: main, tagged: [vlanOf(vlans, 'guest')?.key ?? ''] });
  const changes = saveChanges({ ...form, vlans: trunk }, form, d);
  const next = after(src, changes);
  assert.deepEqual(sectionOf(next.network, 'guest_dev')?.['ports'], ['br-lan.9']);
  assert.deepEqual(sectionOf(next.network, 'vlan9')?.['ports'], ['lan1:t']);
  assert.deepEqual(sectionOf(next.network, 'vlan1')?.['ports'], ['lan1:u*', 'lan2:u*', 'lan3:u*', 'lan4:u*', 'lan5:u*']);
  // the guest network's own parts are the Guest Wi-Fi page's: untouched
  assert.deepEqual(sectionOf(next.network, 'guest'), sectionOf(src.network, 'guest'));
  assert.deepEqual(next.firewall, src.firewall);
  assert.deepEqual(next.wireless, src.wireless);
  const d2 = vlanDataOf(next);
  assert.deepEqual(vlanOf(d2.l2.vlans, 'guest')?.members, { lan1: { tagged: true, pvid: false } });
  // the switch side has nothing left to write (the guest network's own parts were made by an earlier Guest Wi-Fi)
  const l2Part = l2Wanted(d2.l2, toForm(d2).vlans, d2.l2.extraBridges, d2.present.network, d2.present.milkflint);
  assert.deepEqual(reconcile(l2Part.wanted, l2Part.owned, d2.present), []);
});

test('removing a network takes every part of it, a forwarding made in LuCI too, and its VLAN', () => {
  const src = flint();
  const d = vlanDataOf(src);
  let next = after(src, saveChanges(withNetwork(d, toForm(d), 'work', '40', ['lan5']), toForm(d), d));
  // the Firewall page let the home network reach it
  next = { ...next, firewall: [...next.firewall, section('forwarding', 'cfg77', { src: 'lan', dest: 'net1' })] };
  const d2 = vlanDataOf(next);
  assert.equal(d2.nets[0]?.form.fromLan, true);
  const f2 = toForm(d2);
  const gone: VlanForm = {
    nets: [],
    vlans: withPortView(
      f2.vlans.filter((v) => !(v.owner.kind === 'extra' && v.owner.id === 'net1')),
      'lan5',
      { mode: 'access', vlan: mainVlan(f2.vlans)?.key ?? '' },
    ),
  };
  assert.ok(saveWarnings(gone, f2, d2).some((w) => w.startsWith('Work goes')));
  const plain = after(next, saveChanges(gone, f2, d2));
  for (const [config, sections] of Object.entries({
    network: plain.network,
    dhcp: plain.dhcp,
    firewall: plain.firewall,
    wireless: plain.wireless,
    milkflint: plain.milkflint,
  })) {
    const left = sections.filter(
      (s) =>
        s['.name'].includes('net1') || Object.values(s).some((v) => v === 'net1' || (Array.isArray(v) && v.includes('net1'))),
    );
    assert.deepEqual(left, [], `${config} keeps nothing of it`);
  }
  assert.equal(sectionOf(plain.network, 'lan')?.['device'], 'br-lan');
});

test('a power cut after the DHCP file lands: the next save reuses the pool and Remove leaves nothing behind', () => {
  const src = flint();
  const d = vlanDataOf(src);
  const first = withNetwork(d, toForm(d), 'devices', '60', []);
  first.nets = first.nets.map((n) => ({ ...n, ipv6: true, dns: '9.9.9.9', dhcp: false }));
  const cut = after(
    src,
    saveChanges(first, toForm(d), d).filter((c) => c.config === 'dhcp'),
  );
  assert.equal(sectionOf(cut.dhcp, 'net1')?.['ra'], 'server');
  const retry = vlanDataOf(cut);
  assert.deepEqual(retry.nets, []);
  assert.equal(retry.freeIds[0], 'net1');
  const cameras = withNetwork(retry, toForm(retry), 'cameras', '30', []);
  const saved = after(cut, saveChanges(cameras, toForm(retry), retry));
  assert.deepEqual(saved.dhcp, after(src, saveChanges(cameras, toForm(d), d)).dhcp);
  const loaded = vlanDataOf(saved);
  settled(loaded);
  const form = toForm(loaded);
  const removed = after(saved, saveChanges(withoutNetwork(form, 'net1'), form, loaded));
  assert.deepEqual(removed.dhcp, src.dhcp);
  assert.deepEqual(vlanDataOf(removed).freeIds, d.freeIds);
});

test('a named pool, zone, bridge or interface from LuCI keeps its subnet name even without a label', () => {
  const src = flint();
  src.dhcp.push(
    section('dhcp', 'net1', { interface: 'net1', start: '100', limit: '150', leasetime: '12h' }),
    section('dhcp', 'net2', { interface: 'other', mf_subnet: 'net2' }),
    section('host', 'net3', { interface: 'net3', mf_subnet: 'net3' }),
    section('dhcp', 'cfg123', { interface: 'net4' }),
  );
  src.firewall.push(section('zone', 'cfg456', { name: 'net5', network: ['net6'] }));
  src.network.push(section('device', 'cfg789', { type: 'bridge', name: 'br-net7' }));
  const d = vlanDataOf(src);
  assert.deepEqual(d.freeIds, ['net8']);
  const next = after(src, saveChanges(withNetwork(d, toForm(d), 'devices', '60', []), toForm(d), d));
  for (const config of ['network', 'dhcp', 'firewall'] as const) {
    for (const s of src[config]) assert.deepEqual(sectionOf(next[config], s['.name']), s);
  }
});

test('a VLAN network’s Wi-Fi: an access point per band on its own network, isolated for work', () => {
  const src = flint();
  const d = vlanDataOf(src);
  const form = withNetwork(d, toForm(d), 'work', '40', []);
  const f = form.nets[0];
  assert.ok(f !== undefined);
  assert.equal(f.wifi.enabled, true);
  assert.equal(f.wifi.creds.ssid, 'Home-Work');
  // no ports: no VLAN on the switch, the bridge stays plain
  assert.equal(needsFiltering(form.vlans), false);
  const next = after(src, saveChanges(form, toForm(d), d));
  assert.equal(sectionOf(next.network, 'lan')?.['device'], 'br-lan');
  const ap = sectionOf(next.wireless, 'net1_radio1');
  assert.deepEqual(
    [ap?.['network'], ap?.['ssid'], ap?.['isolate'], ap?.['bridge_isolate'], ap?.['dtim_period'], ap?.['disabled']],
    [['net1'], 'Home-Work', '1', '1', '1', '0'],
  );
  assert.equal(sectionOf(next.firewall, 'net1_wan')?.['dest'], 'wan');
  // Wi-Fi off: the access points stop, their name and password kept
  const d2 = vlanDataOf(next);
  const f2 = toForm(d2);
  const off = { ...f2, nets: f2.nets.map((n) => ({ ...n, wifi: { ...n.wifi, enabled: false } })) };
  const next2 = after(next, saveChanges(off, f2, d2));
  assert.equal(sectionOf(next2.wireless, 'net1_radio1')?.['disabled'], '1');
  assert.equal(sectionOf(next2.wireless, 'net1_radio1')?.['ssid'], 'Home-Work');
  settled(vlanDataOf(next2));
});

test('internet access: three modes, and the upstream block as a rule before the forwarding', () => {
  const src = flint();
  const d = vlanDataOf(src);
  const form = withNetwork(d, toForm(d), 'devices', '20', ['lan2']);
  const blocked = { ...form, nets: form.nets.map((n) => ({ ...n, internet: 'no-upstream' as const, ipv6: true })) };
  const next = after(src, saveChanges(blocked, toForm(d), d));
  const rule = sectionOf(next.firewall, 'net1_upstream');
  assert.deepEqual([rule?.['src'], rule?.['dest'], rule?.['target']], ['net1', 'wan', 'REJECT']);
  assert.deepEqual(rule?.['dest_ip'], ['10.0.0.0/8', '172.16.0.0/12', '192.168.0.0/16', '169.254.0.0/16']);
  assert.equal(sectionOf(next.firewall, 'net1_wan')?.['dest'], 'wan');
  // IPv6 needs its router messages and DHCPv6 through the zone's REJECT
  assert.equal(sectionOf(next.network, 'net1')?.['ip6assign'], '64');
  assert.equal(sectionOf(next.dhcp, 'net1')?.['ra'], 'server');
  assert.equal(sectionOf(next.firewall, 'net1_icmpv6')?.['family'], 'ipv6');
  assert.equal(sectionOf(next.firewall, 'net1_dhcpv6')?.['dest_port'], '547');
  const d2 = vlanDataOf(next);
  assert.equal(d2.nets[0]?.form.internet, 'no-upstream');
  settled(d2);
  // the router's own pages: the zone accepts, the DNS and DHCP rules go
  const f2 = toForm(d2);
  const open = { ...f2, nets: f2.nets.map((n) => ({ ...n, router: true, internet: 'none' as const })) };
  const next2 = after(next, saveChanges(open, f2, d2));
  assert.equal(sectionOf(next2.firewall, 'net1')?.['input'], 'ACCEPT');
  assert.equal(sectionOf(next2.firewall, 'net1_dns'), undefined);
  assert.equal(sectionOf(next2.firewall, 'net1_wan'), undefined);
  assert.equal(sectionOf(next2.firewall, 'net1_upstream'), undefined);
  settled(vlanDataOf(next2));
});

test('DNS servers for a network’s devices keep LuCI’s other DHCP options', () => {
  const src = flint();
  const d = vlanDataOf(src);
  const form = withNetwork(d, toForm(d), 'custom', '50', ['lan4']);
  const withDns = { ...form, nets: form.nets.map((n) => ({ ...n, dns: '9.9.9.9, 149.112.112.112' })) };
  let next = after(src, saveChanges(withDns, toForm(d), d));
  assert.deepEqual(sectionOf(next.dhcp, 'net1')?.['dhcp_option'], ['6,9.9.9.9,149.112.112.112']);
  next = {
    ...next,
    dhcp: next.dhcp.map((s) =>
      s['.name'] === 'net1'
        ? section('dhcp', 'net1', { ...dhcpValues(s), dhcp_option: ['42,192.168.50.1', '6,9.9.9.9,149.112.112.112'] })
        : s,
    ),
  };
  const d2 = vlanDataOf(next);
  assert.equal(d2.nets[0]?.form.dns, '9.9.9.9, 149.112.112.112');
  const f2 = toForm(d2);
  const cleared = { ...f2, nets: f2.nets.map((n) => ({ ...n, dns: '' })) };
  const next2 = after(next, saveChanges(cleared, f2, d2));
  assert.deepEqual(sectionOf(next2.dhcp, 'net1')?.['dhcp_option'], ['42,192.168.50.1']);
});

test('a pass-through VLAN only passes frames between its ports, with its label kept', () => {
  const src = flint();
  const d = vlanDataOf(src);
  const form = toForm(d);
  let vlans = [...form.vlans, { ...passThrough(form.vlans), label: 'TV' }];
  const key = vlans.at(-1)?.key ?? '';
  vlans = withPortView(vlans, 'lan4', { mode: 'trunk', native: mainVlan(vlans)?.key, tagged: [key] });
  vlans = withPortView(vlans, 'lan5', { mode: 'access', vlan: key });
  const next = after(src, saveChanges({ ...form, vlans }, form, d));
  assert.deepEqual(
    sectionOf(next.network, 'vlan100'),
    section('bridge-vlan', 'vlan100', { device: 'br-lan', vlan: '100', ports: ['lan4:t', 'lan5:u*'], local: '0' }),
  );
  assert.deepEqual(sectionOf(next.milkflint, 'vlan100'), section('vlan', 'vlan100', { label: 'TV' }));
  const d2 = vlanDataOf(next);
  assert.equal(d2.l2.vlans.find((v) => v.vid === '100')?.label, 'TV');
  settled(d2);
});

// ---- checks and warnings -----------------------------------------------------

test('checks: VLAN IDs 1 to 4094 and one each, the main network keeps a way in, addresses clear of the LAN', () => {
  const d = vlanDataOf(flint({ wireless: [] }));
  const form = withNetwork(d, toForm(d), 'cameras', '30', []);
  const twice = { ...form, vlans: form.vlans.map((v) => (v.owner.kind === 'extra' ? { ...v, vid: '1' } : v)) };
  assert.equal(formErrors(vlanFormSchema(d), twice)['vlans[1].vid'], 'VLAN 1 is taken: pick another.');
  const big = { ...form, vlans: form.vlans.map((v) => (v.owner.kind === 'extra' ? { ...v, vid: '4095' } : v)) };
  assert.equal(formErrors(vlanFormSchema(d), big)['vlans[1].vid'], 'A number from 1 to 4094.');
  // every port off the main network, and no Wi-Fi on it
  let vlans = form.vlans;
  for (const p of PORTS) vlans = withPortView(vlans, p, { mode: 'access', vlan: netKey('net1') });
  assert.match(formErrors(vlanFormSchema(d), { ...form, vlans })['vlans[0].members'] ?? '', /^Keep at least one port/);
  const clash = { ...form, nets: form.nets.map((n) => ({ ...n, ipaddr: '192.168.1.254' })) };
  assert.equal(formErrors(vlanFormSchema(d), clash)['nets[0].ipaddr'], 'Your main network uses that range: pick another.');
  const pool = { ...form, nets: form.nets.map((n) => ({ ...n, dhcpFrom: '192.168.30.200', dhcpTo: '192.168.30.20' })) };
  assert.equal(formErrors(vlanFormSchema(d), pool)['nets[0].dhcpTo'], 'The last address comes after the first.');
  assert.deepEqual(poolOptions({ ipaddr: '10.20.0.1', prefix: '16', dhcpFrom: '10.20.1.0', dhcpTo: '10.20.4.255' }), {
    start: '256',
    limit: '1024',
  });
});

test('warnings: the LAN moving onto VLAN 1, and the ports whose devices lose this page', () => {
  const d = vlanDataOf(flint());
  const form = withNetwork(d, toForm(d), 'cameras', '30', ['lan3', 'lan4']);
  assert.ok(l2Changed(form, toForm(d)));
  assert.deepEqual(saveWarnings(form, toForm(d), d), [
    'Your main network moves onto VLAN 1 (br-lan.1): everything on it reconnects within a few seconds.',
    'LAN 3 and LAN 4 leave the main network: a computer plugged in there loses this page.',
  ]);
});

// ---- set up in LuCI, or by hand ------------------------------------------------

/** The Flint with net1 made outside the page: its interface and DHCP as given. */
function withLuciNet(iface: Record<string, string | string[]>, dhcp: Record<string, string | string[]> = {}): VlanSources {
  const src = flint();
  return {
    ...src,
    network: [
      ...src.network,
      section('device', 'net1_dev', { name: 'br-net1', type: 'bridge', bridge_empty: '1' }),
      section('interface', 'net1', { device: 'br-net1', ...iface }),
    ],
    dhcp: [...src.dhcp, section('dhcp', 'net1', { interface: 'net1', start: '100', limit: '150', leasetime: '12h', ...dhcp })],
    milkflint: [section('vlan_network', 'net1', { label: 'X', kind: 'custom', vid: '50' })],
  };
}

/** The changes a label edit of net1 makes. */
function relabel(src: VlanSources): Change[] {
  const d = vlanDataOf(src);
  const f = toForm(d);
  return saveChanges({ ...f, nets: f.nets.map((n) => ({ ...n, label: 'Y' })) }, f, d);
}

const touches = (changes: readonly Change[], config: string, section: string): Change[] =>
  changes.filter((c) => c.config === config && 'section' in c && c.section === section);

test('an address LuCI set (another protocol, two addresses) is left as it is by a save', () => {
  for (const iface of [{ proto: 'static', ipaddr: ['192.168.30.1/24', '192.168.31.1/24'] }, { proto: 'dhcp' }]) {
    const changes = touches(relabel(withLuciNet(iface)), 'network', 'net1');
    assert.deepEqual(changes, [], `${iface.proto}: nothing of its interface changes`);
  }
});

test('IPv6 as LuCI set it (relay) stays until the page’s switch changes; a new network with IPv6 gets the server', () => {
  const relay = withLuciNet({ proto: 'static', ipaddr: ['192.168.30.1/24'] }, { ra: 'relay', dhcpv6: 'relay' });
  assert.deepEqual(touches(relabel(relay), 'dhcp', 'net1'), []);

  const d = vlanDataOf(flint());
  const form = withNetwork(d, toForm(d), 'custom', '50', []);
  const on = { ...form, nets: form.nets.map((n) => ({ ...n, ipv6: true })) };
  const next = after(flint(), saveChanges(on, toForm(d), d));
  const pool = sectionOf(next.dhcp, 'net1');
  assert.equal(pool?.['ra'], 'server');
  assert.equal(pool['dhcpv6'], 'server');
  settled(vlanDataOf(next));
});

test('an address with a netmask (OpenWrt’s own style) is read at its size and kept in that style', () => {
  const src = withLuciNet({ proto: 'static', ipaddr: '10.20.0.1', netmask: '255.255.0.0' });
  const d = vlanDataOf(src);
  assert.equal(d.nets[0]?.form.prefix, '16');
  assert.deepEqual(touches(relabel(src), 'network', 'net1'), [], 'a label edit leaves it be');
  // a new size: written the same way
  const f = toForm(d);
  const bigger = { ...f, nets: f.nets.map((n) => withAddress(n, { prefix: '24' })) };
  const next = after(src, saveChanges(bigger, f, d));
  assert.equal(sectionOf(next.network, 'net1')?.['ipaddr'], '10.20.0.1');
  assert.equal(sectionOf(next.network, 'net1')?.['netmask'], '255.255.255.0');
  settled(vlanDataOf(next));
});

test('the LAN at 192.168.0.1 with netmask 255.255.0.0 covers 192.168.30.1: a network there is refused, a new one goes elsewhere', () => {
  const src = flint({
    network: flint().network.map((s) =>
      s['.name'] === 'lan'
        ? section('interface', 'lan', { device: 'br-lan', proto: 'static', ipaddr: '192.168.0.1', netmask: '255.255.0.0' })
        : s,
    ),
  });
  const d = vlanDataOf(src);
  const form = withNetwork(d, toForm(d), 'cameras', '30', ['lan3']);
  assert.ok(!(form.nets[0]?.ipaddr ?? '').startsWith('192.168.'), `${form.nets[0]?.ipaddr ?? ''} is outside the LAN`);
  const inside = { ...form, nets: form.nets.map((n) => withAddress(n, { ipaddr: '192.168.30.1' })) };
  assert.ok(formErrors(vlanFormSchema(d), inside)['nets[0].ipaddr'] !== undefined);
});

test('LuCI’s VLAN filtering box ticked with no VLANs is one network: every port stays the LAN’s', () => {
  const src = flint({
    network: flint().network.map((s) =>
      s['.name'] === 'cfg030f15'
        ? section('device', 'cfg030f15', { name: 'br-lan', type: 'bridge', ports: [...PORTS], vlan_filtering: '1' })
        : s,
    ),
  });
  const d = vlanDataOf(src);
  assert.equal(d.l2.bridge?.filtering, false);
  assert.deepEqual(Object.keys(mainVlan(d.l2.vlans)?.members ?? {}), PORTS);
  // a Wi-Fi-only network keeps every port on the bridge
  const wifiOnly = after(src, saveChanges(withNetwork(d, toForm(d), 'work', '40', []), toForm(d), d));
  assert.deepEqual(sectionOf(wifiOnly.network, 'cfg030f15')?.['ports'], PORTS);
  // a port given to a network leaves the others on the LAN's VLAN
  const cams = after(src, saveChanges(withNetwork(d, toForm(d), 'cameras', '30', ['lan3']), toForm(d), d));
  assert.deepEqual(sectionOf(cams.network, 'vlan1')?.['ports'], ['lan1:u*', 'lan2:u*', 'lan4:u*', 'lan5:u*']);
  assert.deepEqual(sectionOf(cams.network, 'cfg030f15')?.['ports'], PORTS);
});

test('a VLAN ID with a leading zero is refused: 030 would be VLAN 30 a second time', () => {
  const d = vlanDataOf(flint());
  let form = withNetwork(d, toForm(d), 'cameras', '30', ['lan3']);
  form = withNetwork(d, form, 'work', '40', ['lan4']);
  const twice = {
    ...form,
    vlans: form.vlans.map((v) => (v.owner.kind === 'extra' && v.owner.id === 'net2' ? { ...v, vid: '030' } : v)),
  };
  const errors = formErrors(vlanFormSchema(d), twice);
  assert.equal(
    Object.values(errors).find((e) => e?.includes('leading zero') === true),
    'Without the leading zero: 30.',
  );
});

test('the table’s new VLANs keep keys of their own after one is deleted', () => {
  const d = vlanDataOf(flint());
  let form = toForm(d);
  const add = (): void => {
    form = { ...form, vlans: [...form.vlans, passThrough(form.vlans)] };
  };
  add();
  add();
  form = withoutVlan(form, 'new:1');
  add();
  const keys = form.vlans.map((v) => v.key);
  assert.equal(new Set(keys).size, keys.length, keys.join(' '));
});

test('another network on the LAN’s device (LuCI’s lan6) moves to br-lan.1 with it, and back', () => {
  const src = flint({ network: [...flint().network, section('interface', 'lan6', { device: 'br-lan', proto: 'dhcpv6' })] });
  const d = vlanDataOf(src);
  const next = after(src, saveChanges(withNetwork(d, toForm(d), 'cameras', '30', ['lan3']), toForm(d), d));
  assert.equal(sectionOf(next.network, 'lan6')?.['device'], 'br-lan.1');
  const d2 = vlanDataOf(next);
  const f2 = toForm(d2);
  const plain = after(next, saveChanges(withoutNetwork(f2, 'net1'), f2, d2));
  assert.equal(sectionOf(plain.network, 'lan6')?.['device'], 'br-lan');
  assert.equal(sectionOf(plain.network, 'lan')?.['device'], 'br-lan');
});

test('a section LuCI made under a name the page wants, of another type, is neither written nor deleted', () => {
  const src = flint({ network: [...flint().network, section('interface', 'net1_dev', { proto: 'none' })] });
  const d = vlanDataOf(src);
  const changes = saveChanges(withNetwork(d, toForm(d), 'work', '40', []), toForm(d), d);
  assert.deepEqual(touches(changes, 'network', 'net1_dev'), []);
});

test('a firewall that forwards everything by default is noticed: a network’s limits can’t hold there', () => {
  assert.equal(vlanDataOf(flint()).ctx.forwardAll, false);
  const open = flint({
    firewall: flint().firewall.map((s) =>
      s['.type'] === 'defaults' ? section('defaults', s['.name'], { input: 'REJECT', output: 'ACCEPT', forward: 'ACCEPT' }) : s,
    ),
  });
  assert.equal(vlanDataOf(open).ctx.forwardAll, true);
});

test('the DHCP pool moves with the router’s address, and to the default when it no longer fits', () => {
  const d = vlanDataOf(flint());
  const f = withNetwork(d, toForm(d), 'cameras', '30', []).nets[0];
  assert.ok(f !== undefined);
  assert.deepEqual([f.dhcpFrom, f.dhcpTo], ['192.168.30.100', '192.168.30.249']);
  const moved = withAddress(f, { ipaddr: '10.0.5.1' });
  assert.deepEqual([moved.dhcpFrom, moved.dhcpTo], ['10.0.5.100', '10.0.5.249']);
  // half typed: the pool waits
  const typing = withAddress(f, { ipaddr: '10.0.' });
  assert.deepEqual([typing.dhcpFrom, typing.dhcpTo], [f.dhcpFrom, f.dhcpTo]);
  // a /16's pool past .255 into a /24: the default
  const wide = { ...withAddress(f, { prefix: '16' }), dhcpFrom: '192.168.0.100', dhcpTo: '192.168.3.200' };
  const narrow = withAddress(wide, { prefix: '24' });
  assert.deepEqual([narrow.dhcpFrom, narrow.dhcpTo], ['192.168.30.100', '192.168.30.249']);
});

// ---- VLANs set up in LuCI or by hand, read as netifd runs them ------------------

/** A Flint 2 whose br-lan filters: `vlans` are its bridge-vlan sections' options, `more` anything else in network. */
function filtering(vlans: Record<string, Record<string, string | string[]>>, more: Section[] = [], ports = PORTS): VlanSources {
  const base = flint();
  const keep = base.network.filter((s) => !['cfg030f15', 'lan'].includes(s['.name']));
  return {
    ...base,
    network: [
      section('device', 'cfg030f15', { name: 'br-lan', type: 'bridge', ports: [...ports], vlan_filtering: '1' }),
      ...Object.entries(vlans).map(([name, v]) => section('bridge-vlan', name, { device: 'br-lan', ...v })),
      section('interface', 'lan', { device: 'br-lan.1', proto: 'static', ipaddr: ['192.168.1.1/24'] }),
      ...keep,
      ...more,
    ],
  };
}

/** The sources after VLAN `key` gets the ID `vid` on the page. */
function renumbered(src: VlanSources, key: string, vid: string): VlanSources {
  const d = vlanDataOf(src);
  const form = toForm(d);
  return after(src, saveChanges({ ...form, vlans: form.vlans.map((v) => (v.key === key ? { ...v, vid } : v)) }, form, d));
}

test('ports with no flags, as OpenWrt’s own set-up writes them, are untagged and primary', () => {
  const src = filtering({
    a: { vlan: '1', ports: ['lan1', 'lan2:u', 'lan3'] },
    b: { vlan: '20', ports: ['lan4', 'lan3:t', 'lan5'] },
  });
  const d = vlanDataOf(src);
  assert.deepEqual(portView('lan1', d.l2.vlans), { mode: 'access', vlan: 'a' });
  assert.deepEqual(portView('lan2', d.l2.vlans), { mode: 'access', vlan: 'a' });
  assert.deepEqual(portView('lan3', d.l2.vlans), { mode: 'trunk', native: 'a', tagged: ['b'] });
  assert.deepEqual(portView('lan4', d.l2.vlans), { mode: 'access', vlan: 'b' });
  // read in its own words, nothing is rewritten until something changes
  assert.deepEqual(saveChanges(toForm(d), toForm(d), d), []);
});

test('a port’s primary VLAN is netifd’s: the last one marked, else the first untagged by ID', () => {
  const src = filtering({
    c: { vlan: '30', ports: ['lan1', 'lan2:u*', 'lan3:t'] },
    a: { vlan: '1', ports: ['lan1', 'lan2:u*', 'lan3:t', 'lan5'] },
    b: { vlan: '20', ports: ['lan1', 'lan2', 'lan5:t*'] },
  });
  const primary = (port: string): string[] =>
    vlanDataOf(src)
      .l2.vlans.filter((v) => v.members[port]?.pvid === true)
      .map((v) => v.vid);
  assert.deepEqual(primary('lan1'), ['1']);
  assert.deepEqual(primary('lan2'), ['30']);
  assert.deepEqual(primary('lan3'), []);
  assert.deepEqual(primary('lan5'), ['20']);
});

test('a new VLAN ID takes everything on the VLAN with it: IPv6 half, another bridge, the device’s own settings', () => {
  const src = filtering({ a: { vlan: '1', ports: ['lan1:u*'] }, b: { vlan: '50', ports: ['lan4:u*'] } }, [
    section('interface', 'iot6', { device: 'br-lan.50', proto: 'dhcpv6' }),
    section('interface', 'iot', { device: 'br-lan.50', proto: 'static', ipaddr: ['192.168.50.1/24'] }),
    section('device', 'iot_dev', { name: 'br-lan.50', mtu: '1400' }),
    section('device', 'lab_dev', { name: 'br-lab', type: 'bridge', ports: ['eth9', 'br-lan.50'] }),
  ]);
  // the network with an address is the VLAN's, whichever comes first
  assert.deepEqual(vlanDataOf(src).l2.vlans.find((v) => v.key === 'b')?.owner, { kind: 'iface', name: 'iot' });
  const next = renumbered(src, 'b', '60').network;
  assert.equal(sectionOf(next, 'b')?.['vlan'], '60');
  assert.equal(sectionOf(next, 'iot')?.['device'], 'br-lan.60');
  assert.equal(sectionOf(next, 'iot6')?.['device'], 'br-lan.60');
  assert.equal(sectionOf(next, 'iot_dev')?.['name'], 'br-lan.60');
  assert.equal(sectionOf(next, 'iot_dev')?.['mtu'], '1400');
  assert.deepEqual(sectionOf(next, 'lab_dev')?.['ports'], ['eth9', 'br-lan.60']);
});

test('two VLANs trading IDs each keep their own network', () => {
  const src = filtering(
    { a: { vlan: '1', ports: ['lan1:u*'] }, b: { vlan: '20', ports: ['lan2:u*'] }, c: { vlan: '30', ports: ['lan3:u*'] } },
    [
      section('interface', 'iot', { device: 'br-lan.20', proto: 'static', ipaddr: ['192.168.20.1/24'] }),
      section('interface', 'cams', { device: 'br-lan.30', proto: 'static', ipaddr: ['192.168.30.1/24'] }),
    ],
  );
  const d = vlanDataOf(src);
  const form = toForm(d);
  const swap: Record<string, string> = { b: '30', c: '20' };
  const next = after(src, saveChanges({ ...form, vlans: form.vlans.map((v) => ({ ...v, vid: swap[v.key] ?? v.vid })) }, form, d));
  assert.equal(sectionOf(next.network, 'iot')?.['device'], 'br-lan.30');
  assert.equal(sectionOf(next.network, 'cams')?.['device'], 'br-lan.20');
});

test('LuCI’s network on a bridge of its own with br-lan.50 in it is on VLAN 50, with that VLAN’s ports', () => {
  const src = filtering({ a: { vlan: '1', ports: ['lan1:u*', 'lan5:u*'] }, b: { vlan: '50', ports: ['lan4:u*', 'lan5:t'] } }, [
    section('device', 'iot_dev', { name: 'br-iot', type: 'bridge', ports: ['br-lan.50', 'eth9'] }),
    section('interface', 'iot', { device: 'br-iot', proto: 'static', ipaddr: ['192.168.50.1/24'] }),
  ]);
  const d = vlanDataOf(src);
  assert.deepEqual(d.l2.vlans.find((v) => v.key === 'b')?.owner, { kind: 'iface', name: 'iot' });
  assert.deepEqual([d.luci[0]?.vlanKey, d.luci[0]?.ports], ['b', ['eth9']]);
  // its interface stays on its bridge; the bridge's port follows the ID
  const next = renumbered(src, 'b', '51').network;
  assert.equal(sectionOf(next, 'iot')?.['device'], 'br-iot');
  assert.deepEqual(sectionOf(next, 'iot_dev')?.['ports'], ['br-lan.51', 'eth9']);
});

test('the internet port shows once it’s in the bridge, by its name, and not before', () => {
  const vlans = { a: { vlan: '1', ports: ['lan1:u*'] }, tv: { vlan: '100', ports: ['eth1:t', 'lan5:u*'], local: '0' } };
  const inBridge = vlanDataOf(filtering(vlans, [], [...PORTS, 'eth1'])).l2;
  assert.deepEqual(inBridge.ports.at(-1), { device: 'eth1', label: 'WAN' });
  assert.deepEqual(portView('eth1', inBridge.vlans), { mode: 'trunk', native: undefined, tagged: ['tv'] });
  assert.ok(!vlanDataOf(flint()).l2.ports.some((p) => p.device === 'eth1'));
});

test('a VLAN named by its alias is that VLAN', () => {
  const src = filtering(
    { a: { vlan: '1', ports: ['lan1:u*'], alias: ['home'] }, b: { vlan: '50', ports: ['lan4:u*'], alias: ['iot'] } },
    [section('interface', 'things', { device: 'br-lan.iot', proto: 'static', ipaddr: ['192.168.50.1/24'] })],
  );
  const lan = sectionOf(src.network, 'lan');
  if (lan !== undefined) lan['device'] = 'br-lan.home';
  const d = vlanDataOf(src);
  assert.equal(mainVlan(d.l2.vlans)?.key, 'a');
  assert.deepEqual(d.l2.vlans.find((v) => v.key === 'b')?.owner, { kind: 'iface', name: 'things' });
  assert.equal(d.luci[0]?.vlanKey, 'b');
});

test('a VLAN LuCI has with no port on it survives a save of another', () => {
  const src = filtering({
    a: { vlan: '1', ports: ['lan1:u*'] },
    b: { vlan: '40' },
    c: { vlan: '50', ports: ['lan4:t'], local: '0' },
  });
  assert.equal(sectionOf(renumbered(src, 'c', '51').network, 'b')?.['vlan'], '40');
  // one emptied here goes, as before
  const d = vlanDataOf(src);
  const form = toForm(d);
  const emptied = { ...form, vlans: form.vlans.map((v) => (v.key === 'c' ? { ...v, members: {} } : v)) };
  const vlan1 = emptied.vlans.map((v) => (v.key === 'a' ? { ...v, vid: '2' } : v));
  assert.equal(sectionOf(after(src, saveChanges({ ...emptied, vlans: vlan1 }, form, d)).network, 'c'), undefined);
});

test('removing a subnet takes its extra Wi-Fi passwords, and says so', () => {
  const src = flint();
  const d = vlanDataOf(src);
  const added = after(src, saveChanges(withNetwork(d, toForm(d), 'cameras', '30', []), toForm(d), d));
  const both = ['default_radio0', 'default_radio1'];
  added.wireless = [
    ...added.wireless,
    section('wifi-vlan', 'ppsk_net1_1', { iface: both, name: 'net1', vid: '1', network: ['net1'] }),
    section('wifi-station', 'ppsk_net1_2', { iface: both, vid: '1', key: 'camera password' }),
  ];
  const d2 = vlanDataOf(added);
  const without = withoutNetwork(toForm(d2), 'net1');
  assert.equal(saveWarnings(without, toForm(d2), d2).filter((w) => w.includes('extra Wi-Fi passwords')).length, 1);
  const gone = after(added, saveChanges(without, toForm(d2), d2));
  assert.deepEqual(
    gone.wireless.filter((s) => s['.type'] === 'wifi-vlan' || s['.type'] === 'wifi-station'),
    [],
  );
});

test('removing a subnet also deletes firewall NAT rules, static routes, outbound policy rules and stale Tailscale blocks', () => {
  const src = flint();
  const d = vlanDataOf(src);
  const added = after(src, saveChanges(withNetwork(d, toForm(d), 'cameras', '30', ['lan3']), toForm(d), d));
  added.firewall = [
    ...added.firewall,
    section('nat', 'cam_nat', { name: 'Cam NAT', src: 'net1', target: 'MASQUERADE' }),
    section('nat', 'tailscale_nat', { name: 'Tailscale: ipv4', src: '*', src_ip: '100.64.0.0/10', target: 'MASQUERADE' }),
    section('nat', 'tailscale_nat6', { name: 'Tailscale: ipv6', src: '*', src_ip: 'fd7a:115c:a1e0::/48', target: 'MASQUERADE' }),
  ];
  added.network = [
    ...added.network,
    section('route', 'cam_route', { interface: 'net1', target: '10.30.0.0/24', gateway: '192.168.30.254' }),
    section('route6', 'cam_route6', { interface: 'net1', target: 'fd30::/64', gateway: 'fd30::254' }),
    section('rule', 'cam_out_rule', { out: 'net1', lookup: 'main' }),
    section('rule', 'tailscale_rest', { goto: '5300', priority: '5250' }),
    section('rule6', 'tailscale_rest6', { goto: '5300', priority: '5250' }),
  ];
  added.milkflint = [
    ...added.milkflint,
    section('tailscale', 'tailscale', {
      enabled: '1',
      share: '1',
      share_net: ['net1'],
      reach: '1',
      reach_net: ['net1'],
      use_exit: '1',
      exit_net: ['net1'],
      exit_router: '0',
      offer_exit: '0',
    }),
  ];
  const d2 = vlanDataOf(added);
  const gone = after(added, saveChanges(withoutNetwork(toForm(d2), 'net1'), toForm(d2), d2));
  assert.equal(sectionOf(gone.firewall, 'cam_nat'), undefined);
  assert.equal(sectionOf(gone.firewall, 'tailscale_nat'), undefined);
  assert.equal(sectionOf(gone.firewall, 'tailscale_nat6'), undefined);
  assert.equal(sectionOf(gone.network, 'cam_route'), undefined);
  assert.equal(sectionOf(gone.network, 'cam_route6'), undefined);
  assert.equal(sectionOf(gone.network, 'cam_out_rule'), undefined);
  assert.equal(sectionOf(gone.network, 'tailscale_rest'), undefined);
  assert.equal(sectionOf(gone.network, 'tailscale_rest6'), undefined);
  const ts = sectionOf(gone.milkflint, 'tailscale');
  assert.equal(ts?.['share'], '0');
  assert.equal(ts['reach'], '0');
  assert.equal(ts['use_exit'], '0');
});

test('adding a guest network after Device control enabled Guest Wi-Fi blocking creates its guest rules', () => {
  const src = flint();
  src.milkflint = [section('person', 'devctl_s4m0', { name: 'Sam', device: ['aa:00:00:00:00:01'], guest: '1' })];
  src.firewall = [
    ...src.firewall,
    section('rule', 'devctl_s4m0_w1', {
      name: 'Sam: Bedtime',
      src: '*',
      dest: '*',
      src_mac: ['aa:00:00:00:00:01'],
      ipset: '!devctl_extra',
      proto: ['all'],
      target: 'REJECT',
      start_time: '21:00:00',
      stop_time: '23:59:59',
    }),
    section('rule', 'devctl_s4m0_w1_am', {
      name: 'Sam: Bedtime (morning)',
      src: '*',
      dest: '*',
      src_mac: ['aa:00:00:00:00:01'],
      ipset: '!devctl_extra',
      proto: ['all'],
      target: 'REJECT',
      start_time: '00:00:00',
      stop_time: '07:00:00',
    }),
  ];
  const d = vlanDataOf(src);
  const next = after(src, saveChanges(withNetwork(d, toForm(d), 'visitors', '9', []), toForm(d), d));
  const eve = sectionOf(next.firewall, 'devctl_s4m0_w1_guest');
  const am = sectionOf(next.firewall, 'devctl_s4m0_w1_guest_am');
  assert.equal(eve?.['src'], 'guest');
  assert.equal(eve['start_time'], '21:00:00');
  assert.equal(am?.['src'], 'guest');
  assert.equal(am['stop_time'], '07:00:00');
});

test('a subnet with extra passwords and its own Wi-Fi off: kept apart or not as last chosen, and shown so', () => {
  const src = flint();
  const d0 = vlanDataOf(src);
  const router = after(src, saveChanges(withNetwork(d0, toForm(d0), 'cameras', '30', ['lan3']), toForm(d0), d0));
  const ifaces = ['default_radio0', 'default_radio1'];
  router.wireless.push(
    section('wifi-vlan', 'ppsk_net1_1', { iface: ifaces, name: 'net1', vid: '1', network: ['net1'], bridge_isolate: '1' }),
    section('wifi-station', 'ppsk_net1_2', { iface: ifaces, vid: '1', key: 'camera-secret' }),
  );
  const saved = (from: typeof router, wifi: Partial<VnetForm['wifi']>) => {
    const d = vlanDataOf(from);
    const f = toForm(d);
    const nets = f.nets.map((n) => (n.id === 'net1' ? { ...n, wifi: { ...n.wifi, ...wifi } } : n));
    return after(from, saveChanges({ ...f, nets }, f, d));
  };
  const apart = (from: typeof router) => [
    sectionOf(from.wireless, 'ppsk_net1_1')?.['bridge_isolate'],
    toForm(vlanDataOf(from)).nets.find((n) => n.id === 'net1')?.wifi.isolate,
  ];
  assert.deepEqual(apart(router), ['1', true]);
  // its own Wi-Fi on with them apart, then off: the passwords' devices stay so
  const on = saved(router, { enabled: true, isolate: true });
  assert.deepEqual(apart(on), ['1', true]);
  const off = saved(on, { enabled: false });
  assert.deepEqual(apart(off), ['1', true]);
  // changed while it's off: it stays changed, whatever the access points last had
  const together = saved(off, { isolate: false });
  assert.deepEqual(apart(together), [undefined, false]);
  assert.deepEqual(apart(saved(together, { isolate: true })), ['1', true]);
});

/** A cameras subnet on LAN 3 (192.168.30.0/24), with what leads into it: a port forward, a route and OpenVPN's push. */
function withCameras(): VlanSources {
  const src = flint();
  const d = vlanDataOf(src);
  const router = after(src, saveChanges(withNetwork(d, toForm(d), 'cameras', '30', ['lan3']), toForm(d), d));
  const forward = (name: string, dest: string, dest_ip: string, over = {}) =>
    section('redirect', name, { src: 'wan', dest, dest_ip, src_dport: '8000', target: 'DNAT', ...over });
  const route = (name: string, iface: string, gateway: string, over = {}) =>
    section('route', name, { interface: iface, target: '10.9.0.0/16', gateway, ...over });
  router.firewall.push(
    forward('to_recorder', 'net1', '192.168.30.10'),
    forward('to_low', 'net1', '192.168.30.2'),
    forward('to_router', 'net1', '192.168.30.1'),
    forward('was_off', 'net1', '192.168.30.11', { enabled: '0' }),
    forward('to_lan', 'lan', '192.168.1.10'),
    section('forwarding', extraForward(OVPN, 'net1'), { src: 'vpn', dest: 'net1' }),
  );
  router.network.push(route('via_recorder', 'net1', '192.168.30.10'), route('via_lan', 'lan', '192.168.1.10'));
  const push = ['route 192.168.1.0 255.255.255.0', 'route 192.168.30.0 255.255.255.0', 'dhcp-option DNS 192.168.1.1'];
  return { ...router, openvpn: [section('openvpn', OVPN, { enabled: '1', push })] };
}

/** What saving `net1` at another address changes, beside the subnet's own parts. */
function moved(ipaddr: string, prefix = '24', src = withCameras()): Record<string, unknown> {
  const d = vlanDataOf(src);
  const f = toForm(d);
  const nets = f.nets.map((n) => (n.id === 'net1' ? withAddress(n, { ipaddr, prefix }) : n));
  const parts = ['net1', 'net1_dev'];
  return Object.fromEntries(
    saveChanges({ ...f, nets }, f, d).flatMap((c) =>
      c.op === 'set' && !parts.includes(c.section) ? [[c.section, c.values] as const] : [],
    ),
  );
}

test('a subnet given another range: port forwards and routes to its old addresses go off, OpenVPN’s route follows', () => {
  const push = (range: string) => ['route 192.168.1.0 255.255.255.0', range, 'dhcp-option DNS 192.168.1.1'];
  assert.deepEqual(moved('192.168.31.1'), {
    to_recorder: { enabled: '0' },
    to_low: { enabled: '0' },
    via_recorder: { disabled: '1' },
    [OVPN]: { push: push('route 192.168.31.0 255.255.255.0') },
  });
  // another address in the same range moves nothing but a forward that would now end at the router itself
  assert.deepEqual(moved('192.168.30.2'), { to_low: { enabled: '0' } });
  // smaller: what no longer fits
  assert.deepEqual(moved('192.168.30.1', '29'), {
    to_recorder: { enabled: '0' },
    via_recorder: { disabled: '1' },
    [OVPN]: { push: push('route 192.168.30.0 255.255.255.248') },
  });
  // not a subnet OpenVPN's devices may reach: its settings stay as they are
  const src = withCameras();
  const closed = { ...src, firewall: src.firewall.filter((s) => s['.name'] !== extraForward(OVPN, 'net1')) };
  assert.equal(OVPN in moved('192.168.31.1', '24', closed), false);
});

test('a disabled zone reserves its name but cannot hide the active zone during a subnet move', () => {
  const src = withCameras();
  src.firewall.unshift(
    section('zone', 'unused', { name: 'old', network: ['wan', 'lan', 'net1', 'net2'], enabled: 'off' }),
    section('zone', 'broken', { name: 'bad', network: ['wan', 'lan', 'net1'], masq6: 'maybe' }),
  );
  const data = vlanDataOf(src);
  assert.equal(data.ctx.wanZone, 'wan');
  assert.equal(data.ctx.lanZone, 'lan');
  assert.ok(!data.freeIds.includes('net2'));
  assert.deepEqual(moved('192.168.31.1', '24', src), moved('192.168.31.1'));
});

test('a LAN port that is an internet connection is no port for VLANs, however its line is set up', () => {
  const others = ['lan1', 'lan2', 'lan3', 'lan5'];
  const ports = (network: readonly Section[], nets: string[]) => {
    // Multi-WAN takes the port out of the home network
    const src = after(flint(), [
      { op: 'set', config: 'network', section: 'cfg030f15', values: { ports: others } },
      { op: 'set', config: 'firewall', section: 'wan_zone', values: { network: ['wan', 'wan6', ...nets] } },
    ]);
    return vlanDataOf({ ...src, network: [...src.network, ...network] })
      .l2.ports.map((p) => p.device)
      .sort();
  };
  const line = (device: string | string[]) => section('interface', 'mfwan_lan4', { proto: 'dhcp', device });
  assert.deepEqual(ports([line('lan4')], ['mfwan_lan4']), others);
  assert.deepEqual(ports([line('lan4.35')], ['mfwan_lan4']), others);
  const tagged = section('device', 'provider', { type: '8021q', name: 'provider', ifname: 'lan4', vid: '35' });
  assert.deepEqual(ports([line('provider'), tagged], ['mfwan_lan4']), others);
  // twice tagged
  const outer = section('device', 'outer', { type: '8021ad', name: 'outer', ifname: 'lan4.35', vid: '7' });
  assert.deepEqual(ports([line('outer'), outer], ['mfwan_lan4']), others);
  // the same interface outside the internet's zone keeps the port here
  assert.deepEqual(ports([line('lan4')], []), PORTS);
});
