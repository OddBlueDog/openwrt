import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  bands,
  connections,
  cpuTemperature,
  deviceGroups,
  internetState,
  overview,
  vpnDetails,
  vpnRows,
  vpnSummary,
  wifiState,
} from '../src/components/layout/glance/model.ts';
import { mainRouter, wifiGlance } from '../src/features/dashboard/glance.ts';
import type { Client } from '../src/features/dashboard/readings.ts';
import { protocolLabel } from '../src/features/interfaces/model.ts';
import { HOT_C } from '../src/features/dashboard/model.ts';
import { resolveUplinks } from '../src/lib/api/uplinks.ts';
import type { WgStatus } from '../src/lib/api/wireguard.ts';
import { peer, status } from './tailscale-fixture.ts';
import { allUplinksDown, hardFailoverDualWan, invertedDualWan, liveIface, softFailoverDualWan } from './uplink-fixture.ts';

const radio = { up: true, interfaces: [{ ifname: 'wlan0', config: { mode: 'ap' } }] };
const lan = liveIface('lan', { ip4: '192.168.1.1', gw: '192.168.1.254' });
const internet = resolveUplinks([liveIface('wan', { ip4: '192.0.2.1' })]);
const quiet = wifiState({}, {});
const good = connections([lan], internet, quiet, []);
const health = (links = good) => overview(links, [], false, false);
test('off by choice, a mesh-only radio and a radio waiting to start do not signal failure', () => {
  const off = wifiState(
    {
      disabled: { ...radio, disabled: true, up: false },
      noNetworks: { up: true, interfaces: [] },
      schedule: { up: false, interfaces: [{ config: { disabled: true } }] },
      mesh: { up: true, interfaces: [{ config: { mode: 'mesh' } }] },
    },
    {},
  );
  assert.deepEqual(off, quiet);
  assert.equal(health({ ...good, wifi: off }).health, 'good');
  const pending = wifiState({ radio: { ...radio, up: false, pending: true } }, {});
  assert.equal(health({ ...good, wifi: pending }).headline, 'checking');
});

test('a failed enabled band, a missing interface and a lost carrier warn even with the other band working', () => {
  const primary = { ...radio, interfaces: [{ ifname: 'main' }] };
  for (const second of [{ ...radio, up: false }, { ...radio, retry_setup_failed: true }, { up: true, interfaces: [{}] }, radio]) {
    const wifi = wifiState({ primary, second }, { main: { carrier: true }, wlan0: { carrier: false } });
    assert.equal(wifi.down, 1);
    assert.equal(health({ ...good, wifi }).headline, 'wifi');
  }
  assert.equal(wifiState({ radio }, { wlan0: { carrier: true } }).down, 0);
  assert.equal(wifiState({ radio }, {}).down, 1);
});

test('a radar check is no failed band, until it has gone on for longer than one takes', () => {
  const quiet = new Map<string, number>();
  const radios = { radio0: { ...radio, interfaces: [{ ifname: 'main' }] }, radio1: radio };
  // up without carrier: hostapd is choosing a channel or listening for radar
  const at = (minutes: number, wlan0: { up: boolean; carrier: boolean }) => {
    const wifi = wifiState(radios, { main: { up: true, carrier: true }, wlan0 }, quiet, minutes * 60_000);
    return [wifi.pending, wifi.down, health({ ...good, wifi }).headline];
  };
  const listening = { up: true, carrier: false };
  assert.deepEqual(at(0, listening), [1, 0, 'checking']);
  // 10 minutes on the weather radar's channels
  assert.deepEqual(at(10.5, listening), [1, 0, 'checking']);
  assert.deepEqual(at(15, listening), [0, 1, 'wifi']);
  assert.deepEqual(at(16, { up: true, carrier: true }), [0, 0, 'healthy']);
  // the next check has its own time
  assert.deepEqual(at(60, listening), [1, 0, 'checking']);
  assert.deepEqual(at(61, { up: false, carrier: false }), [0, 1, 'wifi']);
});

test('failover follows the preferred tier, including stale leases and an inverted main WAN', () => {
  for (const setup of [softFailoverDualWan, hardFailoverDualWan]) {
    const s = setup();
    const net = internetState(resolveUplinks(s.interfaces, s.config, s.health));
    assert.deepEqual([net.up, net.online, net.total, net.backup], [true, 1, 2, true]);
    assert.equal(health({ ...good, internet: net }).headline, 'backup');
  }
  const active = invertedDualWan();
  const net = internetState(resolveUplinks(active.interfaces, active.config, active.health));
  assert.equal(health({ ...good, internet: net }).health, 'good');
  const secondaryLost = { ...active.health, wan: { up: false, status: 'offline' } };
  assert.equal(
    health({ ...good, internet: internetState(resolveUplinks(active.interfaces, active.config, secondaryLost)) }).headline,
    'link',
  );
  const failed = allUplinksDown();
  for (const ifaces of [failed.interfaces, active.interfaces]) {
    const offline = internetState(resolveUplinks(ifaces, failed.config, failed.health));
    assert.equal(health({ ...good, internet: offline, hot: true }).health, 'bad');
  }
  const missing = internetState(resolveUplinks(active.interfaces, active.config, null));
  assert.equal(health({ ...good, internet: missing }).health, 'unknown');
});

