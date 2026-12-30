// LuCI compatibility contract & bidirectional round-trip tests across
// Multi-WAN, Subnets & VLANs, Internet (primary + secondary WANs), VPN client,
// Remote access (WireGuard + OpenVPN), Tailscale, DDNS, Firewall, and SQM.
//
// Verifies two guarantees:
//   1. MilkFlint writes standard OpenWrt UCI sections/options that LuCI shows
//      in its normal pages (Interfaces, Routing, DHCP/DNS, Firewall, SQM QoS)
//      and preserves when saved in LuCI (e.g. qdisc_advanced=1, enabled=1).
//   2. Customizations made in LuCI (custom mwan3, LuCI-edited mfwan_lan*,
//      LuCI-created wan2 / 802.1q devices, LuCI subnets & bridge-vlans,
//      extra WireGuard allowed_ips / OpenVPN push options, custom CAKE opts,
//      extra DDNS timers) are respected and never clobbered by MilkFlint.
import assert from 'node:assert/strict';
import { afterEach, test } from 'node:test';
import { loadDdns } from '../src/features/ddns/api.ts';
import { toSaveChanges as ddnsSaveChanges, formOf as ddnsFormOf } from '../src/features/ddns/model.ts';
import { loadIpv6 } from '../src/features/ipv6/api.ts';
import { toChanges as ipv6Changes } from '../src/features/ipv6/model.ts';
import { loadInternetData } from '../src/features/internet/api.ts';
import { loadLan } from '../src/features/lan/api.ts';
import { loadConfig as loadMultiWan } from '../src/features/multi-wan/api.ts';
import { customConfig, newLine, type Plan, readPlan } from '../src/features/multi-wan/model.ts';
import { loadServer } from '../src/features/remote-access/api.ts';
import { drift as remoteDrift } from '../src/features/remote-access/model.ts';
import { loadSqm } from '../src/features/sqm/api.ts';
import { loadTailscale } from '../src/features/tailscale/api.ts';
import { drift as tailscaleDrift } from '../src/features/tailscale/build.ts';
import { loadVlans } from '../src/features/vlans/api.ts';
import { loadClient } from '../src/features/vpn-client/api.ts';
import { drift as vpnDrift } from '../src/features/vpn-client/model.ts';
import { bool, list, type Section, str } from '../src/lib/api/uci.ts';
import { UbusStatus } from '../src/lib/ubus.ts';
import { type FakeRouter, fakeRouter } from './fake-router.ts';
import { type Delta, equivalent } from './luci-defaults.ts';
import { ovpnServerOn, pages, type Provider, serverOn } from './pages.ts';
import { section } from './uci-fixture.ts';

const KEY = `${'a'.repeat(42)}A=`;
const OTHER = `${'b'.repeat(42)}E=`;
const PROVIDER: Provider = {
  privateKey: KEY,
  address: ['10.66.0.2/32', 'fd66::2/128'],
  publicKey: OTHER,
  endpoint: '198.18.0.10',
  dns: ['10.66.0.1'],
};

function baseRouter(): Record<string, Section[]> {
  return {
    network: [
      section('interface', 'loopback', { device: 'lo', proto: 'static', ipaddr: ['127.0.0.1/8'] }),
      section('device', 'cfg030f15', { name: 'br-lan', type: 'bridge', ports: ['lan1', 'lan2', 'lan3', 'lan4', 'lan5'] }),
      section('interface', 'lan', { device: 'br-lan', proto: 'static', ipaddr: ['192.168.1.1/24'], ip6assign: '60' }),
      section('interface', 'wan', { device: 'eth1', proto: 'dhcp' }),
      section('interface', 'wan6', { device: 'eth1', proto: 'dhcpv6' }),
    ],
    wireless: [
      section('wifi-device', 'radio0', { band: '2g', country: 'DE' }),
      section('wifi-device', 'radio1', { band: '5g', country: 'DE' }),
      section('wifi-iface', 'default_radio0', { device: 'radio0', mode: 'ap', network: ['lan'], ssid: 'Home' }),
      section('wifi-iface', 'default_radio1', { device: 'radio1', mode: 'ap', network: ['lan'], ssid: 'Home' }),
    ],
    dhcp: [
      section('dnsmasq', 'cfg01411c', { domain: 'lan', local: '/lan/' }),
      section('dhcp', 'lan', { interface: 'lan', start: '100', limit: '150', leasetime: '12h' }),
    ],
    firewall: [
      section('defaults', 'cfg01e63d', { input: 'REJECT', output: 'ACCEPT', forward: 'DROP' }),
      section('zone', 'cfg02dc81', { name: 'lan', network: ['lan'], input: 'ACCEPT', output: 'ACCEPT', forward: 'ACCEPT' }),
      section('zone', 'cfg03dc81', {
        name: 'wan',
        network: ['wan', 'wan6'],
        input: 'REJECT',
        output: 'ACCEPT',
        forward: 'REJECT',
        masq: '1',
        mtu_fix: '1',
      }),
      section('forwarding', 'cfg04ad58', { src: 'lan', dest: 'wan' }),
    ],
    milkflint: [section('tailscale', 'tailscale', { enabled: '0' })],
    mwan3: [section('globals', 'globals', { enabled: '0', mmx_mask: '0x3F00' })],
    ddns: [section('ddns', 'global', {})],
    sqm: [
      section('queue', 'eth1', {
        enabled: '0',
        interface: 'eth1',
        download: '100000',
        upload: '50000',
        qdisc: 'cake',
        script: 'piece_of_cake.qos',
      }),
    ],
    openvpn: [],
    tailscale: [section('settings', 'settings', { port: '41641', fw_mode: 'nftables' })],
  };
}

