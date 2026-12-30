// Shared active-uplink resolver tests: single-WAN, Inverted Dual-WAN, custom
// priority tiers, soft failover, hard failover, all-down, lan3/lan4 VLANs,
// IPv6 under IPv4-only Multi-WAN, USB modem virtual children, and LuCI custom mwan3.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { internetState } from '../src/components/layout/glance/model.ts';
import { internetGlance } from '../src/features/dashboard/glance.ts';
import { nextDashboard, type Readings, startCarry } from '../src/features/dashboard/readings.ts';
import { type NetworkInterface, wanInterfaces, wanIpv6 } from '../src/lib/api/network.ts';
import type { Section } from '../src/lib/api/uci.ts';
import { plannedLinks, resolveUplinks, sharesLinks } from '../src/lib/api/uplinks.ts';
import {
  allUplinksDown,
  customPriorityDualWan,
  hardFailoverDualWan,
  invertedDualWan,
  ipv6UnderIpv4OnlyMultiWan,
  lan3Lan4DualWan,
  liveIface,
  softFailoverDualWan,
  type UplinkScenario,
} from './uplink-fixture.ts';
import { section } from './uci-fixture.ts';

test('single-WAN without mwan3 resolves wan and wan6 cleanly', () => {
  const interfaces = [
    liveIface('lan', { device: 'br-lan', ip4: '192.168.1.1' }),
    liveIface('wan', { device: 'eth1', proto: 'pppoe', l3_device: 'pppoe-wan', ip4: '203.0.113.5', gw: '203.0.113.1' }),
    liveIface('wan6', { device: 'pppoe-wan', proto: 'dhcpv6', ip6: '2001:db8::5', prefix6: '2001:db8:1::/56' }),
  ];
  const res = resolveUplinks(interfaces);
  assert.equal(res.multiWan, false);
  assert.equal(res.strategy, undefined);
  assert.equal(res.primaryV4?.name, 'wan');
  assert.equal(res.primaryV4.ipv4, '203.0.113.5');
  assert.equal(res.primaryV4.gateway, '203.0.113.1');
  assert.equal(res.primaryV4.device, 'pppoe-wan');
  assert.equal(res.primaryV4.proto, 'pppoe');
  assert.equal(res.primaryV6?.name, 'wan6');
  assert.equal(res.primaryV6.ipv6, '2001:db8::5');
  assert.equal(res.primaryV6.ipv6Prefix, '2001:db8:1::/56');
});

test('inverted Dual-WAN selects primary mfwan_lan1 ahead of secondary wan', () => {
  const s = invertedDualWan();
  const res = resolveUplinks(s.interfaces, s.config, s.health);
  assert.equal(res.multiWan, true);
  assert.equal(res.strategy, 'backup');
  assert.equal(res.ipv4Shared, false);
  assert.equal(res.primaryV4?.name, 'mfwan_lan1');
  assert.equal(res.primaryV4.ipv4, '203.0.113.10');
  assert.equal(res.primaryV4.gateway, '203.0.113.1');
  assert.equal(res.primaryV4.device, 'lan1.35');
  assert.deepEqual(
    res.ipv4.map((u) => u.name),
    ['mfwan_lan1', 'wan'],
  );
});

test('custom priority tiers sort by tier number, not UCI order', () => {
  const s = customPriorityDualWan();
  const res = resolveUplinks(s.interfaces, s.config, s.health);
  assert.equal(res.strategy, 'custom');
  assert.equal(res.ipv4Shared, false);
  assert.deepEqual(
    res.ipv4.map((u) => u.name),
    ['mfwan_lan1', 'wan_usb_4', 'wan'],
  );
  assert.equal(res.primaryV4?.name, 'mfwan_lan1');
  assert.equal(res.primaryV4.tier, 1);
});

test('soft failover skips mwan3-offline primary even when netifd still holds a stale lease', () => {
  const s = softFailoverDualWan();
  const res = resolveUplinks(s.interfaces, s.config, s.health);
  assert.equal(res.primaryV4?.name, 'wan');
  assert.equal(res.primaryV4.ipv4, '198.51.100.20');
  assert.equal(res.primaryV4.usable, true);
  assert.equal(res.ipv4[1]?.name, 'mfwan_lan1');
  assert.equal(res.ipv4[1].health, 'offline');
  assert.equal(res.ipv4[1].usable, false);
});

