// Multi-WAN failover, tagged LAN3/LAN4 uplinks and custom LuCI policies.
import type { NetworkInterface } from '../src/lib/api/network.ts';
import type { Section } from '../src/lib/api/uci.ts';
import type { Mwan3HealthMap } from '../src/lib/api/uplinks.ts';
import type { Config as MultiWanConfig } from '../src/features/multi-wan/model.ts';
import { section } from './uci-fixture.ts';

export interface UplinkScenario {
  interfaces: NetworkInterface[];
  config: MultiWanConfig;
  health: Mwan3HealthMap;
}

export function liveIface(
  name: string,
  over: Partial<NetworkInterface> & { ip4?: string; ip6?: string; prefix6?: string; gw?: string; dns?: string[] } = {},
): NetworkInterface {
  const { ip4, ip6, prefix6, gw, dns, ...rest } = over;
  return {
    interface: name,
    up: true,
    proto: 'dhcp',
    ...(ip4 !== undefined ? { 'ipv4-address': [{ address: ip4, mask: 24 }] } : {}),
    ...(ip6 !== undefined ? { 'ipv6-address': [{ address: ip6, mask: 64 }] } : {}),
    ...(prefix6 !== undefined
      ? {
          'ipv6-prefix': [
            {
              address: prefix6.split('/')[0] ?? prefix6,
              mask: Number(prefix6.split('/')[1] ?? 56),
            },
          ],
        }
      : {}),
    ...(gw !== undefined ? { route: [{ target: '0.0.0.0', mask: 0, nexthop: gw }] } : {}),
    ...(dns !== undefined ? { 'dns-server': dns } : {}),
    ...rest,
  };
}

const baseLan = (): Section[] => [
  section('interface', 'loopback', { device: 'lo', proto: 'static', ipaddr: ['127.0.0.1/8'] }),
  section('device', 'cfg_brlan', { name: 'br-lan', type: 'bridge', ports: ['lan2', 'lan3', 'lan4', 'lan5'] }),
  section('interface', 'lan', { device: 'br-lan', proto: 'static', ipaddr: ['192.168.1.1/24'] }),
];

const baseFirewall = (wanNets: string[]): Section[] => [
  section('zone', 'lan_zone', { name: 'lan', network: ['lan'] }),
  section('zone', 'wan_zone', { name: 'wan', network: wanNets, masq: '1' }),
];

const mwan3Managed = (
  strategy: 'backup' | 'balance' | 'custom',
  links: { name: string; family?: 'ipv4' | 'ipv6'; tier?: string; weight?: string }[],
  enabled = true,
): Section[] => [
  section('globals', 'globals', { enabled: enabled ? '1' : '0', mmx_mask: '0x3F00', mf_strategy: strategy }),
  ...links.map((l) =>
    section('interface', l.name, {
      mf_managed: '1',
      enabled: '1',
      family: l.family ?? 'ipv4',
      track_ip: ['1.1.1.1', '8.8.8.8'],
      reliability: '1',
      interval: '5',
      timeout: '2',
      up: '3',
      down: '3',
      mf_weight: l.weight ?? '1',
      mf_tier: l.tier ?? '1',
    }),
  ),
];

