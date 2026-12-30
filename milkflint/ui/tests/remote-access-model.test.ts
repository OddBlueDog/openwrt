// The Remote access page's sections, from its settings: moving the tunnels,
// the checks on the ports and addresses, what each switch opens for both
// servers (WireGuard's and OpenVPN's), the guest and VLAN networks, OpenVPN's
// devices and a server written in LuCI, and off against Remove.
import { awgLines, newAwg, readAwg, validAwg } from '../src/lib/api/amneziawg.ts';
import { fitsQr, qrModules } from '../src/lib/qr.ts';
import { parseConf } from '../src/lib/api/wireguard.ts';
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  activeDdnsHosts,
  confFileName,
  describe,
  drift,
  endpointChoices,
  endpointHost,
  endpointNotices,
  freeAddress,
  isFixedAddress,
  isTcpProto,
  managedPush,
  moveOvpnTo,
  moveTo,
  newOvpnSection,
  newPeerSection,
  nextOvpnIp,
  nextPeerIp,
  type OvpnDeviceForm,
  ovpnTarget,
  parseServer,
  peerConfig,
  type PeerForm,
  rangeOf,
  reachOf,
  removal,
  type ServerData,
  serverErrors,
  type ServerForm,
  subnetOf,
  summary,
  toChanges,
  wanted,
} from '../src/features/remote-access/model.ts';
import { ipToInt } from '../src/lib/api/network.ts';
import { deviceConfig } from '../src/lib/api/openvpn.ts';
import type { Wanted } from '../src/lib/api/owned.ts';
import { applied, presentOf, section } from './uci-fixture.ts';
import { hostOf } from '../src/features/remote-access/rows.ts';

// the form's checks, by the keys the page shows them under
const validate = serverErrors;

const KEY = `${'a'.repeat(42)}A=`;
const OTHER = `${'b'.repeat(42)}E=`;

const peer = (over: Partial<PeerForm> = {}): PeerForm => ({
  section: 'wg_in_device1',
  name: 'Phone',
  ip: '10.42.17.2',
  otherIps: [],
  enabled: true,
  publicKey: KEY,
  privateKey: OTHER,
  presharedKey: '',
  ...over,
});

const device = (over: Partial<OvpnDeviceForm> = {}): OvpnDeviceForm => ({
  section: 'ovpn_in_0a1b2c3d',
  name: 'Laptop',
  ip: '10.43.9.2',
  enabled: true,
  ...over,
});

const form = (over: Partial<ServerForm> = {}): ServerForm => ({
  enabled: true,
  address: '10.42.17.1',
  prefix: 24,
  extraAddresses: [],
  port: '51820',
  endpoint: '',
  internet: true,
  lan: true,
  networks: [],
  admin: false,
  between: false,
  privateKey: KEY,
  peers: [peer()],
  ovpnEnabled: false,
  ovpnPort: '1194',
  ovpnTcp: false,
  ovpnAddress: '10.43.9.1',
  ovpnPrefix: 24,
  ovpnExtraPush: [],
  ovpnDevices: [],
  ...over,
});

/** Both servers on, an OpenVPN device each. */
const both = (over: Partial<ServerForm> = {}): ServerForm => form({ ovpnEnabled: true, ovpnDevices: [device()], ...over });

const data = (f: ServerForm = form(), over: Partial<ServerData> = {}): ServerData => ({
  installed: true,
  exists: false,
  ovpnInstalled: true,
  ovpnExists: false,
  form: f,
  publicKey: OTHER,
  present: { network: [], firewall: [], milkflint: [], openvpn: [] },
  wanZone: 'wan',
  lanZone: 'lan',
  lan: { ip: ipToInt('192.168.1.1') ?? 0, prefix: 24 },
  extras: [],
  taken: [{ ip: ipToInt('10.64.0.1') ?? 0, prefix: 16, name: 'VPN' }],
  wan: { ipv4: '203.0.113.5', ipv6: undefined, gateway: undefined },
  dnsIntercept: false,
  portsInUse: { udp: [], tcp: [] },
  forwards: [],
  tunnels: [],
  ...over,
});

/** A guest network and a VLAN network, as the Guest Wi-Fi and VLANs pages make them. */
const EXTRAS: ServerData['extras'] = [
  { id: 'guest', label: 'Visitors', range: { ip: ipToInt('192.168.9.1') ?? 0, prefix: 24 } },
  { id: 'net1', label: 'Cameras', range: { ip: ipToInt('192.168.20.1') ?? 0, prefix: 24 } },
];

const get = (w: readonly Wanted[], name: string, config?: string): Wanted => {
  const s = w.find((x) => x.name === name && (config === undefined || x.config === config));
  assert.ok(s !== undefined, name);
  return s;
};
const onRouter = (f: ServerForm, over: Partial<ServerData> = {}): ServerData['present'] => {
  const p = presentOf(wanted(f, data(f, over)));
  return {
    network: p['network'] ?? [],
    firewall: p['firewall'] ?? [],
    milkflint: p['milkflint'] ?? [],
    openvpn: p['openvpn'] ?? [],
  };
};

test('moving the tunnel keeps each device’s host number', () => {
  const moved = moveTo(form({ peers: [peer({ ip: '10.42.17.2' }), peer({ section: 'b', ip: '10.42.17.200' })] }), '10.99.3.1');
  assert.equal(moved.address, '10.99.3.1');
  assert.deepEqual(
    moved.peers.map((p) => p.ip),
    ['10.99.3.2', '10.99.3.200'],
  );
});

test('on a wider network, the host part kept is all of it', () => {
  const f = form({ address: '10.42.0.1', prefix: 16, peers: [peer({ ip: '10.42.7.9' })] });
  assert.equal(moveTo(f, '10.43.0.1').peers[0]?.ip, '10.43.7.9');
});

test('half-typed addresses move nothing', () => {
  const f = form();
  assert.deepEqual(moveTo(f, '10.42').peers, f.peers);
  assert.equal(moveTo(f, '10.42').address, '10.42');
  const odd = form({ peers: [peer({ ip: 'typing' })] });
  assert.equal(moveTo(odd, '10.99.3.1').peers[0]?.ip, 'typing');
});

test('its UDP port can’t be one in use, or one a port forward sends on', () => {
  const error = (f: Partial<ServerForm>, d: Partial<ServerData> = {}): string | undefined =>
    validate(form(f), data(form(f), d))['port'];
  assert.equal(error({}), undefined);
  for (const port of ['0', '65536', 'x', '']) assert.notEqual(error({ port }), undefined, port);
  assert.match(error({}, { portsInUse: { udp: [51820], tcp: [] } }) ?? '', /already uses/);
  for (const spec of ['51820', '51000-52000', '51000:52000', '80 51820']) {
    assert.match(error({}, { forwards: [{ name: 'Game', port: spec }] }) ?? '', /“Game”/, spec);
  }
  for (const spec of ['51821', '51000-51819', '80 443', '']) {
    assert.equal(error({}, { forwards: [{ name: 'Game', port: spec }] }), undefined, spec);
  }
});