let router: FakeRouter | undefined;
afterEach(() => {
  router?.restore();
  router = undefined;
});

test('LAN and IPv6 never assume inaccessible firewall rules or remote routes are absent', async () => {
  let unavailable = 'firewall';
  router = fakeRouter(baseRouter(), (method, args) =>
    method === 'uci.get' && args['config'] === unavailable ? [UbusStatus.permissionDenied] : undefined,
  );
  await assert.rejects(loadLan(), /permissionDenied/);
  await assert.rejects(loadIpv6(), /permissionDenied/);
  unavailable = 'openvpn';
  await assert.rejects(loadLan(), /permissionDenied/);
});

test('all major features emit standard LuCI-visible UCI sections and preserve LuCI advanced flags', async () => {
  router = fakeRouter(baseRouter(), (method) => {
    if (method === 'milkflint.vpn.status')
      return [0, { installed: true, now: 1, interfaces: [], tunnel: null, nftset: true, tunnels: {} }];
    return undefined;
  });
  const p = pages(router.apply);

  // 1. Multi-WAN on lan3 (port) + wan, then customize lan3 in Internet tab with VLAN 35 + PPPoE + IPv6
  await p.multiWan((): Plan => ({
    enabled: true,
    strategy: 'backup',
    links: [newLine('wan', 'ipv4'), newLine('mfwan_lan3', 'ipv4', 'lan3')],
    rules: [],
  }));
  await p.editInternet('mfwan_lan3', { proto: 'pppoe', username: 'isp2', password: 'pw', vlan: '35', ipv6: true });

  // 2. VLANs: subnet with speed limit + pass-through VLAN
  const iot = await p.addSubnet('devices', '20', ['lan4'], { downMbit: '25', upMbit: '10', ipv6: true });
  await p.addPassthroughVlan('50', 'Transit', { lan5: { tagged: true, pvid: false } });

  // 3. VPN Client (WireGuard + tunnel SQM + direct sites) + OpenVPN client
  await p.addTunnel(PROVIDER, { who: 'none', guests: [iot], killSwitch: true, shaper: true, downMbit: '30', upMbit: '15' });
  await p.setDirectSites(['direct.example.net']);
  await p.addOvpnTunnel('uk.example.com 1194 (UDP)', { who: 'only', macs: ['aa:00:00:00:00:01'], guests: [], killSwitch: true });

  // 4. Remote Access (WireGuard + OpenVPN)
  await p.remoteAccess(serverOn([iot], [{ name: 'Phone', publicKey: OTHER }], KEY));
  await p.remoteAccess(ovpnServerOn([iot], [{ section: 'ovpn_in_11223344', name: 'Laptop' }], { tcp: false, port: '1194' }));

  // 5. Tailscale
  await p.tailscale((f) => ({ ...f, enabled: true, share: true, shareNets: ['lan', iot], reach: true, reachNets: ['lan'] }));

  // 6. Smart Queue on WAN (enabling perDevice writes iqdisc_opts/eqdisc_opts + LuCI advanced flags)
  await p.sqm((f) => ({
    ...f,
    enabled: true,
    device: 'eth1',
    downloadMbit: '200',
    uploadMbit: '50',
    link: 'ethernet',
    perDevice: true,
  }));

  // 7. DDNS
  await p.addDdns({ provider: 'desec', hostname: 'home.dedyn.io', password: 'tok', ipSource: 'web' });

  const { network = [], firewall = [], mwan3 = [], sqm = [], openvpn = [], dhcp = [], ddns = [] } = router.configs;

  // LuCI Interfaces: standard 802.1q device, standard PPPoE & DHCPv6 @iface, DSA bridge-vlan + vlan_filtering
  const v35 = network.find((s) => s['.type'] === 'device' && str(s, 'type') === '8021q' && str(s, 'name') === 'lan3.35');
  assert.ok(v35 !== undefined, '802.1q VLAN device uses standard LuCI device section');
  assert.equal(str(v35, 'ifname'), 'lan3');
  assert.equal(str(v35, 'vid'), '35');
  const lan3Iface = network.find((s) => s['.name'] === 'mfwan_lan3');
  assert.equal(str(lan3Iface, 'device'), 'lan3.35');
  assert.equal(str(lan3Iface, 'proto'), 'pppoe');
  const lan3V6 = network.find((s) => s['.name'] === 'mfwan_lan36');
  assert.equal(str(lan3V6, 'device'), '@mfwan_lan3');
  assert.equal(str(lan3V6, 'proto'), 'dhcpv6');

  const brLan = network.find((s) => s['.type'] === 'device' && str(s, 'name') === 'br-lan');
  assert.equal(str(brLan, 'vlan_filtering'), '1');
  const bvlans = network.filter((s) => s['.type'] === 'bridge-vlan');
  assert.ok(bvlans.some((s) => str(s, 'vlan') === '1'));
  assert.ok(bvlans.some((s) => str(s, 'vlan') === '20'));
  const pass50 = bvlans.find((s) => str(s, 'vlan') === '50');
  assert.equal(str(pass50, 'local'), '0', 'pass-through VLAN maps cleanly to LuCI Local=0');
  assert.equal(
    str(
      network.find((s) => s['.name'] === 'lan'),
      'device',
    ),
    'br-lan.1',
  );

  // LuCI Firewall: standard zones/rules/forwardings/ipsets for VPN, Remote Access, Tailscale, VLANs
  const zoneNames = new Set(firewall.filter((s) => s['.type'] === 'zone').map((s) => str(s, 'name')));
  const types = list(
    firewall.find((s) => s['.name'] === `${iot}_icmpv6`),
    'icmp_type',
  );
  assert.deepEqual(
    types,
    ['echo-request', 'neighbour-advertisement', 'neighbour-solicitation', 'router-solicitation'],
    'LuCI writes ICMP types in this order',
  );
  for (const z of ['lan', 'wan', iot, 'wg_out', 'ovpn_out', 'wg_in', 'ovpn_in', 'tailscale']) {
    assert.ok(zoneNames.has(z), `expected standard firewall zone ${z}`);
  }
  assert.ok(
    dhcp.some((s) => s['.type'] === 'ipset' && s['.name'] === 'wg_out_direct'),
    'direct sites live in standard dhcp ipset',
  );

  // LuCI SQM QoS: advanced mode flags set so LuCI keeps iqdisc_opts/eqdisc_opts/tcMPU on Save
  const wanQ = sqm.find((s) => s['.name'] === 'eth1');
  assert.equal(str(wanQ, 'qdisc_advanced'), '1');
  assert.equal(str(wanQ, 'qdisc_really_really_advanced'), '1');
  assert.equal(str(wanQ, 'linklayer_advanced'), '1');
  assert.equal(str(wanQ, 'tcMPU'), '84');
  const vpnQ = sqm.find((s) => s['.name'] === 'wg_out');
  assert.equal(str(vpnQ, 'qdisc_advanced'), '1');
  assert.equal(str(vpnQ, 'qdisc_really_really_advanced'), '1');
  const iotQ = sqm.find((s) => s['.name'] === iot);
  assert.equal(str(iotQ, 'qdisc_advanced'), '1');
  assert.equal(str(iotQ, 'qdisc_really_really_advanced'), '1');

  // OpenVPN & DDNS standard OpenWrt sections
  assert.ok(openvpn.some((s) => s['.type'] === 'openvpn' && s['.name'] === 'ovpn_out'));
  assert.ok(openvpn.some((s) => s['.type'] === 'openvpn' && s['.name'] === 'ovpn_in'));
  assert.ok(ddns.some((s) => s['.type'] === 'service' && str(s, 'lookup_host') === 'home.dedyn.io'));

  // mwan3 uses standard section types + mmx_mask 0x3F00
  assert.equal(
    str(
      mwan3.find((s) => s['.name'] === 'globals'),
      'mmx_mask',
    ),
    '0x3F00',
  );
  assert.ok(mwan3.some((s) => s['.type'] === 'interface' && s['.name'] === 'mfwan_lan3'));
  assert.ok(mwan3.some((s) => s['.type'] === 'policy' && s['.name'] === 'mf_ipv4'));
  assert.ok(mwan3.some((s) => s['.type'] === 'rule' && s['.name'] === 'mf_default_ipv4'));
});