test('IPv6-only is valid and AP mode checks the main router, without requiring a WAN or VPN', () => {
  assert.equal(internetState(resolveUplinks([liveIface('wan6', { ip6: '2001:db8::2', proto: 'dhcpv6' })])).up, true);
  assert.equal(health(connections([lan], undefined, quiet, [])).health, 'good');
  assert.equal(health(connections([liveIface('lan')], undefined, quiet, [])).headline, 'noRouter');
  assert.equal(health(connections([], internet, undefined, [])).health, 'unknown');
  assert.equal(overview(undefined, [], false, false).headline, 'unavailable');
  assert.equal(overview(undefined, [], false, true).headline, 'checking');
});

test('a thermal warning uses Home’s threshold but never reports a radio reading as the CPU', () => {
  const radios = [{ name: 'soc-radio', wiphy: 'phy0', celsius: HOT_C }];
  assert.equal(cpuTemperature(radios), undefined);
  assert.equal(cpuTemperature([...radios, { name: 'cpu-thermal', celsius: 49 }]), 49);
  assert.equal(health(connections([lan], internet, quiet, radios)).headline, 'hot');
});

test('outbound WireGuard, OpenVPN, Tailscale and a listening server each count once, excluding idle and disabled tunnels', () => {
  const t: WgStatus['tunnels'][string] = {
    slot: 1,
    kind: 'wireguard',
    on: true,
    wanted: true,
    killswitch: true,
    forwarder: true,
    state: { up: true, since: 1, dns_ok: true, reason: null },
  };
  const wg: WgStatus = {
    installed: true,
    now: 500,
    tunnel: null,
    tunnels: {
      wg_out: t,
      ovpn_out2: { ...t, kind: 'openvpn', slot: 2 },
      wg_out3: { ...t, wanted: false },
      wg_out4: { ...t, on: false },
    },
    interfaces: [{ name: 'wg_in', peers: [], public_key: '', listen_port: null, fwmark: null }],
  };
  const obfuscated = vpnRows({
    ...wg,
    tunnels: { wg_out: { ...t, amneziawg: true } },
    interfaces: wg.interfaces.map((i) => ({ ...i, amneziawg: true })),
  });
  assert.deepEqual(
    obfuscated.map((r) => [r.kind, r.state]),
    [
      ['amneziawg', 'connected'],
      ['amneziawg', 'ready'],
    ],
  );
  const all = vpnRows(wg, undefined, status());
  assert.deepEqual(
    all.map((r) => [r.id, r.state]),
    [
      ['wg_out', 'connected'],
      ['ovpn_out2', 'connected'],
      ['wg_out3', 'idle'],
      ['tailscale', 'connected'],
      ['wg_in', 'ready'],
    ],
  );
  assert.equal(vpnSummary(overview(good, all, false, false)), '4 active');
  assert.equal(overview(good, all, false, false).health, 'good');
  assert.equal(overview(good, all, true, false).health, 'unknown');
  for (const [up, dns_ok, expected] of [
    [false, null, 'down'],
    [true, false, 'dns'],
  ] as const) {
    const broken = { ...t, state: { up, since: 5, dns_ok, reason: null } };
    const rows = vpnRows({ ...wg, tunnels: { ...wg.tunnels, wg_out: broken } });
    assert.equal(rows[0]?.state, expected);
    assert.equal(overview(good, rows, false, false).headline, 'vpn');
  }
});