test('an inactive server does not need a free port to save or to turn off', () => {
  const busy = { portsInUse: { udp: [51820], tcp: [443] }, exists: true, ovpnExists: true };
  const saved = both({ ovpnTcp: true, ovpnPort: '443' });
  const d = data(saved, busy);
  const off = { ...saved, enabled: false, ovpnEnabled: false };
  assert.deepEqual(validate(off, d), {});
  assert.match(validate({ ...off, enabled: true }, d)['port'] ?? '', /already uses/);
  assert.match(validate({ ...off, ovpnEnabled: true }, d)['ovpnPort'] ?? '', /web interface/);
  // A forward also matters only to a server which will listen.
  const forwarded = data(saved, { forwards: [{ name: 'Other router', port: '51820' }] });
  const openvpn = { ...saved, enabled: false };
  assert.deepEqual(validate(openvpn, forwarded), {});
  assert.match(validate(saved, forwarded)['port'] ?? '', /Other router/);
  // Keep invalid port numbers out of the saved configuration even while off.
  assert.notEqual(validate({ ...off, port: '65536' }, d)['port'], undefined);
  assert.notEqual(validate({ ...off, ovpnPort: '0' }, d)['ovpnPort'], undefined);
});

test('the router’s address: private, not an end of its network, not on another network', () => {
  const error = (over: Partial<ServerForm>): string | undefined => validate(form(over), data(form(over)))['address'];
  assert.equal(error({ address: '172.31.0.1' }), undefined);
  assert.notEqual(error({ address: '172.32.0.1' }), undefined);
  assert.notEqual(error({ address: '8.8.8.8' }), undefined);
  assert.notEqual(error({ address: 'nope' }), undefined);
  assert.match(error({ address: '10.42.17.0' }) ?? '', /first or last/);
  assert.match(error({ address: '10.42.17.255' }) ?? '', /first or last/);
  assert.match(error({ address: '192.168.1.9' }) ?? '', /home network/);
  assert.match(error({ address: '10.64.200.1' }) ?? '', /VPN network/);
});

test('its devices: unique names and addresses, inside the network, real keys', () => {
  const errors = (peers: PeerForm[]): Record<string, string | undefined> => validate(form({ peers }), data(form({ peers })));
  assert.deepEqual(errors([peer(), peer({ section: 's2', name: 'Laptop', ip: '10.42.17.3' })]), {});
  assert.notEqual(errors([peer(), peer({ section: 's2', name: 'PHONE ', ip: '10.42.17.3' })])['peer-s2-name'], undefined);
  assert.equal(
    errors([peer({ name: '' }), peer({ section: 's2', name: '', ip: '10.42.17.3' })])['peer-s2-name'],
    undefined,
    'blank names may repeat',
  );
  assert.match(errors([peer(), peer({ section: 's2', name: 'L', ip: '10.42.17.2' })])['peer-s2-ip'] ?? '', /Another device/);
  for (const ip of ['10.42.18.2', '10.42.17.1', '10.42.17.0', '10.42.17.255', 'x']) {
    assert.notEqual(errors([peer({ ip })])['peer-wg_in_device1-ip'], undefined, ip);
  }
  assert.notEqual(errors([peer({ publicKey: 'x' })])['peer-wg_in_device1-key'], undefined);
});

test('what each switch opens', () => {
  const closed = wanted(form({ internet: false, lan: false }), data());
  const zone = get(closed, 'wg_in', 'firewall').values;
  assert.equal(zone['input'], 'REJECT');
  assert.equal(zone['forward'], 'REJECT');
  assert.ok(!closed.some((s) => s.type === 'forwarding'));
  const open = wanted(form({ admin: true, between: true }), data());
  assert.equal(get(open, 'wg_in', 'firewall').values['input'], 'ACCEPT');
  assert.equal(get(open, 'wg_in', 'firewall').values['forward'], 'ACCEPT');
  assert.equal(get(open, 'wg_in_wan').values['dest'], 'wan');
  assert.equal(get(open, 'wg_in_lan').values['dest'], 'lan');
  assert.equal(get(open, 'wg_in_port').values['dest_port'], '51820');
  assert.equal(get(open, 'wg_in_port').values['src'], 'wan');
  // DNS from the router, whichever switches are off
  assert.equal(get(closed, 'wg_in_dns').values['dest_port'], '53');
});

test('a switch turned off takes its forwarding out', () => {
  const f = form({ lan: false });
  const changes = toChanges(f, data(f, { present: onRouter(form()) }));
  assert.deepEqual(changes, [{ op: 'delete', config: 'firewall', section: 'wg_in_lan' }]);
});

test('off keeps every part, turned off, and closes the port', () => {
  const f = form({ enabled: false });
  const w = wanted(f, data(f));
  assert.equal(get(w, 'wg_in', 'network').values['disabled'], '1');
  assert.equal(get(w, 'wg_in', 'firewall').values['enabled'], '0');
  assert.equal(get(w, 'wg_in_port').values['enabled'], '0');
  assert.equal(get(w, 'wg_in_dns').values['enabled'], '0');
  assert.equal(get(w, 'wg_in_wan').values['enabled'], '0');
  get(w, 'wg_in_device1');
  const changes = toChanges(f, data(f, { present: onRouter(form()) }));
  assert.ok(!changes.some((c) => c.op === 'delete'), 'off deletes nothing');
});

test('Remove deletes every part, what LuCI added included, and nothing else', () => {
  const f = form({ endpoint: 'home.example.com' });
  const present = onRouter(f, { dnsIntercept: true });
  present.network.push(section('wireguard_wg_in', 'cfg0abc'), section('interface', 'lan'));
  present.firewall.push(section('rule', 'Allow-Ping'));
  present.milkflint.push(section('dns', 'dns'));
  const left = applied(
    { network: present.network, firewall: present.firewall, milkflint: present.milkflint, openvpn: present.openvpn },
    removal(data(f, { present })),
  );
  assert.deepEqual(
    left['network']?.map((s) => s['.name']),
    ['lan'],
  );
  assert.deepEqual(
    left['firewall']?.map((s) => s['.name']),
    ['Allow-Ping'],
  );
  assert.deepEqual(
    left['milkflint']?.map((s) => s['.name']),
    ['dns'],
  );
});

test('addresses and networks set in LuCI are kept', () => {
  const f = form({ extraAddresses: ['fd42::1/64'], peers: [peer({ otherIps: ['192.168.50.0/24'] })] });
  const w = wanted(f, data(f));
  assert.deepEqual(get(w, 'wg_in', 'network').values['addresses'], ['10.42.17.1/24', 'fd42::1/64']);
  assert.deepEqual(get(w, 'wg_in_device1').values['allowed_ips'], ['10.42.17.2/32', '192.168.50.0/24']);
});

test('a device with no private key here, or paused, is written as it is', () => {
  const f = form({ peers: [peer({ privateKey: '', enabled: false, name: ' ' })] });
  const v = get(wanted(f, data(f)), 'wg_in_device1').values;
  assert.equal(v['private_key'], undefined);
  assert.equal(v['disabled'], '1');
  assert.equal(v['description'], undefined);
});