test('hard failover promotes online backup when primary is netifd down', () => {
  const s = hardFailoverDualWan();
  const res = resolveUplinks(s.interfaces, s.config, s.health);
  assert.equal(res.primaryV4?.name, 'wan');
  assert.equal(res.primaryV4.ipv4, '198.51.100.20');
  assert.equal(res.ipv4[1]?.name, 'mfwan_lan1');
  assert.equal(res.ipv4[1].iface?.up, false);
});

test('all uplinks down returns highest-priority uplink as down and never falls back to lan, loopback, or VPNs', () => {
  const s = allUplinksDown();
  const res = resolveUplinks(s.interfaces, s.config, s.health);
  assert.equal(res.primaryV4?.name, 'mfwan_lan1');
  assert.equal(res.primaryV4.usable, false);
  assert.equal(res.primaryV4.ipv4, undefined);
  assert.ok(!res.ipv4.some((u) => ['lan', 'loopback', 'wg_in'].includes(u.name)));
});

test('all uplinks mwan3-offline while netifd up preserves priority order for last_resort default', () => {
  const s = invertedDualWan();
  const res = resolveUplinks(s.interfaces, s.config, {
    mfwan_lan1: { status: 'offline', up: true },
    wan: { status: 'offline', up: true },
  });
  assert.equal(res.primaryV4?.name, 'mfwan_lan1');
  assert.equal(res.primaryV4.ipv4, '203.0.113.10');
});

test('lan3 and lan4 VLAN-tagged Dual-WAN with eth1/wan disabled resolves mfwan_lan3 as primary', () => {
  const s = lan3Lan4DualWan();
  const res = resolveUplinks(s.interfaces, s.config, s.health);
  assert.equal(res.multiWan, true);
  assert.equal(res.primaryV4?.name, 'mfwan_lan3');
  assert.equal(res.primaryV4.ipv4, '203.0.113.30');
  assert.equal(res.primaryV4.device, 'lan3.35');
  assert.equal(res.ipv4[1]?.name, 'mfwan_lan4');
  assert.equal(res.ipv4[1].proto, 'pppoe');
  assert.equal(res.ipv4[1].device, 'pppoe-mf4');
});

test('IPv6 under IPv4-only Multi-WAN still finds global IPv6 and delegated prefix from wan6', () => {
  const s = ipv6UnderIpv4OnlyMultiWan();
  const res = resolveUplinks(s.interfaces, s.config, s.health);
  assert.equal(res.primaryV4?.name, 'mfwan_lan1');
  assert.equal(res.primaryV4.ipv4, '203.0.113.10');
  assert.equal(res.primaryV6?.name, 'wan6');
  assert.equal(res.primaryV6.ipv6, '2001:db8:1::1');
  assert.equal(res.primaryV6.ipv6Prefix, '2001:db8:100::/56');
  const v6 = wanIpv6(res.interfaces);
  assert.equal(v6.address, '2001:db8:1::1/64');
  assert.equal(v6.range, '2001:db8:100::/56');
});

test('balance mode marks ipv4Shared true and orders links deterministically', () => {
  const s = invertedDualWan();
  const balanced = {
    ...s.config,
    mwan3: s.config.mwan3.map((sec) =>
      sec['.name'] === 'globals'
        ? section('globals', 'globals', { enabled: '1', mmx_mask: '0x3F00', mf_strategy: 'balance' })
        : sec,
    ),
  };
  const res = resolveUplinks(s.interfaces, balanced, s.health);
  assert.equal(res.multiWan, true);
  assert.equal(res.strategy, 'balance');
  assert.equal(res.ipv4Shared, true);
  assert.equal(res.primaryV4?.name, 'mfwan_lan1');
});

