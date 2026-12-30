// The Subnets tab's model on a Flint 2 as OpenWrt sets it up: a row per
// subnet (the main network, a guest network, one made here, LuCI's) saying
// how devices join it; ports picked for a subnet and taken off again (back to
// the main network); the main network's address kept clear of the others;
// devices counted per subnet; and the warning when the main VLAN's ID moves.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { loadLocale, setActiveLocale } from '../src/i18n/core.ts';
import { formErrors } from '../src/lib/form/errors.ts';
import type { LanForm } from '../src/features/lan/model.ts';
import { type VlanSources, vlanDataOf } from '../src/features/vlans/api.ts';
import { mainVlan, netKey, vlanOf } from '../src/features/vlans/bridge.ts';
import {
  passThrough,
  pluggedPorts,
  saveChanges,
  saveWarnings,
  toForm,
  type VlanForm,
  vlanFor,
  vlanFormSchema,
  withoutPorts,
  withPlugged,
  withTagged,
} from '../src/features/vlans/model.ts';
import { portView, withRole } from '../src/features/vlans/ports.ts';
import { saveRisks } from '../src/features/vlans/risks.ts';
import { mapLines, portMarks, vlanTints } from '../src/features/vlans/views.ts';
import {
  devicesOn,
  mainErrors,
  networkText,
  portsText,
  reachText,
  type SubnetRow,
  subnetRows,
  vnetPool,
} from '../src/features/vlans/subnets.ts';
import { newVnet } from '../src/features/vlans/vnet.ts';
import { section } from './uci-fixture.ts';

const PORTS = ['lan1', 'lan2', 'lan3', 'lan4', 'lan5'];