test('the DNS page’s intercept comes along while it’s on, and goes with the zone', () => {
  const on = wanted(form(), data(form(), { dnsIntercept: true }));
  assert.equal(get(on, 'milkflint_dns_intercept_wg_in').values['src'], 'wg_in');
  // with the server off it isn't there, as the DNS page has it (that page deletes one turned off)
  const off = wanted(form({ enabled: false }), data(form(), { dnsIntercept: true }));
  assert.ok(!off.some((s) => s.name === 'milkflint_dns_intercept_wg_in'));
  const f = form();
  const present = onRouter(f, { dnsIntercept: true });
  assert.deepEqual(toChanges(f, data(f, { present })), [
    { op: 'delete', config: 'firewall', section: 'milkflint_dns_intercept_wg_in' },
  ]);
});

test('an upgrade’s enabled 1 on every firewall rule is no drift; a rule turned off elsewhere is', () => {
  // features/luci/uci-defaults fills enabled '1' into every rule after an upgrade, as LuCI's Firewall page saves it
  const f = form();
  const present = onRouter(f);
  const rules = present.firewall.filter((s) => s['.type'] === 'rule');
  assert.ok(rules.some((s) => s['.name'] === 'wg_in_port'));
  for (const r of rules) r['enabled'] = '1';
  const d = data(f, { present, exists: true });
  assert.deepEqual(drift(d), []);
  assert.deepEqual(toChanges(f, d), []);
  const port = rules.find((s) => s['.name'] === 'wg_in_port');
  assert.ok(port !== undefined);
  port['enabled'] = '0';
  assert.deepEqual(drift(d), [{ op: 'unset', config: 'firewall', section: 'wg_in_port', options: ['enabled'] }]);
});

test('the hostname devices connect to is kept beside it, and removed when cleared', () => {
  const named = form({ endpoint: ' home.example.com ' });
  const present = onRouter(named);
  assert.equal(present.milkflint[0]?.['endpoint'], 'home.example.com');
  const now = form();
  assert.deepEqual(toChanges(now, data(now, { present })), [{ op: 'delete', config: 'milkflint', section: 'remote_access' }]);
});

test('the next save with the same settings changes nothing', () => {
  for (const f of [
    form(),
    form({ enabled: false }),
    form({ admin: true, between: true, internet: false, lan: false }),
    form({ endpoint: 'x.example.com', peers: [] }),
  ]) {
    for (const dnsIntercept of [false, true]) {
      const d = data(f, { present: onRouter(f, { dnsIntercept }), exists: true, dnsIntercept });
      assert.deepEqual(toChanges(f, d), []);
      assert.deepEqual(drift(d), []);
    }
  }
});

test('a new tunnel’s network is free, and a new device gets the next free address', () => {
  const server = data();
  // As in loadServer, reserve the other tunnel even when it's switched off.
  const ovpn = { ip: ipToInt(server.form.ovpnAddress) ?? 0, prefix: server.form.ovpnPrefix };
  for (let i = 0; i < 50; i++) {
    const ip = freeAddress(server, ovpn);
    assert.match(ip, /^10\.\d+\.\d+\.1$/);
    assert.equal(validate(form({ address: ip, peers: [] }), server)['address'], undefined, ip);
  }
  assert.equal(nextPeerIp(form({ peers: [] })), '10.42.17.2');
  assert.equal(nextPeerIp(form({ peers: [peer(), peer({ ip: '10.42.17.4' })] })), '10.42.17.3');
  assert.equal(nextPeerIp(form({ address: '10.42.17.2', peers: [] })), '10.42.17.1');
  assert.equal(nextPeerIp(form({ address: '10.42.17.1', prefix: 30, peers: [peer({ ip: '10.42.17.2' })] })), undefined);
  assert.equal(nextPeerIp(form({ address: 'x' })), undefined);
  const d = data(form(), {
    present: { network: [section('wireguard_wg_in', 'wg_in_device2')], firewall: [], milkflint: [], openvpn: [] },
  });
  assert.equal(newPeerSection(form(), d), 'wg_in_device3');
});

test('how the internet reaches it', () => {
  const reach = (ipv4: string | undefined): string => reachOf({ ipv4, ipv6: undefined, gateway: undefined });
  assert.equal(reach(undefined), 'none');
  assert.equal(reach('203.0.113.5'), 'public');
  assert.equal(reach('192.168.0.5'), 'private');
  assert.equal(reach('10.1.1.1'), 'private');
  assert.equal(reach('172.16.0.1'), 'private');
  assert.equal(reach('172.32.0.1'), 'public');
  assert.equal(reach('100.64.0.1'), 'shared');
  assert.equal(reach('100.127.255.254'), 'shared');
  assert.equal(reach('100.128.0.1'), 'public');
  assert.equal(reach('100.63.255.255'), 'public');
});

test('a device’s config: everything through home, or only home’s networks', () => {
  const p = peer();
  const all = peerConfig(p, form(), data(), true) ?? '';
  assert.match(all, /AllowedIPs = 0\.0\.0\.0\/0, ::\/0/);
  assert.match(all, /Endpoint = 203\.0\.113\.5:51820/);
  assert.match(all, /Address = 10\.42\.17\.2\/32/);
  assert.match(all, /DNS = 10\.42\.17\.1/);
  const split = peerConfig(p, form({ endpoint: 'home.example.com' }), data(), false) ?? '';
  assert.match(split, /AllowedIPs = 10\.42\.17\.0\/24, 192\.168\.1\.0\/24/);
  assert.match(split, /Endpoint = home\.example\.com:51820/);
  // nothing to make one from
  assert.equal(peerConfig(peer({ privateKey: '' }), form(), data(), true), undefined);
  assert.equal(peerConfig(p, form(), data(form(), { publicKey: undefined }), true), undefined);
  assert.equal(
    peerConfig(p, form(), data(form(), { wan: { ipv4: undefined, ipv6: undefined, gateway: undefined } }), true),
    undefined,
  );
});

test('names and subnets', () => {
  assert.equal(subnetOf('10.42.17.9', 24), '10.42.17.0/24');
  assert.equal(subnetOf('x', 24), '');
  assert.equal(confFileName(peer({ name: 'Tom’s phone (new one!)' })), 'Tom-s-phone-new.conf');
  assert.equal(confFileName(peer({ name: '', ip: '10.0.0.2' })), 'Device-10.0.0.2.conf');
  assert.equal(confFileName(peer({ name: '💥' })), 'home.conf');
});

// ---- OpenVPN ----

const OPENVPN_DIR = '/etc/openvpn/ovpn_in';