test('LuCI custom (non-mf_managed) mwan3 config respects member metric ordering', () => {
  const res = resolveUplinks(
    [
      liveIface('wan', { device: 'eth1', ip4: '192.168.38.10', gw: '192.168.38.1' }),
      liveIface('wan2', { device: 'lan3.35', ip4: '203.0.113.77', gw: '203.0.113.1' }),
    ],
    {
      network: [
        section('interface', 'wan', { device: 'eth1', proto: 'dhcp' }),
        section('interface', 'wan2', { device: 'lan3.35', proto: 'dhcp' }),
      ],
      firewall: [section('zone', 'wan', { name: 'wan', network: ['wan', 'wan2'] })],
      mwan3: [
        section('globals', 'globals', { mmx_mask: '0x3F00' }),
        section('interface', 'wan', { enabled: '1', family: 'ipv4' }),
        section('interface', 'wan2', { enabled: '1', family: 'ipv4' }),
        section('member', 'wan_m2', { interface: 'wan', metric: '2', weight: '1' }),
        section('member', 'wan2_m1', { interface: 'wan2', metric: '1', weight: '1' }),
      ],
    },
    {
      wan: { status: 'online', up: true },
      wan2: { status: 'online', up: true },
    },
  );
  assert.equal(res.multiWan, true);
  assert.equal(res.primaryV4?.name, 'wan2');
  assert.equal(res.primaryV4.ipv4, '203.0.113.77');
});

test('a setup made in LuCI: its default rule decides, per family, and what only another rule uses comes last', () => {
  const setup = (over: readonly Section[]) => ({
    network: [],
    firewall: [],
    ports: [],
    mwan3: [
      section('globals', 'globals', {}),
      ...['wan', 'wanb', 'wanc'].map((n) => section('interface', n, { enabled: '1' })),
      ...['wan6', 'wanb6'].map((n) => section('interface', n, { enabled: '1', family: 'ipv6' })),
      section('member', 'a', { interface: 'wan', metric: '3' }),
      section('member', 'b', { interface: 'wanb', metric: '2' }),
      section('member', 'c', { interface: 'wanc', metric: '1' }),
      section('member', 'a6', { interface: 'wan6' }),
      section('member', 'b6', { interface: 'wanb6' }),
      section('policy', 'both', { use_member: ['a', 'b', 'a6', 'b6'] }),
      section('policy', 'only_c', { use_member: ['c'] }),
      section('policy', 'only_a6', { use_member: ['a6'] }),
      ...over,
    ],
  });
  const tiers = (over: readonly Section[]) => plannedLinks(setup(over)).map((l) => [l.name, l.tier]);
  const some = section('rule', 'some', { src_ip: '192.168.1.9', use_policy: 'only_c' });
  const through = section('rule', 'vpn_side', { src_iface: 'guest', use_policy: 'only_c' });
  const all = section('rule', 'all', { proto: 'all', use_policy: 'both' });
  const first = [
    ['wan', 3],
    ['wanb', 2],
    ['wanc', 4],
    ['wan6', 1],
    ['wanb6', 1],
  ];
  assert.deepEqual(tiers([some, through, all]), first);
  // mwan3 goes by the first that matches: one after it never does
  assert.deepEqual(tiers([all, section('rule', 'late', { use_policy: 'only_c' })]), first);
  // the package's own two, each for its family
  const v4 = section('rule', 'default_rule_v4', { dest_ip: '0.0.0.0/0', use_policy: 'both' });
  const v6 = section('rule', 'default_rule_v6', { dest_ip: '::/0', use_policy: 'only_a6' });
  const links = plannedLinks(setup([v4, v6]));
  assert.deepEqual(
    links.map((l) => [l.name, l.tier]),
    [...first.slice(0, 4), ['wanb6', 2]],
  );
  assert.deepEqual([sharesLinks(links, 'ipv4'), sharesLinks(links, 'ipv6')], [false, false]);
  assert.equal(sharesLinks(plannedLinks(setup([all])), 'ipv6'), true);
  // off, or one connection a family
  assert.deepEqual(plannedLinks({ ...setup([all]), mwan3: [section('globals', 'globals', { enabled: '0' }), all] }), []);
  assert.deepEqual(
    plannedLinks({
      ...setup([]),
      mwan3: ['wan', 'wan6'].map((n) => section('interface', n, { enabled: '1', family: n === 'wan' ? 'ipv4' : 'ipv6' })),
    }),
    [],
  );
});