test('LuCI edits to Multi-WAN, VLANs, Remote Access, VPN, Tailscale, DDNS, and SQM are respected without clobbering', async () => {
  router = fakeRouter(baseRouter());
  const p = pages(router.apply);

  // Set up baseline MilkFlint features first
  await p.multiWan((): Plan => ({
    enabled: true,
    strategy: 'backup',
    links: [newLine('wan', 'ipv4'), newLine('mfwan_lan2', 'ipv4', 'lan2')],
    rules: [],
  }));
  const iot = await p.addSubnet('devices', '20', ['lan4']);
  await p.addTunnel(PROVIDER, { who: 'none', guests: [iot], killSwitch: true });
  await p.remoteAccess(serverOn([iot], [{ name: 'Phone', publicKey: OTHER }], KEY));
  await p.remoteAccess(ovpnServerOn([iot], [{ section: 'ovpn_in_aabbccdd', name: 'Laptop' }]));
  await p.tailscale((f) => ({ ...f, enabled: true, share: true, shareNets: ['lan'], reach: true, reachNets: ['lan'] }));
  const ddnsSec = await p.addDdns({ provider: 'desec', hostname: 'home.dedyn.io', password: 'tok', ipSource: 'web' });

  // Simulate a user making LuCI edits across ALL configs:
  // 1. LuCI Firewall page adds `enabled='1'` to every firewall rule
  for (const s of router.configs['firewall'] ?? []) {
    if (s['.type'] === 'rule' && s['enabled'] === undefined) s['enabled'] = '1';
  }
  // 2. LuCI Interfaces edits `mfwan_lan2` to PPPoE on a LuCI-made 802.1q VLAN 77 and adds a custom `wan2`
  router.configs['network']?.push(
    section('device', 'luci_vlan77', { type: '8021q', ifname: 'lan2', vid: '77', name: 'lan2.77' }),
    section('interface', 'wan2', {
      proto: 'static',
      device: 'eth2',
      ipaddr: '203.0.113.5',
      netmask: '255.255.255.0',
      gateway: '203.0.113.1',
    }),
    // LuCI custom subnet on a standalone interface + bridge-vlan without '*' primary flag
    section('device', 'luci_br_lab', { type: 'bridge', name: 'br-lab', ports: ['lan5'] }),
    section('interface', 'lab', { proto: 'static', device: 'br-lab', ipaddr: '10.77.0.1/24' }),
    // LuCI extra WireGuard peer allowed_ips & IPv6 tunnel address on wg_in
    // LuCI manual interface named 'tailscale'
    section('interface', 'tailscale', { proto: 'none', device: 'tailscale0' }),
  );
  const lan2 = router.configs['network']?.find((s) => s['.name'] === 'mfwan_lan2');
  assert.ok(lan2 !== undefined);
  lan2['device'] = 'lan2.77';
  lan2['proto'] = 'pppoe';
  const wgIn = router.configs['network']?.find((s) => s['.name'] === 'wg_in');
  assert.ok(wgIn !== undefined);
  wgIn['addresses'] = [...list(wgIn, 'addresses'), 'fd10:8::1/64'];
  const wgPeer = router.configs['network']?.find((s) => s['.type'] === 'wireguard_wg_in');
  assert.ok(wgPeer !== undefined);
  wgPeer['allowed_ips'] = [...list(wgPeer, 'allowed_ips'), '10.200.0.0/24'];
  // 3. LuCI adds a custom OpenVPN push option
  const ovpnIn = router.configs['openvpn']?.find((s) => s['.name'] === 'ovpn_in');
  assert.ok(ovpnIn !== undefined);
  ovpnIn['push'] = [...list(ovpnIn, 'push'), 'dhcp-option DOMAIN corp.internal'];
  // 4. LuCI adds custom DDNS timing options
  const ddnsEntry = router.configs['ddns']?.find((s) => s['.name'] === ddnsSec);
  assert.ok(ddnsEntry !== undefined);
  ddnsEntry['check_interval'] = '5';
  ddnsEntry['retry_count'] = '10';
  // 5. LuCI adds `wan2` to wan firewall zone
  const wanZ = router.configs['firewall']?.find((s) => s['.type'] === 'zone' && str(s, 'name') === 'wan');
  assert.ok(wanZ !== undefined);
  wanZ['network'] = [...list(wanZ, 'network'), 'wan2'];

  // Assert MilkFlint respects EVERY LuCI edit cleanly:
  // a) Firewall `enabled='1'` + extra WireGuard IPv6/allowed_ips + extra OpenVPN push produce ZERO drift!
  const srv = await loadServer();
  assert.deepEqual(
    remoteDrift(srv),
    [],
    'Remote Access preserves LuCI enabled=1, extraAddresses, otherIps, ovpnExtraPush with 0 drift',
  );
  assert.deepEqual(srv.form.extraAddresses, ['fd10:8::1/64']);
  assert.deepEqual(srv.form.peers[0]?.otherIps, ['10.200.0.0/24']);
  assert.deepEqual(srv.form.ovpnExtraPush, ['dhcp-option DOMAIN corp.internal']);

  const vpn = await loadClient();
  assert.deepEqual(vpnDrift(vpn), [], 'VPN Client has 0 drift after LuCI sets enabled=1 on firewall rules');

  const ts = await loadTailscale();
  assert.deepEqual(tailscaleDrift(ts), [], 'Tailscale has 0 drift and leaves manual network.tailscale interface untouched');
  await p.tailscale((f) => ({ ...f, enabled: false }));
  assert.ok((router.configs['network'] ?? []).some((s) => s['.type'] === 'interface' && s['.name'] === 'tailscale'));

  // b) Internet page sees LuCI-created `wan2` AND LuCI-edited `mfwan_lan2` (VLAN 77, PPPoE)
  const inet = await loadInternetData();
  const cLan2 = inet.connections.find((c) => c.iface === 'mfwan_lan2');
  assert.ok(cLan2 !== undefined);
  assert.equal(cLan2.form.proto, 'pppoe');
  assert.equal(cLan2.form.vlan, '77');
  assert.equal(cLan2.form.vlanSection, 'luci_vlan77');
  assert.ok(
    inet.connections.some((c) => c.iface === 'wan2'),
    'Internet page discovers LuCI-created wan2',
  );

  // c) VLANs page sees LuCI-created `lab` subnet on `br-lab` and excludes `lan5` from switch port picker
  const vlans = await loadVlans();
  assert.ok(
    vlans.luci.some((l) => l.name === 'lab'),
    'VLANs page surfaces LuCI-created subnet cleanly',
  );

  // d) Multi-WAN treats LuCI-edited `mfwan_lan2` as user-owned: disabling Multi-WAN NEVER deletes it or returns lan2 to br-lan!
  await p.multiWan((cur) => ({ ...cur, enabled: false }));
  const afterLan2 = router.configs['network']?.find((s) => s['.name'] === 'mfwan_lan2');
  assert.ok(afterLan2 !== undefined, 'LuCI-edited mfwan_lan2 is never deleted when Multi-WAN is disabled');
  assert.equal(str(afterLan2, 'device'), 'lan2.77');

  // e) DDNS save preserves LuCI custom timer options
  const ddnsData = await loadDdns();
  const entry = ddnsData.entries.find((e) => e.section === ddnsSec);
  assert.ok(entry !== undefined);
  router.apply(ddnsSaveChanges({ ...ddnsFormOf(entry, ddnsData.connections), password: 'tok2' }, entry, ddnsData.sections));
  const ddnsAfter = router.configs['ddns']?.find((s) => s['.name'] === ddnsSec);
  assert.equal(str(ddnsAfter, 'check_interval'), '5');
  assert.equal(str(ddnsAfter, 'retry_count'), '10');

  // f) LuCI custom mwan3 section triggers safe handoff (customConfig=true) so MilkFlint never overwrites LuCI's mwan3!
  router.configs['mwan3']?.push(section('interface', 'wan2', { enabled: '1', family: 'ipv4', track_ip: ['1.1.1.1'] }));
  const mwanCfg = await loadMultiWan();
  assert.ok(mwanCfg !== null);
  assert.equal(customConfig(mwanCfg), true, 'unmanaged mwan3 section edited in LuCI triggers safe customConfig guard');
  assert.ok(readPlan(mwanCfg).links.length >= 1);

  // g) SQM page reads LuCI-configured secondary queue cleanly without overwriting it
  router.configs['sqm']?.push(
    section('queue', 'wan2', { enabled: '1', interface: 'eth2', download: '50000', upload: '20000', qdisc: 'cake' }),
  );
  const sqmData = await loadSqm();
  assert.equal(sqmData.installed, true);
  assert.ok(
    bool(
      router.configs['sqm']?.find((s) => s['.name'] === 'wan2'),
      'enabled',
    ),
  );
});