test('Tailscale distinguishes sign-in and approval from an offline exit node or an intentional stop', () => {
  assert.deepEqual(vpnRows(undefined, undefined, status({ state: 'off' })), []);
  for (const state of ['needs_approval', 'needs_login', 'stopped'] as const) {
    const rows = vpnRows(undefined, undefined, status({ state }));
    assert.equal(overview(good, rows, false, false).health, 'warning');
  }
  const exit = status({ exit_node: { online: false, gone: false, address: '100.64.0.2', name: 'Home' } });
  assert.equal(vpnRows(undefined, undefined, exit)[0]?.state, 'exitDown');
  const me = status().me;
  assert.ok(me);
  assert.equal(vpnRows(undefined, undefined, status({ me: { ...me, expired: true } }))[0]?.state, 'login');
});
test('a configured server with no listener warns, an intentionally disabled server stays quiet', () => {
  const net = [
    { '.type': 'interface', '.name': 'wg_in', proto: 'amneziawg' },
    { '.type': 'interface', '.name': 'ovpn_in', proto: 'none' },
  ];
  const enabled = connections([lan], internet, quiet, [], net);
  const stopped = connections(
    [lan],
    internet,
    quiet,
    [],
    net.map((s) => ({ ...s, disabled: '1' })),
  );
  const rows = (links: typeof enabled) =>
    vpnRows(
      { now: 500, installed: true, interfaces: [], tunnels: {}, tunnel: null },
      { installed: true, dco_available: true, now: 500, instances: {} },
      undefined,
      links,
    );
  assert.deepEqual(
    rows(enabled).map((r) => [r.kind, r.state]),
    [
      ['amneziawg', 'down'],
      ['openvpn', 'down'],
    ],
  );
  const report = overview(enabled, rows(enabled), false, false);
  assert.equal(report.headline, 'vpn');
  assert.equal(vpnSummary(report), '2 issues');
  assert.deepEqual(rows(stopped), []);
  assert.equal(health(connections([lan], internet, quiet, undefined)).health, 'unknown');
});

test('devices are listed by band and cable, by name whatever their signal, each once', () => {
  const on = (mac: string, over: object) => ({
    mac,
    name: undefined,
    ip: undefined,
    ipv6: [],
    band: '5 GHz',
    signal: -50,
    ...over,
  });
  const clients = [
    on('02:00:00:00:00:09', { signal: -30 }),
    on('02:00:00:00:00:01', { name: 'tv-10', ip: '192.168.1.10', signal: -40 }),
    on('02:00:00:00:00:02', { name: 'TV-9', ip: '192.168.1.9', signal: -70 }),
    // still on its old network for a moment
    on('02:00:00:00:00:02', { name: 'TV-9', ip: '192.168.1.9', signal: -88 }),
    on('02:00:00:00:00:03', { name: 'plug', band: '2.4 GHz', ipv6: ['2001:db8::3'] }),
  ] as unknown as Parameters<typeof deviceGroups>[0]['clients'];
  const wiredClients = [
    { mac: '02:00:00:00:00:21', name: undefined, ip: '192.168.1.21' },
    { mac: '02:00:00:00:00:20', name: 'nas', ip: '192.168.1.20' },
  ];
  assert.deepEqual(
    deviceGroups({ clients, wiredClients }).map((g) => [g.id, g.devices?.map((d) => [d.name ?? d.mac, d.ip, d.signal])]),
    [
      [
        '5 GHz',
        [
          ['TV-9', '192.168.1.9', -70],
          ['tv-10', '192.168.1.10', -40],
          ['02:00:00:00:00:09', undefined, -30],
        ],
      ],
      ['2.4 GHz', [['plug', '2001:db8::3', -50]]],
      [
        'wired',
        [
          ['nas', '192.168.1.20', undefined],
          ['02:00:00:00:00:21', '192.168.1.21', undefined],
        ],
      ],
    ],
  );
  // nobody on a cable is no group; not knowing says so
  assert.deepEqual(deviceGroups({ clients: [], wiredClients: [] }), []);
  assert.deepEqual(deviceGroups({ clients: [], wiredClients: undefined }), [{ id: 'wired', devices: undefined }]);
});