function flint(guest = false, over: Partial<VlanSources> = {}): VlanSources {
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
      section('wifi-iface', 'default_radio0', { device: 'radio0', mode: 'ap', network: ['lan'], ssid: 'Home' }),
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
      section('defaults', 'cfg01e63d', { input: 'REJECT', output: 'ACCEPT', forward: 'REJECT' }),
      section('zone', 'lan_zone', { name: 'lan', network: ['lan'], input: 'ACCEPT', output: 'ACCEPT', forward: 'ACCEPT' }),
      section('zone', 'wan_zone', { name: 'wan', network: ['wan'], input: 'REJECT', output: 'ACCEPT', forward: 'REJECT' }),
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

/** The row for `key`, which must be there. */
function rowOf(rows: readonly SubnetRow[], key: string): SubnetRow {
  const r = rows.find((x) => x.key === key);
  assert.ok(r !== undefined, `a row for ${key}`);
  return r;
}

/** The form with a cameras subnet (net1, VLAN 30) added, on no port yet. */
function withCameras(form: VlanForm): VlanForm {
  const f = newVnet('net1', 'cameras', '192.168.30.1', { radios: [], mainSsid: 'Home' }, { labels: [], ssids: [] });
  return { nets: [...form.nets, f], vlans: [...form.vlans, { ...vlanFor('net1', form.vlans), vid: '30' }] };
}

test('the main network: VLAN 1, fixed, every port, its Wi-Fi and pool', () => {
  const d = vlanDataOf(flint());
  const rows = subnetRows(d, toForm(d));
  assert.equal(rows.length, 1);
  const main = rowOf(rows, 'main');
  assert.equal(main.title, 'Main network');
  assert.equal(main.vid, '1');
  assert.equal(main.vidLocked, true);
  assert.deepEqual(main.wifi, ['Home']);
  assert.equal(portsText(main.plugged), 'LAN 1–5');
  assert.deepEqual(main.tagged, []);
  assert.equal(main.pool, '100–249');
  assert.deepEqual(main.target, { kind: 'main' });
});

test('a guest network shows up by itself: Wi-Fi only, with the VLAN ID its first port gives it', () => {
  const d = vlanDataOf(flint(true));
  const guest = rowOf(subnetRows(d, toForm(d)), 'guest');
  assert.equal(guest.role, 'Guest Wi-Fi');
  assert.deepEqual(guest.wifi, ['Home-Guest']);
  assert.equal(guest.vid, '9');
  assert.equal(guest.vidInUse, false);
  assert.equal(guest.reach, 'Internet only');
  assert.equal(networkText(guest.ipaddr, guest.prefix), '192.168.9.0/24');
});

test('a port picked for a subnet leaves the main network; taken off, it goes back', () => {
  const d = vlanDataOf(flint());
  let form = withCameras(toForm(d));
  const key = netKey('net1');
  form = { ...form, vlans: withPlugged(form.vlans, key, 'lan3', true) };
  assert.deepEqual(portView('lan3', form.vlans), { mode: 'access', vlan: key });
  let row = rowOf(subnetRows(d, form), 'net1');
  assert.deepEqual(row.plugged, ['LAN 3']);
  assert.equal(row.vidInUse, true);
  assert.equal(portsText(rowOf(subnetRows(d, form), 'main').plugged), 'LAN 1, LAN 2, LAN 4 and LAN 5');

  form = { ...form, vlans: withPlugged(form.vlans, key, 'lan3', false) };
  assert.deepEqual(portView('lan3', form.vlans), { mode: 'access', vlan: mainVlan(form.vlans)?.key });
  row = rowOf(subnetRows(d, form), 'net1');
  assert.deepEqual(row.plugged, []);
  assert.equal(row.vidInUse, false);
});

test('a port taken off the main network is left unused', () => {
  const d = vlanDataOf(flint());
  const form = toForm(d);
  const main = mainVlan(form.vlans);
  assert.ok(main !== undefined);
  const vlans = withPlugged(form.vlans, main.key, 'lan2', false);
  assert.deepEqual(portView('lan2', vlans), { mode: 'off' });
});

test('tagged for a switch: the port keeps the main network untagged; plugged and taken off, it goes back to main', () => {
  const d = vlanDataOf(flint());
  let form = withCameras(toForm(d));
  const key = netKey('net1');
  const main = mainVlan(form.vlans)?.key;
  form = { ...form, vlans: withTagged(form.vlans, key, 'lan5', true) };
  assert.deepEqual(portView('lan5', form.vlans), { mode: 'trunk', native: main, tagged: [key] });
  assert.deepEqual(rowOf(subnetRows(d, form), 'net1').tagged, ['LAN 5']);

  // made the port's untagged subnet instead: the main network gives way
  form = { ...form, vlans: withPlugged(form.vlans, key, 'lan5', true) };
  assert.deepEqual(portView('lan5', form.vlans), { mode: 'access', vlan: key });
  form = { ...form, vlans: withPlugged(form.vlans, key, 'lan5', false) };
  assert.deepEqual(portView('lan5', form.vlans), { mode: 'access', vlan: main });

  // a trunk with the main network tagged: taking the subnet off leaves the port tagged only
  form = { ...form, vlans: withTagged(form.vlans, main ?? '', 'lan4', true) };
  form = { ...form, vlans: withPlugged(form.vlans, key, 'lan4', true) };
  form = { ...form, vlans: withPlugged(form.vlans, key, 'lan4', false) };
  assert.deepEqual(portView('lan4', form.vlans), { mode: 'trunk', native: undefined, tagged: [main] });
});

test('a subnet with no Wi-Fi and no port says nothing leads to it; its VLAN waits', () => {
  const d = vlanDataOf(flint());
  const row = rowOf(subnetRows(d, withCameras(toForm(d))), 'net1');
  assert.deepEqual([row.wifi, row.plugged, row.tagged], [[], [], []]);
  assert.equal(row.vid, '30');
  assert.equal(row.vidInUse, false);
  assert.equal(row.unsaved, true);
  assert.equal(row.reach, 'No internet · your devices reach it');
});

test('what a subnet may reach, in a few words', () => {
  assert.equal(reachText({ internet: 'full', toLan: false, fromLan: false }), 'Internet only');
  assert.equal(reachText({ internet: 'none', toLan: false, fromLan: false }), 'No internet');
  assert.equal(reachText({ internet: 'full', toLan: true, fromLan: true }), 'Internet · your devices, both ways');
  assert.equal(
    reachText({ internet: 'no-upstream', toLan: true, fromLan: false }),
    'Internet, not the modem’s network · reaches your devices',
  );
});

test('ports in a few words: runs of three or more as a range', () => {
  assert.equal(portsText(['LAN 1', 'LAN 2', 'LAN 3', 'LAN 5']), 'LAN 1–3 and LAN 5');
  assert.equal(portsText(['LAN 2', 'LAN 1']), 'LAN 1 and LAN 2');
  assert.equal(portsText(['LAN 4', 'eth3']), 'LAN 4 and eth3');
  assert.equal(portsText([]), '');
});

test('the pool as the cards show it: host numbers on a /24, addresses in full otherwise', () => {
  assert.equal(vnetPool({ dhcp: true, prefix: '24', dhcpFrom: '192.168.30.100', dhcpTo: '192.168.30.249' }), '100–249');
  assert.equal(vnetPool({ dhcp: true, prefix: '16', dhcpFrom: '10.20.0.100', dhcpTo: '10.20.0.249' }), '10.20.0.100–10.20.0.249');
  assert.equal(vnetPool({ dhcp: false, prefix: '24', dhcpFrom: '', dhcpTo: '' }), undefined);
});

test('devices are counted on the subnet their address is in', () => {
  const d = vlanDataOf(flint(true));
  const rows = subnetRows(d, toForm(d));
  const n = devicesOn(rows, [
    { ipaddr: '192.168.1.120' },
    { ipaddr: '192.168.1.121' },
    { ipaddr: '192.168.9.101' },
    { ipaddr: '10.0.0.5' },
    {},
  ]);
  assert.deepEqual(n, { main: 2, guest: 1 });
});

test('subnets made in LuCI are listed as they are; the LAN’s alias, the internet side and tunnels aren’t', () => {
  const src = flint();
  src.network.push(
    section('device', 'iot_dev', { name: 'br-iot', type: 'bridge', ports: ['eth9'] }),
    section('interface', 'iot', { device: 'br-iot', proto: 'static', ipaddr: '192.168.50.1', netmask: '255.255.255.0' }),
    section('interface', 'lan6', { device: 'br-lan', proto: 'static', ipaddr: ['192.168.2.1/24'] }),
    section('interface', 'modem', { device: 'eth1', proto: 'static', ipaddr: ['192.168.100.2/24'] }),
    section('interface', 'wg0', { proto: 'wireguard', addresses: ['10.9.0.1/24'] }),
  );
  const wan = src.firewall.find((s) => s['.name'] === 'wan_zone');
  if (wan !== undefined) wan['network'] = ['wan', 'modem'];
  src.dhcp.push(section('dhcp', 'iot', { interface: 'iot', start: '10', limit: '20' }));
  src.wireless.push(section('wifi-iface', 'iot_radio0', { device: 'radio0', mode: 'ap', network: ['iot'], ssid: 'Things' }));
  const d = vlanDataOf(src);
  assert.deepEqual(d.luci, [
    {
      name: 'iot',
      ipaddr: '192.168.50.1',
      prefix: 24,
      pool: '10–29',
      ssids: ['Things'],
      device: 'br-iot',
      vlanKey: undefined,
      ports: ['eth9'],
    },
  ]);
  const row = rowOf(subnetRows(d, toForm(d)), 'luci:iot');
  assert.equal(row.role, 'Set up in LuCI');
  assert.deepEqual(row.plugged, ['eth9']);
  assert.equal(row.reach, undefined);
  assert.deepEqual(row.target, { kind: 'luci', name: 'iot' });
});

const lan = (ipaddr: string, prefix = '24'): LanForm => ({
  ipaddr,
  prefix,
  dhcp: true,
  start: '100',
  limit: '150',
  leasetime: '12h',
  cidrStyle: true,
});

test('the main network’s address stays clear of the guest networks and subnets, not of itself', () => {
  const d = vlanDataOf(flint(true));
  const form = withCameras(toForm(d));
  assert.deepEqual(mainErrors(lan('192.168.1.1'), lan('192.168.1.1'), d, form.nets), {});
  assert.equal(
    mainErrors(lan('192.168.9.1'), lan('192.168.1.1'), d, form.nets)['ipaddr'],
    'Guests uses that range: pick another.',
  );
  assert.equal(
    mainErrors(lan('192.168.30.5'), lan('192.168.1.1'), d, form.nets)['ipaddr'],
    'Cameras uses that range: pick another.',
  );
  // a /16 from 192.168.0.0 takes the others in
  assert.match(
    mainErrors(lan('192.168.1.1', '16'), lan('192.168.1.1'), d, form.nets)['ipaddr'] ?? '',
    /uses that range: pick another\.$/,
  );
  assert.equal(
    mainErrors(lan('8.8.8.8'), lan('192.168.1.1'), d, form.nets)['ipaddr'],
    'Use a private address (10.x, 172.16–31.x or 192.168.x).',
  );
});

test('the main network’s VLAN ID changed on the VLANs tab: saving says what that means', () => {
  const d = vlanDataOf(flint());
  let form = withCameras(toForm(d));
  form = { ...form, vlans: withPlugged(form.vlans, netKey('net1'), 'lan3', true) };
  // as saved: filtering on, the main network on VLAN 1
  const saved = form;
  const main = mainVlan(form.vlans);
  assert.ok(main !== undefined);
  const moved = { ...form, vlans: form.vlans.map((v) => (v.key === main.key ? { ...v, vid: '2' } : v)) };
  assert.ok(
    saveWarnings(moved, saved, d).some((w) => w.startsWith('Your main network moves from VLAN 1 to VLAN 2')),
    'the move is said',
  );
  assert.ok(vlanOf(moved.vlans, 'net1') !== undefined);
});

// From the review (2026-12-03): each case that went wrong before its fix.

test('a subnet taken off every port keeps its VLAN ID, and its ports go back to the main network', () => {
  const d = vlanDataOf(flint());
  let form = withCameras(toForm(d));
  const key = netKey('net1');
  form = { ...form, vlans: withPlugged(form.vlans, key, 'lan3', true) };
  form = { ...form, vlans: withTagged(form.vlans, key, 'lan5', true) };
  const off = withoutPorts(form, key);
  assert.equal(vlanOf(off.vlans, 'net1')?.vid, '30');
  assert.deepEqual(vlanOf(off.vlans, 'net1')?.members, {});
  const main = mainVlan(off.vlans)?.key;
  assert.deepEqual(portView('lan3', off.vlans), { mode: 'access', vlan: main });
  assert.deepEqual(portView('lan5', off.vlans), { mode: 'access', vlan: main });
  // saving it leaves the ID in the subnet's own section alone (it used to unset it)
  const meta = saveChanges(off, form, d).filter((c) => c.config === 'milkflint');
  assert.ok(!meta.some((c) => JSON.stringify(c).includes('vid')), JSON.stringify(meta));
});

test('a port another bridge has (a LuCI subnet’s, a bare port) is marked, not offered as unused', () => {
  const src = flint();
  const lan = src.network.find((s) => s['.name'] === 'cfg030f15');
  if (lan !== undefined) lan['ports'] = ['lan1', 'lan2', 'lan3'];
  src.network.push(
    section('device', 'iot_dev', { name: 'br-iot', type: 'bridge', ports: ['lan4'] }),
    section('interface', 'iot', { device: 'br-iot', proto: 'static', ipaddr: ['192.168.50.1/24'] }),
    section('interface', 'printer', { device: 'lan5', proto: 'static', ipaddr: ['192.168.60.1/24'] }),
    section('interface', 'alias', { device: '@lan', proto: 'static', ipaddr: ['192.168.70.1/24'] }),
    section('interface', 'tunnel', { device: 'tun0', proto: 'static', ipaddr: ['10.8.0.1/24'] }),
  );
  const d = vlanDataOf(src);
  assert.deepEqual(d.elsewhere, { lan4: 'iot (LuCI)', lan5: 'printer (LuCI)' });
  assert.deepEqual(
    d.luci.map((l) => [l.name, l.ports]),
    [
      ['iot', ['lan4']],
      ['printer', ['lan5']],
    ],
  );
  // a LuCI subnet that's down still takes its range
  assert.ok(d.used.some((u) => u.name === 'printer (LuCI)'));
});

test('a port set up in LuCI’s own way, picked for a subnet, is only that subnet untagged (its tagged VLANs kept)', () => {
  const d = vlanDataOf(flint());
  let form = withCameras(toForm(d));
  const key = netKey('net1');
  const main = mainVlan(form.vlans)?.key ?? '';
  // lan4: primary in the main network, untagged (not primary) in a LuCI VLAN 60, tagged in VLAN 70
  form = {
    ...form,
    vlans: [
      ...form.vlans,
      {
        key: 'vlan60',
        vid: '60',
        owner: { kind: 'none' },
        local: false,
        label: '',
        members: { lan4: { tagged: false, pvid: false } },
      },
      {
        key: 'vlan70',
        vid: '70',
        owner: { kind: 'none' },
        local: false,
        label: '',
        members: { lan4: { tagged: true, pvid: false } },
      },
    ],
  };
  assert.equal(portView('lan4', form.vlans).mode, 'custom');
  assert.deepEqual(pluggedPorts(form.vlans, 'vlan60', PORTS), [], 'untagged without primary: not where devices land');
  const picked = withPlugged(form.vlans, key, 'lan4', true);
  assert.deepEqual(portView('lan4', picked), { mode: 'trunk', native: key, tagged: ['vlan70'] });
  assert.equal(picked.find((v) => v.key === main)?.members['lan4'], undefined);
  assert.equal(picked.find((v) => v.key === 'vlan60')?.members['lan4'], undefined);
});

test('the main network’s range check runs only when its address or size changes', () => {
  const d = vlanDataOf(flint(true));
  const nets = toForm(d).nets;
  const saved: LanForm = lan('192.168.9.1');
  // set like this elsewhere (overlapping the guests): a DHCP change here isn't blocked
  assert.deepEqual(mainErrors({ ...saved, limit: '100' }, saved, d, nets), {});
  assert.equal(mainErrors(lan('192.168.9.5'), saved, d, nets)['ipaddr'], 'Guests uses that range: pick another.');
});

test('a Wi-Fi name on a radio that’s off doesn’t count as a way in', () => {
  const src = flint();
  const radio = src.wireless.find((s) => s['.name'] === 'radio0');
  const other = src.wireless.find((s) => s['.name'] === 'radio1');
  if (radio !== undefined) radio['disabled'] = '1';
  if (other !== undefined) other['disabled'] = '1';
  const d = vlanDataOf(src);
  assert.deepEqual(d.main.ssids, []);
});

// What a save could break (risks.ts), each combination once: the first is the one that cut off the UI VM on
// 2026-12-04 (every port untagged on a VLAN the router isn't on, the main network left with its Wi-Fi only).

test('every port moved onto a VLAN the router isn’t on: two lockouts, and the "leaves the main network" line said once by them', () => {
  const d = vlanDataOf(flint());
  const saved = toForm(d);
  const p = passThrough(saved.vlans);
  let vlans = [...saved.vlans, p];
  for (const port of PORTS) vlans = withRole(vlans, p.key, port, 'untagged');
  const r = saveRisks({ ...saved, vlans }, saved, d);
  assert.equal(r.lockouts.length, 2, r.lockouts.join('\n'));
  assert.match(r.lockouts[0] ?? '', /^No Ethernet port is on your main network any more: .* only its Wi-Fi reaches it\.$/);
  assert.match(r.lockouts[1] ?? '', /^LAN 1, LAN 2, LAN 3, LAN 4 and LAN 5 go onto VLAN 100, which the router isn’t on/);
  assert.ok(!r.warnings.some((w) => w.includes('leave the main network')), r.warnings.join('\n'));
});

test('the router taken off its own main VLAN (Local off in the table) is a lockout', () => {
  const d = vlanDataOf(flint());
  let saved = withCameras(toForm(d));
  saved = { ...saved, vlans: withPlugged(saved.vlans, netKey('net1'), 'lan3', true) };
  const main = mainVlan(saved.vlans)?.key;
  const form = { ...saved, vlans: saved.vlans.map((v) => (v.key === main ? { ...v, local: false } : v)) };
  assert.match(saveRisks(form, saved, d).lockouts.join('\n'), /The router leaves its own main network \(VLAN 1 isn’t local\)/);
});

test('a port that wasn’t on the main network, put untagged on a pass-through VLAN: a warning, not a lockout', () => {
  const d = vlanDataOf(flint());
  const main = mainVlan(toForm(d).vlans)?.key ?? '';
  const saved = { ...toForm(d), vlans: withPlugged(toForm(d).vlans, main, 'lan5', false) };
  const p = passThrough(saved.vlans);
  const form = { ...saved, vlans: withRole([...saved.vlans, p], p.key, 'lan5', 'untagged') };
  const r = saveRisks(form, saved, d);
  assert.deepEqual(r.lockouts, []);
  assert.ok(
    r.warnings.includes('Devices plugged into LAN 5 get no address from the router: VLAN 100 only passes frames between ports.'),
  );
});

test('a port left tagged-only, or cut off with something plugged in, is said', () => {
  const d = vlanDataOf(flint());
  let saved = withCameras(toForm(d));
  saved = { ...saved, vlans: withTagged(saved.vlans, netKey('net1'), 'lan5', true) };
  const main = mainVlan(saved.vlans)?.key ?? '';
  // the main network off LAN 5 (tagged cameras stay), and LAN 2 off altogether while a device is on it
  let vlans = withRole(saved.vlans, main, 'lan5', 'off');
  vlans = withPlugged(vlans, main, 'lan2', false);
  const r = saveRisks({ ...saved, vlans }, saved, d, { links: { lan2: { up: true, mbit: 1000 } } });
  assert.ok(
    r.warnings.some((w) => w.startsWith('LAN 5 carries tagged VLANs only now')),
    r.warnings.join('\n'),
  );
  assert.ok(r.warnings.includes('LAN 2 carries no network now: what’s plugged in there is cut off.'), r.warnings.join('\n'));
});

test('a subnet with no DHCP, or DNS servers it can’t reach, is said', () => {
  const d = vlanDataOf(flint());
  const saved = withCameras(toForm(d));
  const cam = saved.nets[0];
  assert.ok(cam !== undefined);
  const lanDns = saveRisks({ ...saved, nets: [{ ...cam, dhcp: false, dns: '192.168.1.5' }] }, saved, d).warnings;
  assert.ok(lanDns.includes('Cameras hands out no addresses: each of its devices needs one set by hand.'));
  assert.ok(
    lanDns.some((w) => w.startsWith('Cameras’s DNS server 192.168.1.5 is on your main network, which Cameras can’t reach')),
  );
  // cameras have no internet: a public DNS server can't answer
  const pub = saveRisks({ ...saved, nets: [{ ...cam, dns: '9.9.9.9' }] }, saved, d).warnings;
  assert.ok(pub.includes('Cameras has no internet, so its DNS server 9.9.9.9 can’t be reached: leave DNS to the router.'));
  // reaching your devices makes the main network's server fine
  const ok = saveRisks({ ...saved, nets: [{ ...cam, dns: '192.168.1.5', toLan: true }] }, saved, d).warnings;
  assert.ok(!ok.some((w) => w.includes('DNS server')));
});

test('opened on a subnet: cutting it from the router’s pages, readdressing or removing it is a lockout', () => {
  const d = vlanDataOf(flint());
  const saved0 = withCameras(toForm(d));
  const cam = saved0.nets[0];
  assert.ok(cam !== undefined);
  const saved = { ...saved0, nets: [{ ...cam, router: true }] };
  const here = '192.168.30.1';
  assert.match(
    saveRisks({ ...saved, nets: [{ ...cam, router: false }] }, saved, d, { here }).lockouts.join(),
    /You’re on Cameras now: without the router’s pages/,
  );
  assert.match(
    saveRisks({ ...saved, nets: [{ ...cam, router: true, ipaddr: '192.168.31.1' }] }, saved, d, { here }).lockouts.join(),
    /open it again at 192\.168\.31\.1/,
  );
  assert.match(saveRisks({ ...saved, nets: [] }, saved, d, { here }).lockouts.join(), /removing it takes this page away/);
  // opened elsewhere (or under a name): none of that
  assert.deepEqual(saveRisks({ ...saved, nets: [] }, saved, d, { here: '192.168.1.1' }).lockouts, []);
});

test('a network’s Wi-Fi goes on only once a radio has a country; one that’s on already stays, and off is fine', () => {
  const wireless = (countries: readonly (string | undefined)[]) => [
    ...countries.map((country, i) =>
      section('wifi-device', `radio${String(i)}`, { band: i === 0 ? '2g' : '5g', ...(country === undefined ? {} : { country }) }),
    ),
    ...flint(true).wireless.filter((s) => s['.type'] === 'wifi-iface'),
  ];
  const errors = (countries: readonly (string | undefined)[], on: boolean): unknown[] => {
    const d = vlanDataOf(flint(true, { wireless: wireless(countries) }));
    const form = withCameras(toForm(d));
    const nets = form.nets.map((n) => (n.id === 'guest' ? n : { ...n, wifi: { ...n.wifi, enabled: on } }));
    // the guests' Wi-Fi was on before: nothing is asked of it
    assert.equal(nets.find((n) => n.id === 'guest')?.wifi.enabled, true);
    return Object.keys(formErrors(vlanFormSchema(d), { ...form, nets })).filter((k) => k.endsWith('wifi.enabled'));
  };
  assert.equal(errors([undefined, undefined], true).length, 1);
  assert.equal(errors(['00', undefined], true).length, 1);
  assert.deepEqual(errors([undefined, undefined], false), []);
  assert.deepEqual(errors([undefined, 'DE'], true), []);
  // no Wi-Fi at all: nothing to ask
  assert.deepEqual(errors([], true), []);
});

test('said once in any language: the ports leaving the main network aren’t warned of beside the lockout that covers them', async () => {
  const d = vlanDataOf(flint());
  const saved = toForm(d);
  const pass = passThrough(saved.vlans);
  const vlans = withRole([...saved.vlans, pass], pass.key, 'lan2', 'untagged');
  await loadLocale('de');
  setActiveLocale('de');
  try {
    const r = saveRisks({ ...saved, vlans }, saved, d);
    assert.equal(r.lockouts.length, 1, r.lockouts.join('\n'));
    assert.ok(!r.warnings.some((w) => w.includes('LAN 2')), r.warnings.join('\n'));
  } finally {
    setActiveLocale('en');
  }
});

// ---- the boxes, the port table and the map ------------------------------------------

test('a VLAN keeps its colour when others come and go; past six they have none', () => {
  const d = vlanDataOf(flint(true));
  const cameras = withCameras(toForm(d));
  const tint = (form: VlanForm, key: string): unknown => vlanTints(form.vlans)[key];
  const main = mainVlan(cameras.vlans)?.key ?? '';
  assert.deepEqual([tint(cameras, main), tint(cameras, netKey('guest')), tint(cameras, netKey('net1'))], [1, 2, 3]);
  // the guest network gone: the cameras keep theirs
  assert.equal(tint({ ...cameras, vlans: cameras.vlans.filter((v) => v.key !== netKey('guest')) }, netKey('net1')), 3);
  // pass-through VLANs take what's free, lowest ID first, and the seventh goes without
  const pass = ['104', '101', '102', '103'].map((vid) => ({
    key: vid,
    vid,
    owner: { kind: 'none' as const },
    local: false,
    label: '',
    members: {},
  }));
  const all = { ...cameras, vlans: [...cameras.vlans, ...pass] };
  assert.deepEqual(
    ['101', '102', '103', '104'].map((k) => tint(all, k)),
    [4, 5, 6, undefined],
  );
});

test('a box draws every LAN port by how it carries the subnet, then any other it has', () => {
  const d = vlanDataOf(flint());
  assert.deepEqual(
    portMarks(d.l2.ports, { plugged: ['LAN 3', 'eth9'], tagged: ['LAN 5'] }).map((m) => [m.label, m.role]),
    [
      ['LAN 1', 'off'],
      ['LAN 2', 'off'],
      ['LAN 3', 'untagged'],
      ['LAN 4', 'off'],
      ['LAN 5', 'tagged'],
      ['eth9', 'untagged'],
    ],
  );
});

test('the map: a line per subnet with its range and the router’s address, and a VLAN the router isn’t on without one', () => {
  const d = vlanDataOf(flint());
  let form = withCameras(toForm(d));
  form = { ...form, vlans: withTagged(form.vlans, netKey('net1'), 'lan5', true) };
  const tv = {
    key: 'tv',
    vid: '100',
    owner: { kind: 'none' as const },
    local: false,
    label: 'IPTV',
    members: { lan5: { tagged: true, pvid: false } },
  };
  form = { ...form, vlans: [...form.vlans, tv] };
  const lines = mapLines(subnetRows(d, form), form.vlans, d.l2.ports, (key) => key);
  assert.deepEqual(
    lines.map((l) => [l.vid, l.network, l.gateway, l.ports.map((p) => `${p.label} ${p.role}`).join(', ')]),
    [
      ['1', '192.168.1.0/24', '192.168.1.1', [1, 2, 3, 4, 5].map((n) => `LAN ${String(n)} untagged`).join(', ')],
      ['30', '192.168.30.0/24', '192.168.30.1', 'LAN 5 tagged'],
      ['100', undefined, undefined, 'LAN 5 tagged'],
    ],
  );
  assert.deepEqual(lines[2]?.target, { kind: 'vlan', key: 'tv' });
});