test('USB modem virtual _4 and _6 children resolve on single-WAN without mwan3', () => {
  const res = resolveUplinks([
    liveIface('wan', { proto: 'qmi', device: '/dev/cdc-wdm0' }),
    liveIface('wan_4', { proto: 'dhcp', device: 'wwan0', ip4: '100.64.5.9', gw: '100.64.5.1' }),
    liveIface('wan_6', { proto: 'dhcpv6', device: 'wwan0', ip6: '2001:db8:9::1' }),
  ]);
  assert.equal(res.primaryV4?.ipv4, '100.64.5.9');
  assert.equal(res.primaryV6?.ipv6, '2001:db8:9::1');
});

test('mwan3 disabled falls back to active WAN-zone uplink if wan is down', () => {
  const s = lan3Lan4DualWan();
  const disabled = {
    ...s.config,
    mwan3: s.config.mwan3.map((sec) =>
      sec['.name'] === 'globals'
        ? section('globals', 'globals', { enabled: '0', mmx_mask: '0x3F00', mf_strategy: 'backup' })
        : sec,
    ),
  };
  const res = resolveUplinks(s.interfaces, disabled);
  assert.equal(res.multiWan, false);
  assert.equal(res.primaryV4?.name, 'mfwan_lan3');
  assert.equal(res.primaryV4.ipv4, '203.0.113.30');
});

/** One line without Multi-WAN: `live` beside wan and wan6 in the wan zone. */
const beside = (live: NetworkInterface, wan: Partial<NetworkInterface> & { ip4?: string; gw?: string } = { up: false }) => {
  const names = ['wan', 'wan6', live.interface.replace(/_[46]$/, '')];
  return resolveUplinks(
    [liveIface('lan', { proto: 'static', ip4: '192.168.1.1' }), liveIface('wan', wan), liveIface('wan6', { up: false }), live],
    {
      mwan3: [],
      network: names.map((name) => section('interface', name, { proto: name === live.interface ? live.proto : 'dhcp' })),
      firewall: [section('zone', 'wan_z', { name: 'wan', network: names })],
    },
  );
};
const default6 = [{ target: '::', mask: 0, nexthop: 'fe80::1' }];

test('a modem’s own address or a VPN client in the wan zone is no internet connection, whatever wan is', () => {
  const others = [
    // the OpenWrt wiki's way to reach a modem: no gateway
    liveIface('modem', { proto: 'static', device: 'eth1', ip4: '192.168.100.2' }),
    // carries everything, so it has a default route
    liveIface('wg0', { proto: 'wireguard', ip4: '10.64.0.2', gw: '0.0.0.0' }),
    liveIface('awg6', { proto: 'amneziawg', ip6: '2001:db8:64::2', route: default6 }),
    liveIface('tun0', { proto: 'none', ip4: '10.8.0.2', gw: '10.8.0.1' }),
  ];
  for (const other of others) {
    const down = beside(other);
    assert.equal(internetState(down).up, false, other.interface);
    assert.equal(down.primaryV4?.name, 'wan', other.interface);
    assert.equal(down.primaryV4.ipv4, undefined, other.interface);
    const up = beside(other, { ip4: '203.0.113.5', gw: '203.0.113.1' });
    assert.equal(internetState(up).up, true, other.interface);
    assert.equal(up.primaryV4?.ipv4, '203.0.113.5', other.interface);
    assert.ok(![...up.ipv4, ...up.ipv6].some((u) => u.name === other.interface), other.interface);
  }
});

test('a second line made in LuCI still takes over from wan: cable, PPPoE, a modem, IPv6 only', () => {
  const v4 = { ip4: '198.51.100.7', gw: '198.51.100.1' };
  for (const other of [
    liveIface('wan2', { proto: 'dhcp', ...v4 }),
    liveIface('office', { proto: 'static', ...v4 }),
    liveIface('dsl', { proto: 'pppoe', ...v4 }),
    // a modem's address and route are on the interface netifd adds to its own
    liveIface('wwan_4', { proto: 'dhcp', ...v4 }),
  ]) {
    const res = beside(other);
    assert.equal(internetState(res).up, true, other.interface);
    assert.equal(res.primaryV4?.ipv4, '198.51.100.7', other.interface);
  }
  for (const other of [
    liveIface('isp', { proto: 'dhcpv6', ip6: '2001:db8:7::2', route: default6 }),
    liveIface('fixed', { proto: 'static', ip6: '2001:db8:7::2', route: default6 }),
    liveIface('dsl_6', { proto: 'dhcpv6', prefix6: '2001:db8:7::/56', route: default6 }),
  ]) {
    const res = beside(other);
    assert.equal(internetState(res).up, true, other.interface);
    assert.equal(res.primaryV4?.usable, false, other.interface);
    assert.equal(res.primaryV6?.iface?.interface, other.interface);
  }
  // down too: it's listed, and the router is offline
  const both = beside({ ...liveIface('wan2'), up: false });
  assert.equal(internetState(both).up, false);
  assert.deepEqual(
    both.ipv4.map((u) => u.name),
    ['wan', 'wan2'],
  );
});