/** Scenario 1: Inverted Dual-WAN — mfwan_lan1 (Primary, public IP on lan1.35) + wan (Secondary, private IP on eth1). */
export function invertedDualWan(): UplinkScenario {
  return {
    interfaces: [
      liveIface('lan', { device: 'br-lan', proto: 'static', ip4: '192.168.1.1' }),
      liveIface('wan', {
        device: 'eth1',
        l3_device: 'eth1',
        proto: 'dhcp',
        ip4: '192.168.38.181',
        gw: '192.168.38.1',
        dns: ['192.168.38.1'],
        uptime: 900,
      }),
      liveIface('mfwan_lan1', {
        device: 'lan1.35',
        l3_device: 'lan1.35',
        proto: 'dhcp',
        ip4: '203.0.113.10',
        gw: '203.0.113.1',
        dns: ['9.9.9.9', '1.1.1.1'],
        uptime: 3600,
      }),
    ],
    config: {
      network: [
        ...baseLan(),
        section('interface', 'wan', { device: 'eth1', proto: 'dhcp', metric: '20' }),
        section('device', 'mfwan_lan1_vlan', { type: '8021q', ifname: 'lan1', vid: '35', name: 'lan1.35' }),
        section('interface', 'mfwan_lan1', { device: 'lan1.35', proto: 'dhcp', metric: '10' }),
      ],
      firewall: baseFirewall(['wan', 'wan6', 'mfwan_lan1']),
      mwan3: mwan3Managed('backup', [{ name: 'mfwan_lan1' }, { name: 'wan' }]),
      ports: [
        { role: 'wan', device: 'eth1' },
        { role: 'lan', device: 'lan1' },
        { role: 'lan', device: 'lan2' },
        { role: 'lan', device: 'lan3' },
        { role: 'lan', device: 'lan4' },
        { role: 'lan', device: 'lan5' },
      ],
    },
    health: {
      mfwan_lan1: { status: 'online', up: true },
      wan: { status: 'online', up: true },
    },
  };
}

/** Scenario 2: Custom priority tiers — wan listed first (tier 3), mfwan_lan1 listed second (tier 1), wan_usb_4 third (tier 2). */
export function customPriorityDualWan(): UplinkScenario {
  const base = invertedDualWan();
  return {
    interfaces: [
      ...base.interfaces,
      liveIface('wan_usb_4', {
        device: 'wwan0',
        l3_device: 'wwan0',
        proto: 'dhcp',
        ip4: '100.64.20.5',
        gw: '100.64.20.1',
        dns: ['8.8.8.8'],
      }),
    ],
    config: {
      ...base.config,
      mwan3: mwan3Managed('custom', [
        { name: 'wan', tier: '3' },
        { name: 'mfwan_lan1', tier: '1' },
        { name: 'wan_usb_4', tier: '2' },
      ]),
    },
    health: {
      wan: { status: 'online', up: true },
      mfwan_lan1: { status: 'online', up: true },
      wan_usb_4: { status: 'online', up: true },
    },
  };
}

/** Scenario 3: Soft failover — primary mfwan_lan1 still netifd up with stale lease, mwan3 marks offline; wan is online. */
export function softFailoverDualWan(): UplinkScenario {
  const base = invertedDualWan();
  return {
    ...base,
    interfaces: base.interfaces.map((i) =>
      i.interface === 'wan'
        ? liveIface('wan', {
            device: 'eth1',
            l3_device: 'eth1',
            proto: 'dhcp',
            ip4: '198.51.100.20',
            gw: '198.51.100.1',
            dns: ['1.1.1.1'],
          })
        : i,
    ),
    health: {
      mfwan_lan1: { status: 'offline', up: true },
      wan: { status: 'online', up: true },
    },
  };
}

/** Scenario 4: Hard failover — primary mfwan_lan1 netifd down; backup wan is up & online. */
export function hardFailoverDualWan(): UplinkScenario {
  const base = softFailoverDualWan();
  return {
    ...base,
    interfaces: base.interfaces.map((i) =>
      i.interface === 'mfwan_lan1' ? { interface: 'mfwan_lan1', up: false, proto: 'dhcp', device: 'lan1.35' } : i,
    ),
    health: {
      mfwan_lan1: { status: 'offline', up: false },
      wan: { status: 'online', up: true },
    },
  };
}