test('the OpenVPN server as OpenWrt’s init runs it: its own tun device, certificates, and DNS and routes pushed', () => {
  const f = both();
  const w = wanted(f, data(f));
  const v = get(w, 'ovpn_in', 'openvpn').values;
  assert.equal(get(w, 'ovpn_in', 'openvpn').type, 'openvpn');
  assert.deepEqual(
    {
      enabled: v['enabled'],
      dev: v['dev'],
      dev_type: v['dev_type'],
      port: v['port'],
      proto: v['proto'],
      topology: v['topology'],
      server: v['server'],
      dh: v['dh'],
      ccd_exclusive: v['ccd_exclusive'],
      explicit_exit_notify: v['explicit_exit_notify'],
      multihome: v['multihome'],
      persist_key: v['persist_key'],
      status: v['status'],
      status_version: v['status_version'],
    },
    {
      enabled: '1',
      dev: 'ovpn_in',
      dev_type: 'tun',
      port: '1194',
      proto: 'udp6',
      topology: 'subnet',
      server: '10.43.9.0 255.255.255.0 nopool',
      dh: 'none',
      ccd_exclusive: '1',
      explicit_exit_notify: '1',
      // answers from the address asked (a device at home asking the WAN address)
      multihome: '1',
      // OpenVPN 2.7 keeps keys anyway and warns of it
      persist_key: undefined,
      status: '/var/run/openvpn.ovpn_in.status 5',
      status_version: '2',
    },
  );
  assert.equal(v['ca'], `${OPENVPN_DIR}/ca.crt`);
  assert.equal(v['cert'], `${OPENVPN_DIR}/server.crt`);
  assert.equal(v['key'], `${OPENVPN_DIR}/server.key`);
  assert.equal(v['tls_crypt_v2'], `${OPENVPN_DIR}/tc2-server.key`);
  assert.equal(v['client_config_dir'], `${OPENVPN_DIR}/ccd`);
  assert.equal(v['user'], 'nobody');
  assert.equal(v['group'], 'nogroup');
  assert.deepEqual(v['push'], ['dhcp-option DNS 10.43.9.1', 'route 192.168.1.0 255.255.255.0']);
  // so fw4 and LuCI see its device
  assert.deepEqual(get(w, 'ovpn_in', 'network').values, { proto: 'none', device: 'ovpn_in', disabled: undefined });
  const zone = get(w, 'ovpn_in', 'firewall').values;
  assert.deepEqual(zone['network'], ['ovpn_in']);
  assert.equal(get(w, 'ovpn_in_port').values['proto'], 'udp');
  assert.equal(get(w, 'ovpn_in_port').values['dest_port'], '1194');
  assert.equal(get(w, 'ovpn_in_port').values['src'], 'wan');
  assert.equal(get(w, 'ovpn_in_dns').values['dest_port'], '53');
  assert.equal(get(w, 'ovpn_in_wan').values['dest'], 'wan');
  assert.equal(get(w, 'ovpn_in_lan').values['dest'], 'lan');
});

test('one set of switches for both servers’ zones', () => {
  const f = both({ admin: true, between: true, internet: false, lan: false });
  const w = wanted(f, data(f));
  for (const z of ['wg_in', 'ovpn_in']) {
    assert.equal(get(w, z, 'firewall').values['input'], 'ACCEPT', z);
    assert.equal(get(w, z, 'firewall').values['forward'], 'ACCEPT', z);
  }
  // each zone's policy covers its own devices; a forwarding each way lets one server's reach the other's
  assert.deepEqual(
    w.filter((s) => s.type === 'forwarding').map((s) => [s.name, s.values['src'], s.values['dest']]),
    [
      ['wg_in_ovpn_in', 'wg_in', 'ovpn_in'],
      ['ovpn_in_wg_in', 'ovpn_in', 'wg_in'],
    ],
  );
  // a route to WireGuard's tunnel, none to a home network they can't reach
  assert.deepEqual(get(w, 'ovpn_in', 'openvpn').values['push'], ['dhcp-option DNS 10.43.9.1', 'route 10.42.17.0 255.255.255.0']);
  // and WireGuard's devices, sent only home's networks, get OpenVPN's tunnel
  const conf = peerConfig(peer(), f, data(f), false) ?? '';
  assert.match(conf, /AllowedIPs = 10\.42\.17\.0\/24, 10\.43\.9\.0\/24/);
});

test('the two servers’ devices reach each other only while both run and Each other is on', () => {
  for (const over of [{ between: false }, { enabled: false }, { ovpnEnabled: false }]) {
    const f = both({ between: true, internet: false, lan: false, ...over });
    const w = wanted(f, data(f));
    assert.ok(!w.some((s) => s.type === 'forwarding'), JSON.stringify(over));
    assert.ok(!JSON.stringify(get(w, 'ovpn_in', 'openvpn').values['push']).includes('10.42.17.0'), JSON.stringify(over));
    // the forwardings a save made while both ran are deleted
    const before = both({ between: true, internet: false, lan: false });
    const present = onRouter(before);
    const changes = toChanges(f, data(f, { present, exists: true, ovpnExists: true }));
    assert.ok(
      changes.some((c) => c.op === 'delete' && 'section' in c && c.section === 'wg_in_ovpn_in'),
      JSON.stringify(over),
    );
  }
});

test('over TCP: tcp6-server, its rule TCP, no exit notification or multihome', () => {
  const f = both({ ovpnTcp: true, ovpnPort: '8443' });
  const w = wanted(f, data(f));
  assert.equal(get(w, 'ovpn_in', 'openvpn').values['proto'], 'tcp6-server');
  assert.equal(get(w, 'ovpn_in', 'openvpn').values['explicit_exit_notify'], undefined);
  assert.equal(get(w, 'ovpn_in', 'openvpn').values['multihome'], undefined);
  assert.equal(get(w, 'ovpn_in_port').values['proto'], 'tcp');
  assert.equal(get(w, 'ovpn_in_port').values['dest_port'], '8443');
});

test('OpenVPN’s port: free for its protocol, not WireGuard’s, not the router’s own TCP ports', () => {
  const error = (f: Partial<ServerForm>, d: Partial<ServerData> = {}): string | undefined =>
    validate(both(f), data(both(f), d))['ovpnPort'];
  assert.equal(error({}), undefined);
  for (const ovpnPort of ['0', '65536', 'x']) assert.notEqual(error({ ovpnPort }), undefined, ovpnPort);
  assert.match(error({ ovpnPort: '51820' }) ?? '', /WireGuard/);
  assert.match(error({ ovpnPort: '051820' }) ?? '', /WireGuard/);
  assert.match(error({ port: '01194' }) ?? '', /WireGuard/);
  // over TCP the same number is another port; and with WireGuard off nothing clashes
  assert.equal(error({ ovpnPort: '51820', ovpnTcp: true }), undefined);
  assert.equal(error({ ovpnPort: '51820', enabled: false }), undefined);
  // over TCP: whatever the router listens on, named when it's one of its usual ports
  const listening = { portsInUse: { udp: [], tcp: [22, 443, 2222] } };
  assert.match(error({ ovpnTcp: true, ovpnPort: '443' }, listening) ?? '', /web interface/);
  assert.match(error({ ovpnTcp: true, ovpnPort: '22' }, listening) ?? '', /SSH/);
  // a second SSH server's port: opened for OpenVPN, it would be SSH answering the internet
  assert.match(error({ ovpnTcp: true, ovpnPort: '2222' }, listening) ?? '', /already uses this TCP port/);
  assert.equal(error({ ovpnPort: '2222' }, listening), undefined, 'a TCP listener isn’t a UDP port');
  // the web interface moved off 443: free for OpenVPN
  assert.equal(error({ ovpnTcp: true, ovpnPort: '443' }, { portsInUse: { udp: [], tcp: [22] } }), undefined);
  assert.match(error({}, { portsInUse: { udp: [1194], tcp: [] } }) ?? '', /already uses this UDP port/);
  assert.equal(error({ ovpnTcp: true }, { portsInUse: { udp: [1194], tcp: [] } }), undefined, 'a UDP socket isn’t a TCP port');
  // a port forward only for its protocol
  assert.match(error({}, { forwards: [{ name: 'Game', port: '1194', proto: ['udp'] }] }) ?? '', /“Game”/);
  assert.equal(error({}, { forwards: [{ name: 'Web', port: '1194', proto: ['tcp'] }] }), undefined);
  assert.match(error({ ovpnTcp: true }, { forwards: [{ name: 'Web', port: '1194', proto: ['tcp'] }] }) ?? '', /“Web”/);
  assert.match(error({}, { forwards: [{ name: 'Any', port: '1000-2000' }] }) ?? '', /“Any”/);
  // WireGuard's check only counts forwards that carry UDP
  assert.equal(validate(form(), data(form(), { forwards: [{ name: 'Web', port: '51820', proto: ['tcp'] }] }))['port'], undefined);
});