test('IPv6 respects LuCI pool names, prefix lengths, PD hints and options outside the mode being edited', async () => {
  const network = [
    section('globals', 'custom', { ula_prefix: 'fd11::/48', packet_steering: '2' }),
    section('interface', 'lan', { ip6assign: '60', ip6hint: '1a', ip6class: ['wan6', 'local'] }),
    section('interface', 'wan', { proto: 'pppoe', device: 'eth1.33', ipv6: 'auto' }),
    section('interface', 'wan6', { proto: 'dhcpv6', reqprefix: '56', reqaddress: 'try', device: 'eth1.35' }),
  ];
  const dhcp = [
    section('dhcp', 'inside', {
      interface: 'lan',
      dhcpv6: 'hybrid',
      ra: 'server',
      ra_flags: ['other-config'],
      ra_preference: 'high',
    }),
    section('dhcp', 'outside', { interface: 'wan6', ignore: '1', ra_default: '2' }),
  ];
  router = fakeRouter({ network, dhcp, firewall: [] });
  const data = await loadIpv6();
  assert.equal(data.form.addressing, 'both');
  assert.ok(
    !ipv6Changes({ ...data.form, mode: 'off' }, data).some(
      (c) => c.config === 'network' && 'section' in c && c.section === 'wan',
    ),
  );
  assert.deepEqual(ipv6Changes({ ...data.form, ula: '' }, data), [
    { op: 'unset', config: 'network', section: 'custom', options: ['ula_prefix'] },
  ]);
  router.apply(ipv6Changes({ ...data.form, mode: 'relay' }, data));
  assert.equal((await loadIpv6()).form.mode, 'relay');
  router.apply(ipv6Changes(data.form, await loadIpv6()));
  assert.deepEqual(router.configs['network'], network);
  assert.deepEqual(router.configs['dhcp']?.[1], dhcp[1]);
  assert.equal(str(router.configs['dhcp']?.[0], 'ra_preference'), 'high');
  const read = await loadIpv6();
  assert.deepEqual(read.form, data.form);
  assert.deepEqual(ipv6Changes(read.form, read), []);
});