test('wanInterfaces respects preferred order and includes mfwan_lan* uplinks', () => {
  const ifaces = [
    liveIface('wan', { ip6: '2001:db8:2::1' }),
    liveIface('mfwan_lan1', { ip6: '2001:db8:1::1' }),
    liveIface('lan', { ip6: 'fd00::1' }),
  ];
  assert.deepEqual(
    wanInterfaces(ifaces, ['mfwan_lan1', 'wan']).map((i) => i.interface),
    ['mfwan_lan1', 'wan'],
  );
  assert.deepEqual(
    wanInterfaces(ifaces).map((i) => i.interface),
    ['wan', 'mfwan_lan1'],
  );
});

const mkReading = (
  t: number,
  s: ReturnType<typeof invertedDualWan>,
  bytes: Record<string, { rx: number; tx: number }>,
): Readings => ({
  t,
  at: t * 1000,
  board: { hostname: 'flint2' },
  info: { localtime: t, uptime: t, load: [0, 0, 0], memory: { total: 100, free: 50, buffered: 10, shared: 0 } },
  stats: { cpu: [{ name: 'cpu', total: 100 * t, idle: 90 * t }], temperatures: [], conntrack: { count: 12, max: 1000 } },
  devices: Object.fromEntries(
    Object.entries(bytes).map(([dev, b]) => [dev, { up: true, carrier: true, statistics: { rx_bytes: b.rx, tx_bytes: b.tx } }]),
  ),
  interfaces: s.interfaces,
  wireless: {},
  leases: [],
  hints: {},
  dhcp: [],
  sqm: undefined,
  mwan3: s.config.mwan3,
  network: s.config.network,
  firewall: s.config.firewall,
  mwan3Health: s.health,
  live: [],
});

test('dashboard nextDashboard and internetGlance track active Multi-WAN uplink across inverted Dual-WAN and soft failover', () => {
  // Inverted Dual-WAN: primary mfwan_lan1 on lan1.35 carries traffic while secondary wan (eth1) is idle
  const inv = invertedDualWan();
  const r1 = nextDashboard(
    mkReading(100, inv, { 'lan1.35': { rx: 100_000, tx: 20_000 }, eth1: { rx: 100, tx: 100 } }),
    undefined,
    inv.config.ports,
    startCarry(),
  );
  const r2 = nextDashboard(
    mkReading(102, inv, { 'lan1.35': { rx: 200_000, tx: 70_000 }, eth1: { rx: 100, tx: 100 } }),
    undefined,
    inv.config.ports,
    r1.carry,
  );
  assert.equal(r2.dashboard.wan?.interface, 'mfwan_lan1');
  assert.equal(internetGlance(r2.dashboard, false).tone, 'success');
  assert.equal(r2.dashboard.history.at(-1)?.wanDown, 400_000);
  assert.equal(r2.dashboard.history.at(-1)?.wanUp, 200_000);

  // Soft failover: mwan3 marks mfwan_lan1 offline, traffic moves to eth1 -> Dashboard follows eth1!
  const soft = softFailoverDualWan();
  const r3 = nextDashboard(
    mkReading(104, soft, { 'lan1.35': { rx: 200_000, tx: 70_000 }, eth1: { rx: 50_100, tx: 10_100 } }),
    undefined,
    soft.config.ports,
    r2.carry,
  );
  assert.equal(r3.dashboard.wan?.interface, 'wan');
  assert.equal(r3.dashboard.history.at(-1)?.wanDown, 200_000);
  assert.equal(r3.dashboard.history.at(-1)?.wanUp, 40_000);

  // All down: internetGlance reports Offline
  const down = allUplinksDown();
  const rDown = nextDashboard(mkReading(106, down, {}), undefined, down.config.ports, startCarry());
  assert.equal(internetGlance(rDown.dashboard, false).tone, 'destructive');
});