test('OpenVPN’s tunnel: the router at its first address, apart from WireGuard’s and the other networks', () => {
  const error = (over: Partial<ServerForm>): string | undefined => validate(both(over), data(both(over)))['ovpnAddress'];
  assert.equal(error({}), undefined);
  assert.match(error({ ovpnAddress: '10.43.9.7', ovpnDevices: [] }) ?? '', /first address: 10\.43\.9\.1/);
  assert.match(error({ ovpnAddress: '192.168.1.1' }) ?? '', /home network/);
  assert.match(error({ ovpnAddress: '8.8.8.1' }) ?? '', /A private address/);
  assert.match(error({ ovpnAddress: '10.42.17.1', ovpnDevices: [] }) ?? '', /WireGuard’s tunnel/);
  assert.match(
    validate(both({ ovpnAddress: '10.42.17.1', ovpnDevices: [] }), data())['address'] ?? '',
    /OpenVPN’s tunnel/,
    'both fields say so',
  );
  // not checked on an image without OpenVPN that has none set up
  assert.equal(validate(form({ ovpnAddress: '10.42.17.1' }), data(form(), { ovpnInstalled: false }))['ovpnAddress'], undefined);
});

test('OpenVPN’s devices: a section each, named for its certificate; paused is enabled 0', () => {
  const f = both({
    ovpnDevices: [device(), device({ section: 'ovpn_in_ffff0000', name: ' ', ip: '10.43.9.3', enabled: false })],
  });
  const w = wanted(f, data(f));
  const a = get(w, 'ovpn_in_0a1b2c3d', 'openvpn');
  assert.equal(a.type, 'ovpn_device');
  assert.deepEqual(a.values, { server: 'ovpn_in', name: 'Laptop', ip: '10.43.9.2', enabled: undefined });
  assert.deepEqual(get(w, 'ovpn_in_ffff0000', 'openvpn').values, {
    server: 'ovpn_in',
    name: undefined,
    ip: '10.43.9.3',
    enabled: '0',
  });
});

test('one list of devices: names unique across both kinds, each address in its own tunnel', () => {
  const errors = (devices: OvpnDeviceForm[]): Record<string, string | undefined> =>
    validate(both({ ovpnDevices: devices }), data(both({ ovpnDevices: devices })));
  assert.deepEqual(errors([device()]), {});
  assert.match(errors([device({ name: 'phone' })])['ovpn-ovpn_in_0a1b2c3d-name'] ?? '', /Another device/);
  assert.match(errors([device(), device({ section: 'ovpn_in_2', name: 'B' })])['ovpn-ovpn_in_2-ip'] ?? '', /Another device/);
  for (const ip of ['10.42.17.5', '10.43.9.1', '10.43.9.0', '10.43.9.255', 'x'])
    assert.notEqual(errors([device({ ip })])['ovpn-ovpn_in_0a1b2c3d-ip'], undefined, ip);
  // the same host number in the other tunnel is fine
  assert.equal(errors([device({ ip: '10.43.9.2' })])['peer-wg_in_device1-ip'], undefined);
});

test('a new OpenVPN device: the next free address, and a section name never had before', () => {
  assert.equal(nextOvpnIp(both()), '10.43.9.3');
  assert.equal(nextOvpnIp(form()), '10.43.9.2');
  const ids = ['0a1b2c3d', 'deadbeef', '12345678'];
  const d = data(both(), {
    present: { network: [], firewall: [], milkflint: [], openvpn: [section('ovpn_device', 'ovpn_in_deadbeef')] },
  });
  // one in the form and one on the router are both skipped
  assert.equal(
    newOvpnSection(both(), d, () => ids.shift() ?? 'ffffffff'),
    'ovpn_in_12345678',
  );
});

test('guest and VLAN networks: a forwarding from each server, a route for OpenVPN, in WireGuard’s home-only config', () => {
  const f = both({ networks: ['guest', 'net1', 'guest3'] });
  const d = data(f, { extras: EXTRAS });
  const w = wanted(f, d);
  for (const server of ['wg_in', 'ovpn_in'])
    for (const zone of ['guest', 'net1']) {
      const fwd = get(w, `${server}_${zone}`);
      assert.equal(fwd.type, 'forwarding');
      assert.deepEqual(fwd.values, { src: server, dest: zone, enabled: undefined });
    }
  // one that has no zone any more gets nothing
  assert.ok(!w.some((s) => s.name.endsWith('_guest3')));
  assert.deepEqual(get(w, 'ovpn_in', 'openvpn').values['push'], [
    'dhcp-option DNS 10.43.9.1',
    'route 192.168.1.0 255.255.255.0',
    'route 192.168.9.0 255.255.255.0',
    'route 192.168.20.0 255.255.255.0',
  ]);
  const split = peerConfig(peer(), f, d, false) ?? '';
  assert.match(split, /AllowedIPs = 10\.42\.17\.0\/24, 192\.168\.1\.0\/24, 192\.168\.9\.0\/24, 192\.168\.20\.0\/24/);
  // turning one off takes both servers' forwardings out, and its route
  const less = both({ networks: ['guest'] });
  const changes = toChanges(
    less,
    data(less, { extras: EXTRAS, present: onRouter(f, { extras: EXTRAS }), exists: true, ovpnExists: true }),
  );
  assert.deepEqual(
    changes
      .filter((c) => c.op === 'delete')
      .map((c) => ('section' in c ? c.section : ''))
      .sort(),
    ['ovpn_in_net1', 'wg_in_net1'],
  );
  assert.ok(changes.some((c) => c.op === 'set' && c.config === 'openvpn' && c.section === 'ovpn_in'));
  // the summary names it
  assert.ok(summary(f, less, d).includes('Devices can no longer reach Cameras.'));
  assert.ok(describe(f, d).some((l) => l.ok && l.text === 'Devices can reach Visitors and Cameras.'));
});