/** Scenario 5: All uplinks down — must never fall back to lan, loopback, or WireGuard tunnels. */
export function allUplinksDown(): UplinkScenario {
  const base = invertedDualWan();
  return {
    ...base,
    interfaces: [
      liveIface('loopback', { device: 'lo', proto: 'static', ip4: '127.0.0.1' }),
      liveIface('lan', { device: 'br-lan', proto: 'static', ip4: '192.168.1.1' }),
      liveIface('wg_in', { device: 'wg_in', proto: 'wireguard', ip4: '10.42.17.1' }),
      { interface: 'mfwan_lan1', up: false, proto: 'dhcp', device: 'lan1.35' },
      { interface: 'wan', up: false, proto: 'dhcp', device: 'eth1' },
    ],
    health: {
      mfwan_lan1: { status: 'offline', up: false },
      wan: { status: 'offline', up: false },
    },
  };
}

/** Scenario 6: WANs moved to lan3 & lan4 (VLAN 35 & VLAN 40), with built-in eth1/wan unplugged/disabled. */
export function lan3Lan4DualWan(): UplinkScenario {
  return {
    interfaces: [
      liveIface('lan', { device: 'br-lan', proto: 'static', ip4: '192.168.1.1' }),
      { interface: 'wan', up: false, proto: 'dhcp', device: 'eth1' },
      liveIface('mfwan_lan3', {
        device: 'lan3.35',
        l3_device: 'lan3.35',
        proto: 'dhcp',
        ip4: '203.0.113.30',
        gw: '203.0.113.1',
        dns: ['9.9.9.9'],
      }),
      liveIface('mfwan_lan4', {
        device: 'lan4.40',
        l3_device: 'pppoe-mf4',
        proto: 'pppoe',
        ip4: '198.51.100.40',
        gw: '198.51.100.1',
        dns: ['1.1.1.1'],
      }),
    ],
    config: {
      network: [
        section('interface', 'loopback', { device: 'lo', proto: 'static', ipaddr: ['127.0.0.1/8'] }),
        section('device', 'cfg_brlan', { name: 'br-lan', type: 'bridge', ports: ['lan1', 'lan2', 'lan5'] }),
        section('interface', 'lan', { device: 'br-lan', proto: 'static', ipaddr: ['192.168.1.1/24'] }),
        section('interface', 'wan', { device: 'eth1', proto: 'dhcp', disabled: '1' }),
        section('device', 'mfwan_lan3_vlan', { type: '8021q', ifname: 'lan3', vid: '35', name: 'lan3.35' }),
        section('interface', 'mfwan_lan3', { device: 'lan3.35', proto: 'dhcp', metric: '10' }),
        section('device', 'mfwan_lan4_vlan', { type: '8021q', ifname: 'lan4', vid: '40', name: 'lan4.40' }),
        section('interface', 'mfwan_lan4', {
          device: 'lan4.40',
          proto: 'pppoe',
          pppname: 'pppoe-mf4',
          username: 'isp2',
          password: 'secret',
          metric: '20',
        }),
      ],
      firewall: baseFirewall(['wan', 'wan6', 'mfwan_lan3', 'mfwan_lan4']),
      mwan3: mwan3Managed('backup', [{ name: 'mfwan_lan3' }, { name: 'mfwan_lan4' }]),
      ports: [
        { role: 'wan', device: 'eth1' },
        { role: 'lan', device: 'lan1' },
        { role: 'lan', device: 'lan2' },
        { role: 'lan', device: 'lan3' },
        { role: 'lan', device: 'lan4' },
        { role: 'lan', device: 'lan5' },
      ],
    },
    health: {
      mfwan_lan3: { status: 'online', up: true },
      mfwan_lan4: { status: 'online', up: true },
    },
  };
}

/** Scenario 7: IPv6 on wan6 under IPv4-only Multi-WAN (mfwan_lan1 primary IPv4, wan secondary IPv4). */
export function ipv6UnderIpv4OnlyMultiWan(): UplinkScenario {
  const base = invertedDualWan();
  return {
    ...base,
    interfaces: [
      ...base.interfaces,
      liveIface('wan6', {
        device: 'eth1',
        proto: 'dhcpv6',
        ip6: '2001:db8:1::1',
        prefix6: '2001:db8:100::/56',
        dns: ['2606:4700:4700::1111'],
      }),
    ],
  };
}