test('Home and MilkGlance give one verdict: online over any line that works, IPv6 only too', () => {
  const home = (s: UplinkScenario) => nextDashboard(mkReading(100, s, {}), undefined, s.config.ports, startCarry()).dashboard;
  const wan6 = liveIface('wan6', { device: 'eth1', proto: 'dhcpv6', ip6: '2001:db8::5', route: default6, uptime: 900 });
  const single = (...interfaces: NetworkInterface[]): UplinkScenario => ({
    interfaces,
    config: {
      ...invertedDualWan().config,
      mwan3: [],
      network: ['wan', 'wan6'].map((name) => section('interface', name, { device: 'eth1' })),
    },
    health: {},
  });
  const wanDown = liveIface('wan', { device: 'eth1', up: false });
  const inverted = invertedDualWan();
  const failed = { wan: { status: 'offline', up: true }, mfwan_lan1: { status: 'offline', up: true } };
  const scenarios: [string, UplinkScenario, string][] = [
    ['both down', single(wanDown, liveIface('wan6', { up: false })), 'Offline'],
    ['IPv6 only', single(wanDown, wan6), 'Online'],
    ['IPv6 only, and no IPv4 interface', single(wan6), 'Online'],
    ['nothing set up', single(), 'Not set up'],
    ['two lines', inverted, 'Online'],
    ['failover', softFailoverDualWan(), 'Online'],
    ['every line down', allUplinksDown(), 'Offline'],
    // the leases are still there: the checks decide
    ['every check failed', { ...inverted, health: failed }, 'Offline'],
    ['every IPv4 check failed, IPv6 works', { ...ipv6UnderIpv4OnlyMultiWan(), health: failed }, 'Online'],
  ];
  for (const [name, s, value] of scenarios) {
    const { up } = internetState(resolveUplinks(s.interfaces, s.config, s.health));
    assert.equal(up === undefined ? 'Not set up' : up ? 'Online' : 'Offline', value, `MilkGlance: ${name}`);
    const d = home(s);
    assert.equal(internetGlance(d, false).value, value, `Home: ${name}`);
    // what the other widgets go by
    assert.equal(d.wan?.up, up, name);
  }
  const { wan } = home(single(wanDown, wan6));
  assert.deepEqual([wan?.interface, wan?.uptime], ['wan6', 900]);
});

test('IPv6 lines’ failed checks say nothing about IPv4 they don’t watch', () => {
  const s = invertedDualWan();
  const v6 = (name: string) => liveIface(name, { proto: 'dhcpv6', ip6: '2001:db8::5', route: default6 });
  const link = (name: string) => section('interface', name, { mf_managed: '1', enabled: '1', family: 'ipv6' });
  const res = resolveUplinks(
    [liveIface('wan', { ip4: '203.0.113.5', gw: '203.0.113.1' }), v6('wan6'), v6('wan2_6')],
    {
      ...s.config,
      mwan3: [section('globals', 'globals', { enabled: '1', mf_strategy: 'backup' }), link('wan6'), link('wan2_6')],
    },
    { wan6: { status: 'offline', up: true }, wan2_6: { status: 'offline', up: true } },
  );
  assert.equal(res.multiWan, true);
  assert.equal(internetState(res).up, true);
});

test('an IPv4 line that’s down and out of Multi-WAN is no IPv6 link', () => {
  const s = invertedDualWan();
  const firewall = [section('zone', 'wan_z', { name: 'wan', network: ['wan', 'wan6', 'mfwan_lan1', 'wan2'] })];
  const res = resolveUplinks([...s.interfaces, { ...liveIface('wan2'), up: false }], { ...s.config, firewall }, s.health);
  assert.equal(res.multiWan, true);
  assert.ok(![...res.ipv4, ...res.ipv6].some((u) => u.name === 'wan2'));
});