test('OpenVPN off keeps every part, turned off, and closes its port; WireGuard isn’t written until it’s used', () => {
  const f = both({ ovpnEnabled: false, enabled: false, peers: [] });
  const w = wanted(f, data(f, { ovpnExists: true }));
  assert.equal(get(w, 'ovpn_in', 'openvpn').values['enabled'], '0');
  assert.equal(get(w, 'ovpn_in', 'network').values['disabled'], '1');
  assert.equal(get(w, 'ovpn_in', 'firewall').values['enabled'], '0');
  assert.equal(get(w, 'ovpn_in_port').values['enabled'], '0');
  assert.equal(get(w, 'ovpn_in_wan').values['enabled'], '0');
  get(w, 'ovpn_in_0a1b2c3d');
  assert.ok(!w.some((s) => s.name.startsWith('wg_in')), 'no WireGuard parts for a server never used');
  const on = both();
  const changes = toChanges(f, data(f, { present: onRouter(on), exists: true, ovpnExists: true }));
  assert.ok(!changes.some((c) => c.op === 'delete' && c.config !== 'network'), 'off deletes nothing of OpenVPN’s');
});

test('an OpenVPN server written in LuCI or by hand keeps what this page doesn’t manage', () => {
  const f = both({ ovpnExtraPush: ['dhcp-option DOMAIN lan'] });
  const present = onRouter(f);
  const server = present.openvpn.find((s) => s['.name'] === 'ovpn_in');
  assert.ok(server !== undefined);
  // LuCI's spelling of the same protocol and network, a louder log, an option of its own
  server['proto'] = 'udp';
  server['server'] = '10.43.9.0 255.255.255.0';
  server['verb'] = '5';
  server['keepalive'] = '20 120';
  server['max_clients'] = '10';
  const d = data(f, { present, exists: true, ovpnExists: true });
  assert.deepEqual(toChanges(f, d), []);
  assert.deepEqual(drift(d), []);
  // a change of protocol does write it, the rest stays
  const tcp = both({ ovpnExtraPush: ['dhcp-option DOMAIN lan'], ovpnTcp: true });
  const set = toChanges(tcp, d).find((c) => c.op === 'set' && c.config === 'openvpn' && c.section === 'ovpn_in');
  assert.ok(set?.op === 'set');
  assert.equal(set.values['proto'], 'tcp6-server');
  assert.equal(set.values['verb'], undefined);
  assert.equal(set.values['max_clients'], undefined);
});

test('reading OpenVPN’s settings back', () => {
  assert.deepEqual(parseServer('10.43.9.0 255.255.255.0 nopool'), { address: '10.43.9.1', prefix: 24 });
  assert.deepEqual(parseServer('10.8.0.0 255.255.0.0'), { address: '10.8.0.1', prefix: 16 });
  assert.equal(parseServer(undefined), undefined);
  assert.equal(parseServer('nonsense'), undefined);
  for (const p of ['tcp', 'tcp-server', 'tcp6-server', 'TCP4-server']) assert.ok(isTcpProto(p), p);
  for (const p of ['udp', 'udp6', undefined]) assert.ok(!isTcpProto(p), String(p));
  assert.ok(managedPush('route 192.168.1.0 255.255.255.0'));
  assert.ok(managedPush('dhcp-option DNS 10.43.9.1'));
  assert.ok(!managedPush('dhcp-option DOMAIN lan'));
  assert.ok(!managedPush('redirect-gateway def1'));
  assert.deepEqual(rangeOf(section('interface', 'guest', { ipaddr: '192.168.9.1/24' })), {
    ip: ipToInt('192.168.9.1'),
    prefix: 24,
  });
  assert.deepEqual(rangeOf(section('interface', 'net1', { ipaddr: '192.168.20.1', netmask: '255.255.254.0' })), {
    ip: ipToInt('192.168.20.1'),
    prefix: 23,
  });
  assert.equal(rangeOf(section('interface', 'x')), undefined);
});

test('the next save with the same settings changes nothing, with OpenVPN too', () => {
  for (const f of [
    both(),
    both({ ovpnEnabled: false }),
    both({ ovpnTcp: true, ovpnPort: '8443', enabled: false }),
    both({ networks: ['guest', 'net1'], admin: true, between: true }),
    form({ enabled: false, peers: [], ovpnEnabled: true }),
  ]) {
    for (const dnsIntercept of [false, true]) {
      const over = { extras: EXTRAS, dnsIntercept };
      const present = onRouter(f, over);
      const exists = present.network.some((s) => s['.name'] === 'wg_in');
      const d = data(f, { ...over, present, exists, ovpnExists: present.openvpn.some((s) => s['.name'] === 'ovpn_in') });
      assert.deepEqual(toChanges(f, d), []);
      assert.deepEqual(drift(d), []);
    }
  }
});

test('the DNS page’s intercept covers OpenVPN’s zone too', () => {
  const f = both();
  const w = wanted(f, data(f, { dnsIntercept: true }));
  assert.equal(get(w, 'milkflint_dns_intercept_ovpn_in').values['src'], 'ovpn_in');
  assert.equal(get(w, 'milkflint_dns_intercept_ovpn_in').values['name'], 'Intercept DNS Remote access OpenVPN (MilkFlint)');
});

test('Remove deletes both servers, OpenVPN’s devices included, and leaves other OpenVPN instances be', () => {
  const f = both({ networks: ['guest'] });
  const over = { extras: EXTRAS, dnsIntercept: true };
  const present = onRouter(f, over);
  present.openvpn.push(
    section('openvpn', 'my_client', { config: '/etc/openvpn/my.ovpn' }),
    section('ovpn_device', 'ovpn_in_dead0001', { server: 'ovpn_in' }),
  );
  const left = applied(
    { network: present.network, firewall: present.firewall, milkflint: present.milkflint, openvpn: present.openvpn },
    removal(data(f, { ...over, present, exists: true, ovpnExists: true })),
  );
  assert.deepEqual(
    left['openvpn']?.map((s) => s['.name']),
    ['my_client'],
  );
  assert.deepEqual(left['network'], []);
  assert.deepEqual(left['firewall'], []);
});

test('moving OpenVPN’s tunnel keeps each device’s host number', () => {
  const moved = moveOvpnTo(both({ ovpnDevices: [device({ ip: '10.43.9.7' })] }), '10.50.1.1');
  assert.equal(moved.ovpnAddress, '10.50.1.1');
  assert.equal(moved.ovpnDevices[0]?.ip, '10.50.1.7');
  assert.equal(moveOvpnTo(both(), '10.5').ovpnDevices[0]?.ip, '10.43.9.2');
});