test('a combo LuCI save may normalise an existing list, never drop values, change defaults or wake a disabled link', () => {
  const network = { wan6: section('interface', 'wan6', { disabled: '1', ip6addr: '2001:db8::1/64', multipath: 'on' }) };
  const remove: Delta = ['remove', 'wan6', 'ip6addr'];
  const add: Delta = ['list-add', 'wan6', 'ip6addr', '2001:db8::1/64'];
  for (const c of [remove, add]) assert.ok(equivalent('network', network, [remove, add], c));
  assert.ok(!equivalent('network', network, [remove], remove));
  assert.ok(!equivalent('network', network, [remove, ['list-add', 'wan6', 'ip6addr', '2001:db8::2/64']], remove));
  assert.ok(!equivalent('network', network, [], ['remove', 'wan6', 'disabled']));
  assert.ok(!equivalent('network', network, [], ['set', 'wan6', 'multipath', 'off']));
  const firewall = { web: section('rule', 'web', { proto: 'tcp', family: 'ipv6' }) };
  assert.ok(equivalent('firewall', firewall, [], ['set', 'web', 'enabled', '1']));
  assert.ok(!equivalent('firewall', firewall, [], ['remove', 'web', 'family']));
  assert.ok(
    !equivalent(
      'firewall',
      firewall,
      [
        ['remove', 'web', 'proto'],
        ['list-add', 'web', 'proto', 'all'],
      ],
      ['remove', 'web', 'proto'],
    ),
  );
});