test('a VPN’s details: where it connects, the router’s address on it, and who is connected now', () => {
  const peerOf = (public_key: string, latest_handshake: number, allowed_ips: string[], endpoint: string | null = null) => ({
    public_key,
    latest_handshake,
    allowed_ips,
    endpoint,
    rx_bytes: 0,
    tx_bytes: 0,
    keepalive: null,
  });
  const iface = { public_key: '', listen_port: null, fwmark: null };
  const wg: WgStatus = {
    installed: true,
    now: 10_000,
    tunnel: null,
    tunnels: {},
    interfaces: [
      { ...iface, name: 'wg_out', peers: [peerOf('a', 9_990, ['0.0.0.0/0'], '[2001:db8::1]:51820')] },
      {
        ...iface,
        name: 'wg_in',
        peers: [peerOf('p', 9_990, ['10.9.0.2/32', 'fd00::2/128']), peerOf('old', 100, ['10.9.0.3/32']), peerOf('x', 9_980, [])],
      },
    ],
  };
  const row = (over: object) => ({ id: 'wg_out', kind: 'wireguard', page: 'vpn-client', state: 'connected', ...over }) as const;
  type Row = Parameters<typeof vpnDetails>[0];
  assert.deepEqual(vpnDetails(row({}) as Row, { wg }), { server: '2001:db8::1', devices: [] });
  // before it has answered, and for OpenVPN: the server in its settings
  const tunnels = [{ name: 'ovpn_out2', kind: 'openvpn', label: 'Office', server: 'vpn.example.com' }] as const;
  assert.equal(vpnDetails(row({ id: 'ovpn_out2', kind: 'openvpn' }) as Row, { wg, tunnels }).server, 'vpn.example.com');
  assert.deepEqual(vpnDetails(row({ id: 'wg_in', page: 'remote-access' }) as Row, { wg, peerNames: new Map([['p', 'phone']]) }), {
    devices: [
      { id: 'p', name: 'phone', ip: '10.9.0.2' },
      { id: 'x', name: undefined, ip: undefined },
    ],
  });
  const client = { real: '198.51.100.9:4000', virtual6: null, rx: 0, tx: 0, since: 1 };
  const ovpn = {
    instances: { ovpn_in: { server: { clients: [{ ...client, name: 'dev1', virtual4: '10.8.0.2' }] } } },
  } as unknown as NonNullable<Parameters<typeof vpnDetails>[1]['ovpn']>;
  assert.deepEqual(
    vpnDetails(row({ id: 'ovpn_in', kind: 'openvpn', page: 'remote-access' }) as Row, {
      ovpn,
      ovpnServer: { on: true, devices: [{ section: 'dev1', name: 'tablet' }] },
    }),
    { devices: [{ id: 'dev1', name: 'tablet', ip: '10.8.0.2' }] },
  );
  const ts = status({
    peers: [peer(), peer({ id: 'n2', name: 'attic', addresses: ['100.64.0.9'] }), peer({ id: 'n3', online: false })],
    exit_node: { name: 'nas', address: '100.64.0.2', online: true, gone: false },
  });
  assert.deepEqual(vpnDetails(row({ id: 'tailscale', kind: 'tailscale', page: 'tailscale' }) as Row, { ts }), {
    name: 'home-router',
    address: '100.64.0.1',
    exitNode: 'nas',
    devices: [
      { id: 'n2', name: 'attic', ip: '100.64.0.9' },
      { id: 'nNAS', name: 'nas', ip: '100.64.0.2' },
    ],
  });
  // nothing read yet: nothing said
  assert.deepEqual(vpnDetails(row({ id: 'wg_in', page: 'remote-access' }) as Row, {}), { devices: [] });
});

test('same-band radios keep their own clients, DFS-pending radios are not down, IPv6-only gateway is found, and amneziawg is labelled', () => {
  const client = (mac: string, radio: string): Client => ({
    mac,
    name: mac,
    nameFrom: 'you',
    privateMac: false,
    generation: undefined,
    ip: undefined,
    reservedIps: [],
    ipv6: [],
    radio,
    band: '5 GHz',
    ssid: 'Home',
    signal: -50,
    snr: undefined,
    rxRate: undefined,
    txRate: undefined,
    rxDescription: undefined,
    txDescription: undefined,
    txBytes: undefined,
    rxBytes: undefined,
    connectedSeconds: undefined,
    down: undefined,
    up: undefined,
  });
  const radioOf = (name: string, over: object = {}) => ({
    name,
    phy: undefined,
    up: true,
    off: false,
    band: '5 GHz',
    channel: 36,
    htmode: 'HE80',
    txpower: 20,
    noise: -90,
    ssids: ['Home'],
    clients: 1,
    rateDown: undefined,
    rateUp: undefined,
    ...over,
  });
  const split = bands({
    radios: [radioOf('radio1'), radioOf('radio2')],
    clients: [client('02:00:00:00:00:01', 'radio1'), client('02:00:00:00:00:02', 'radio2')],
  });
  assert.deepEqual(
    split.map((b) => [b.radio.name, b.devices.map((d) => d.id)]),
    [
      ['radio1', ['02:00:00:00:00:01']],
      ['radio2', ['02:00:00:00:00:02']],
    ],
  );
  // listening for radar before it starts is not down
  const cac = wifiGlance({ radios: [radioOf('radio0', { band: '2.4 GHz' }), radioOf('radio1', { up: false, pending: true })] });
  assert.deepEqual([cac.value, cac.tone], ['On', 'success']);
  // an access point whose main router gives IPv6 alone
  const lan6 = liveIface('lan', { route: [{ target: '::', mask: 0, nexthop: 'fe80::1' }] });
  assert.equal(mainRouter(lan6), 'fe80::1');
  // with both, the IPv4 one, whichever the router lists first
  const v4 = { target: '0.0.0.0', mask: 0, nexthop: '192.168.1.1' };
  assert.equal(mainRouter(liveIface('lan', { route: [...(lan6.route ?? []), v4] })), '192.168.1.1');
  assert.equal(protocolLabel('amneziawg'), 'AmneziaWG');
});