test('a new tunnel stays off the other server’s', (t) => {
  const wg = { ip: ipToInt('10.42.17.1') ?? 0, prefix: 8 };
  // with the whole of 10/8 taken by the other tunnel, nothing in it is free
  assert.equal(freeAddress(data(), wg), '10.77.0.1');
  // Try OpenVPN's subnet, an existing VPN network, then a free subnet.
  const candidates: [number, number][] = [
    [43, 9],
    [64, 1],
    [42, 17],
  ];
  t.mock.method(crypto, 'getRandomValues', (bytes: Uint8Array) => {
    const octets = candidates.shift();
    assert.ok(octets);
    bytes.set([octets[0] - 16, octets[1]]);
    return bytes;
  });
  const ovpn = { ip: ipToInt('10.43.9.1') ?? 0, prefix: 24 };
  assert.equal(freeAddress(data(), ovpn), '10.42.17.1');
});

test('what a save did, for both servers', () => {
  const before = form({ peers: [] });
  const after = both({ ovpnDevices: [device()] });
  const lines = summary(before, after, data(after));
  assert.ok(lines.includes('Opened UDP port 1194 for OpenVPN, to the router only.'));
  assert.ok(lines.includes('Added Laptop (OpenVPN): open it for its file.'));
  const tcp = summary(after, both({ ovpnTcp: true, ovpnPort: '8443' }), data(after));
  assert.ok(tcp.some((l) => l.startsWith('Moved OpenVPN from UDP 1194 to TCP 8443')));
  const gone = summary(after, both({ ovpnDevices: [] }), data(after));
  assert.ok(gone.includes('Removed Laptop: its certificate no longer gets in.'));
  const off = summary(after, both({ ovpnEnabled: false }), data(after));
  assert.ok(off.some((l) => l.startsWith('Closed UDP port 1194')));
  assert.deepEqual(describe(form({ enabled: false }), data()), [
    { ok: false, text: 'Off: no port is open on the internet side, and no device can connect.' },
  ]);
  assert.ok(describe(both({ ovpnTcp: true }), data()).some((l) => l.text.startsWith('Opens TCP port 1194 for OpenVPN')));
});

test('an OpenVPN device’s file connects to the address devices use, on the server’s port and protocol', () => {
  assert.deepEqual(ovpnTarget(device(), both({ ovpnTcp: true, ovpnPort: '8443' }), data()), {
    host: '203.0.113.5',
    port: '8443',
    tcp: true,
    name: 'Laptop',
  });
  assert.equal(ovpnTarget(device(), both({ endpoint: 'home.example.com' }), data())?.host, 'home.example.com');
  assert.equal(
    ovpnTarget(device(), both(), data(both(), { wan: { ipv4: undefined, ipv6: undefined, gateway: undefined } })),
    undefined,
  );
});

test('where a device connects from: its address alone, from WireGuard’s endpoint or OpenVPN’s status', () => {
  assert.equal(hostOf('203.0.113.7:41489'), '203.0.113.7');
  assert.equal(hostOf('[2001:db8::5]:51820'), '2001:db8::5');
  // OpenVPN writes IPv6 unbracketed, with its port and protocol
  assert.equal(hostOf('udp6:2001:db8::5:1194'), '2001:db8::5');
  assert.equal(hostOf('2001:db8::5:1194'), '2001:db8::5');
  assert.equal(hostOf('::ffff:198.51.100.2:5000'), '198.51.100.2');
});

test('an OpenVPN device’s name stays on its one line of the file', () => {
  const pem = '-----BEGIN X-----\nAA==\n-----END X-----';
  const conf = deviceConfig({
    files: { ca: pem, cert: pem, key: pem, tlsCryptV2: pem, serverCn: 'milkflint-ovpn_in' },
    host: 'home.example.com',
    port: '1194',
    tcp: false,
    everything: false,
    name: 'Laptop\nredirect-gateway def1\r\nup /bin/sh',
  });
  assert.ok(!conf.split('\n').some((l) => l.startsWith('redirect-gateway') || l.startsWith('up ')));
  assert.ok(conf.includes('setenv FRIENDLY_NAME "Laptop redirect-gateway def1 up /bin/sh"\n'));
});

test('a tunnel address, a device’s address or the endpoint written with leading zeros says how to write it', () => {
  const errors = (over: Partial<ServerForm>): Record<string, string | undefined> => validate(form(over), data(form(over)));
  assert.equal(errors({ address: '10.42.17.01' })['address'], 'Write it without leading zeros: 10.42.17.1.');
  assert.equal(
    errors({ peers: [peer({ ip: '10.42.17.02' })] })['peer-wg_in_device1-ip'],
    'Write it without leading zeros: 10.42.17.2.',
  );
  assert.equal(errors({ endpoint: '203.0.113.010' })['endpoint'], 'Write it without leading zeros: 203.0.113.10.');
  assert.equal(errors({ endpoint: '203.0.113.10' })['endpoint'], undefined);
  assert.equal(errors({ endpoint: 'home.example.com' })['endpoint'], undefined);
  assert.equal(errors({ endpoint: '2001:db8::1' })['endpoint'], undefined);
  assert.equal(errors({ endpoint: 'not an address' })['endpoint'], 'A hostname (home.example.com) or an address.');
});

test('the OpenVPN server’s address and its devices’ addresses: leading zeros say how to write them', () => {
  const errors = (over: Partial<ServerForm>): Record<string, string | undefined> => validate(both(over), data(both(over)));
  assert.equal(errors({})['ovpnAddress'], undefined);
  assert.equal(errors({ ovpnAddress: '10.43.09.1' })['ovpnAddress'], 'Write it without leading zeros: 10.43.9.1.');
  assert.equal(
    errors({ ovpnDevices: [device({ ip: '10.43.9.02' })] })['ovpn-ovpn_in_0a1b2c3d-ip'],
    'Write it without leading zeros: 10.43.9.2.',
  );
  assert.equal(errors({ ovpnDevices: [device({ ip: '10.43.9.2' })] })['ovpn-ovpn_in_0a1b2c3d-ip'], undefined);
});

test('DDNS endpoint picker deduplicates dual-stack hostnames, omits paused ones, and computes Multi-WAN notices', () => {
  const ddns = [
    {
      section: 'home_v4',
      hostname: 'home.example.com',
      enabled: true,
      ipVersion: 'ipv4' as const,
      ipSource: 'network' as const,
      interfaceName: 'mfwan_lan1',
    },
    {
      section: 'home_v6',
      hostname: 'HOME.example.com',
      enabled: true,
      ipVersion: 'ipv6' as const,
      ipSource: 'network' as const,
      interfaceName: 'wan6',
    },
    {
      section: 'backup_v4',
      hostname: 'backup.example.com',
      enabled: false,
      ipVersion: 'ipv4' as const,
      ipSource: 'web' as const,
      interfaceName: 'wan',
    },
    {
      section: 'web_v4',
      hostname: 'auto.example.com',
      enabled: true,
      ipVersion: 'ipv4' as const,
      ipSource: 'web' as const,
      interfaceName: 'mfwan_lan1',
    },
  ];
  const dFailover = data(form(), {
    wan: { ipv4: '203.0.113.10', ipv6: undefined, gateway: '203.0.113.1', proto: 'static' },
    multiWan: { enabled: true, strategy: 'backup', ipv4Shared: false, ipv4Links: ['mfwan_lan1', 'wan'], ipv6Links: [] },
    ddns,
  });

  // Static primary under Multi-WAN failover is NOT treated as fixed (failover switches IP)
  assert.equal(isFixedAddress(dFailover), false);
  assert.equal(
    isFixedAddress(data(form(), { wan: { ipv4: '203.0.113.10', ipv6: undefined, gateway: undefined, proto: 'static' } })),
    true,
  );

  // Deduplicated enabled choices preserve first casing and merge IPv4+IPv6
  assert.deepEqual(endpointChoices(dFailover), [
    { hostname: 'home.example.com', families: ['ipv4', 'ipv6'] },
    { hostname: 'auto.example.com', families: ['ipv4'] },
  ]);
  assert.deepEqual(activeDdnsHosts(dFailover), ['home.example.com', 'auto.example.com']);

  // Paused DDNS hostname stays preserved and emits a 'paused' notice
  const pausedNotices = endpointNotices({ endpoint: 'backup.example.com' }, dFailover);
  assert.equal(pausedNotices.length, 1);
  assert.equal(pausedNotices[0]?.kind, 'paused');

  // Pinned IPv4 DDNS under Multi-WAN failover emits a 'pinned' notice naming LAN 1
  const pinnedNotices = endpointNotices({ endpoint: 'home.example.com' }, dFailover);
  assert.equal(pinnedNotices.length, 1);
  assert.equal(pinnedNotices[0]?.kind, 'pinned');
  assert.match(pinnedNotices[0].message, /LAN 1/);

  // Web-follow DDNS under failover has no warning
  assert.deepEqual(endpointNotices({ endpoint: 'auto.example.com' }, dFailover), []);

  // Web-follow DDNS under Multi-WAN balance emits a 'balance' notice
  const dBalance = data(form(), {
    multiWan: { enabled: true, strategy: 'balance', ipv4Shared: true, ipv4Links: ['mfwan_lan1', 'wan'], ipv6Links: [] },
    ddns,
  });
  assert.equal(endpointNotices({ endpoint: 'auto.example.com' }, dBalance)[0]?.kind, 'balance');

  // Custom / deleted hostname emits no warning and stays intact in WireGuard and OpenVPN configs
  assert.deepEqual(endpointNotices({ endpoint: 'deleted.example.com' }, dFailover), []);
  const customForm = both({ endpoint: 'deleted.example.com' });
  assert.equal(endpointHost(customForm, dFailover), 'deleted.example.com');
  assert.equal(peerConfig(peer(), customForm, dFailover, true)?.includes('Endpoint = deleted.example.com:51820'), true);
  assert.equal(ovpnTarget(device(), customForm, dFailover)?.host, 'deleted.example.com');
});

test('IPv6 literal endpoint brackets WireGuard config and stays unbracketed for OpenVPN', () => {
  const v6Form = both({ endpoint: '2001:db8::42' });
  const d = data(v6Form);
  const wg = peerConfig(peer(), v6Form, d, true);
  assert.equal(wg?.includes('Endpoint = [2001:db8::42]:51820'), true);
  const target = ovpnTarget(device(), v6Form, d);
  assert.equal(target?.host, '2001:db8::42');
  const pem = '-----BEGIN X-----\nAA==\n-----END X-----';
  const ovpn = deviceConfig({
    files: { ca: pem, cert: pem, key: pem, tlsCryptV2: pem, serverCn: 'milkflint-ovpn_in' },
    host: target.host,
    port: target.port,
    tcp: false,
    everything: true,
    name: 'Laptop',
  });
  assert.ok(ovpn.includes('remote 2001:db8::42 1194'));
});
test('AmneziaWG reuses the existing keys, device routes and server port, including guest and VLAN access', () => {
  const plain = both({ endpoint: 'home.example.org', networks: ['guest', 'net1'], between: true });
  const options = { exists: true, ovpnExists: true, amneziawg: true, extras: EXTRAS, dnsIntercept: true };
  const d = data(plain, { ...options, present: onRouter(plain, options) });
  const secure = { ...plain, awg: newAwg() };
  assert.deepEqual(validate(secure, d), {});
  const diff = toChanges(secure, d);
  assert.equal(diff.length, 1);
  assert.ok(diff[0]?.op === 'set');
  assert.equal(diff[0].section, 'wg_in');
  assert.equal(diff[0].values['proto'], 'amneziawg');
  const present = onRouter(secure, options);
  assert.deepEqual(applied(d.present, diff), present);
  assert.deepEqual(readAwg(present.network.find((s) => s['.name'] === 'wg_in')), secure.awg);
  const loaded = data(secure, { ...options, present });
  assert.deepEqual(drift(loaded), []);
  assert.deepEqual(applied(present, toChanges(plain, loaded)), d.present);
  assert.match(summary(plain, secure, d).join(' '), /AmneziaWG/);
  for (const all of [true, false]) {
    const text = peerConfig(peer(), secure, loaded, all);
    assert.ok(text !== undefined);
    assert.equal(fitsQr(text), true);
    assert.ok(qrModules(text));
    assert.ok(text.includes(awgLines(secure.awg).join('\n')));
    const parsed = parseConf(text);
    assert.ok(!('error' in parsed));
    assert.deepEqual(parsed.awg, secure.awg);
    assert.equal(parsed.peer.endpointHost, 'home.example.org');
    assert.equal(parsed.peer.endpointPort, plain.port);
    const plainText = peerConfig(peer(), plain, d, all);
    assert.equal(text.replace(awgLines(secure.awg).join('\n') + '\n', ''), plainText);
  }
});

test('only supported firmware can enable AmneziaWG, and malformed settings never make a plain QR code', () => {
  const plain = form({ endpoint: 'home.example.org' });
  const bad = { ...plain, awg: { H1: '40' } };
  assert.match(validate({ ...plain, awg: newAwg() }, data())['awg'] ?? '', /firmware/);
  assert.match(validate(bad, data(plain, { amneziawg: true }))['awg'] ?? '', /invalid/);
  assert.equal(peerConfig(peer(), bad, data(), true), undefined);
  assert.deepEqual(validate({ ...bad, enabled: false }, data()), {});
  for (let i = 0; i < 64; i++) assert.equal(validAwg(newAwg()), true);
});
test('the QR limit follows the encoded byte count and only the code is omitted for an oversized file', () => {
  const maximum = 'é'.repeat(333);
  assert.equal(fitsQr(maximum), true);
  assert.ok(qrModules(maximum));
  assert.equal(fitsQr(maximum + 'a'), false);
  assert.equal(qrModules(maximum + 'a'), undefined);
  const f = form({ endpoint: 'host.example.org', awg: { ...newAwg(), I1: '<b 0x' + 'ab'.repeat(250) + '>' } });
  const profile = peerConfig(peer(), f, data(), true);
  assert.ok(profile !== undefined);
  assert.equal(fitsQr(profile), false);
  assert.ok(profile.includes('I1 = <b 0x'));
  assert.ok(!('error' in parseConf(profile)));
});
