import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  enrichNeighbours,
  filterNeighbours,
  isIpv4Literal,
  isIpv6Literal,
  localScanDevices,
  neighbourStateInfo,
  parseArpScanOutput,
  parseNslookupOutput,
  parsePingOutput,
  parseTracerouteOutput,
  quickTargets,
  resolveAddressFamily,
  sourceDevices,
  validateDnsServer,
  validateHost,
} from '@/features/diagnostics/model';
import type { NetworkInterface } from '@/lib/api/network';
import { resolveUplinks } from '@/lib/api/uplinks';
import { invertedDualWan, softFailoverDualWan } from './uplink-fixture.ts';

test('host and DNS server validation accepts valid targets and rejects option/shell injection', () => {
  assert.equal(validateHost('openwrt.org'), undefined);
  assert.equal(validateHost('1.1.1.1'), undefined);
  assert.equal(validateHost('2606:4700:4700::1111'), undefined);
  assert.equal(validateHost('::1'), undefined);
  assert.equal(validateHost('_dmarc.example.com', true), undefined);
  assert.ok(validateHost('_dmarc.example.com', false) !== undefined);

  assert.ok(validateHost('') !== undefined);
  assert.ok(validateHost('   ') !== undefined);
  assert.ok(validateHost('-c 5 1.1.1.1') !== undefined, 'refuses leading hyphen');
  assert.ok(validateHost('openwrt..org') !== undefined, 'refuses empty labels');
  assert.ok(validateHost('$(touch /tmp/x)') !== undefined);
  assert.ok(validateHost('1.1.1.1; id') !== undefined);
  assert.ok(validateHost(':::') !== undefined, 'IPv6 requires hex digits');
  assert.ok(validateHost('a'.repeat(254)) !== undefined);

  assert.equal(validateDnsServer(''), undefined);
  assert.equal(validateDnsServer('1.1.1.1'), undefined);
  assert.equal(validateDnsServer('2606:4700:4700::1111'), undefined);
  assert.equal(validateDnsServer('dns.quad9.net'), undefined);
  assert.ok(validateDnsServer('not-dotted') !== undefined);
  assert.ok(validateDnsServer('-type=any') !== undefined);

  assert.equal(isIpv4Literal('192.168.1.1'), true);
  assert.equal(isIpv4Literal('openwrt.org'), false);
  assert.equal(isIpv6Literal('fe80::1'), true);
  assert.equal(isIpv6Literal('192.168.1.1'), false);

  assert.equal(resolveAddressFamily('2606:4700:4700::1111', 'ipv4', true, true), 'ipv6');
  assert.equal(resolveAddressFamily('1.1.1.1', 'ipv6', true, true), 'ipv4');
  assert.equal(resolveAddressFamily('openwrt.org', 'ipv6', true, true), 'ipv6');
  assert.equal(resolveAddressFamily('openwrt.org', 'ipv4', false, true), 'ipv6');
  assert.equal(resolveAddressFamily('openwrt.org', 'ipv6', true, false), 'ipv4');
});

const sampleInterfaces: NetworkInterface[] = [
  { interface: 'loopback', up: true, proto: 'static', device: 'lo', l3_device: 'lo' },
  {
    interface: 'lan',
    up: true,
    proto: 'static',
    device: 'br-lan',
    l3_device: 'br-lan',
    'ipv4-address': [{ address: '192.168.1.1', mask: 24 }],
  },
  {
    interface: 'wan',
    up: true,
    proto: 'dhcp',
    device: 'eth1',
    l3_device: 'eth1',
    'ipv4-address': [{ address: '203.0.113.10', mask: 24 }],
    route: [{ target: '0.0.0.0', mask: 0, nexthop: '203.0.113.1' }],
    'dns-server': ['1.1.1.1', '9.9.9.9'],
  },
  {
    interface: 'wan6',
    up: true,
    proto: 'dhcpv6',
    device: 'eth1',
    l3_device: 'eth1',
  },
  {
    interface: 'guest',
    up: true,
    proto: 'static',
    device: 'br-guest',
    l3_device: 'br-guest',
  },
  {
    interface: 'wg_out',
    up: false,
    proto: 'wireguard',
    device: 'wg_out',
  },
];

test('quick targets and source/scan devices derive live gateway, DNS and deduplicated interfaces', () => {
  const targets = quickTargets(sampleInterfaces, { ping: 'openwrt.org', route: 'openwrt.org', dns: 'openwrt.org' }, true);
  assert.deepEqual(
    targets.map((t) => [t.label, t.host]),
    [
      ['WAN gateway', '203.0.113.1'],
      ['WAN DNS', '1.1.1.1'],
      ['openwrt.org', 'openwrt.org'],
      ['2606:4700:4700::1111', '2606:4700:4700::1111'],
    ],
  );

  // Deduplicates eth1 shared by wan and wan6, skips loopback and down wg_out
  assert.deepEqual(
    sourceDevices(sampleInterfaces).map((d) => d.label),
    ['wan (eth1)', 'lan (br-lan)', 'guest (br-guest)'],
  );
  assert.deepEqual(
    localScanDevices(sampleInterfaces).map((d) => d.device),
    ['br-lan', 'br-guest', 'eth1'],
  );
});

test('parsePingOutput handles BusyBox IPv4, IPv6, partial loss and unreachable hosts', () => {
  const busyboxOk = [
    'PING openwrt.org (64.226.122.113): 56 data bytes',
    '64 bytes from 64.226.122.113: seq=0 ttl=55 time=14.231 ms',
    '64 bytes from 64.226.122.113: seq=1 ttl=55 time=13.902 ms',
    '',
    '--- openwrt.org ping statistics ---',
    '2 packets transmitted, 2 packets received, 0% packet loss',
    'round-trip min/avg/max = 13.902/14.066/14.231 ms',
  ].join('\n');

  const p = parsePingOutput(busyboxOk, '', true);
  assert.equal(p.status, 'reachable');
  assert.equal(p.resolvedIp, '64.226.122.113');
  assert.equal(p.transmitted, 2);
  assert.equal(p.received, 2);
  assert.equal(p.lossPercent, 0);
  assert.deepEqual(p.rtt, { min: 13.902, avg: 14.066, max: 14.231 });
  assert.equal(p.replies.length, 2);
  assert.deepEqual(p.replies[0], { bytes: 64, from: '64.226.122.113', seq: 0, ttl: 55, timeMs: 14.231 });

  const iputilsPartial = [
    'PING 1.1.1.1 (1.1.1.1) 56(84) bytes of data.',
    '64 bytes from 1.1.1.1: icmp_seq=1 ttl=58 time=8.50 ms',
    '--- 1.1.1.1 ping statistics ---',
    '2 packets transmitted, 1 received, 50% packet loss, time 1002ms',
    'rtt min/avg/max/mdev = 8.500/8.500/8.500/0.000 ms',
  ].join('\n');
  const partial = parsePingOutput(iputilsPartial, '', true);
  assert.equal(partial.status, 'partial');
  assert.equal(partial.lossPercent, 50);

  const unreachable = [
    'PING 192.0.2.1 (192.0.2.1): 56 data bytes',
    '--- 192.0.2.1 ping statistics ---',
    '3 packets transmitted, 0 packets received, 100% packet loss',
  ].join('\n');
  assert.equal(parsePingOutput(unreachable, '', false).status, 'unreachable');
  assert.equal(parsePingOutput('', 'ping: bad address ‘nope.invalid’', false).status, 'error');
});

test('parseTracerouteOutput parses numeric hops, named hops, timeouts and reached status', () => {
  const output = [
    'traceroute to openwrt.org (64.226.122.113), 20 hops max, 46 byte packets',
    ' 1  192.168.1.1  0.412 ms',
    ' 2  * ',
    ' 3  core.isp.example (198.51.100.1)  6.125 ms',
    ' 4  64.226.122.113  14.880 ms',
  ].join('\n');

  const tr = parseTracerouteOutput(output, '');
  assert.equal(tr.targetIp, '64.226.122.113');
  assert.equal(tr.maxHops, 20);
  assert.equal(tr.reached, true);
  assert.equal(tr.respondedCount, 3);
  assert.equal(tr.hops.length, 4);
  assert.equal(tr.hops[1]?.timedOut, true);
  assert.equal(tr.hops[2]?.host, 'core.isp.example');
  assert.equal(tr.hops[2].ip, '198.51.100.1');
  assert.deepEqual(tr.hops[3]?.rttsMs, [14.88]);

  const incomplete = [
    'traceroute to 192.0.2.99 (192.0.2.99), 5 hops max, 46 byte packets',
    ' 1  192.168.1.1  0.300 ms !H',
    ' 2  *',
  ].join('\n');
  const tr2 = parseTracerouteOutput(incomplete, '');
  assert.equal(tr2.reached, false);
  assert.equal(tr2.hops[0]?.annotation, '!H');
});

test('parseNslookupOutput extracts A/AAAA, MX, TXT, CNAME, PTR records and DNS errors', () => {
  const dual = [
    'Server:		127.0.0.1',
    'Address:	127.0.0.1:53',
    '',
    'Name:      openwrt.org',
    'Address 1: 64.226.122.113',
    'Address 2: 2a03:b0c0:3:d0::1af1:1',
  ].join('\n');
  const res = parseNslookupOutput(dual, '');
  assert.equal(res.server, '127.0.0.1');
  assert.equal(res.errorHint, undefined);
  assert.deepEqual(res.records, [
    { type: 'A', name: 'openwrt.org', value: '64.226.122.113' },
    { type: 'AAAA', name: 'openwrt.org', value: '2a03:b0c0:3:d0::1af1:1' },
  ]);

  const mxTxt = [
    'Server:		1.1.1.1',
    'Address:	1.1.1.1#53',
    '',
    'Non-authoritative answer:',
    'www.example.com	canonical name = example.com',
    'example.com	mail exchanger = 10 mail.example.com',
    'example.com	text = "v=spf1 -all"',
    '1.1.1.1.in-addr.arpa	name = one.one.one.one',
  ].join('\n');
  const res2 = parseNslookupOutput(mxTxt, '');
  assert.equal(res2.canonicalName, 'example.com');
  assert.deepEqual(
    res2.records.map((r) => r.type),
    ['CNAME', 'MX', 'TXT', 'PTR'],
  );

  const nx = parseNslookupOutput('Server: 127.0.0.1\nAddress: 127.0.0.1:53\n\n** server can’t find nope.invalid: NXDOMAIN', '');
  assert.match(nx.errorHint ?? '', /NXDOMAIN/);
});

test('parseArpScanOutput parses tab-separated hosts, ignores headers and deduplicates replies', () => {
  const raw = [
    'Interface: br-lan, type: EN10MB, MAC: aa:bb:cc:dd:ee:00, IPv4: 192.168.1.1',
    'Starting arp-scan 1.10.0',
    '192.168.1.20\t11:22:33:44:55:66\tApple, Inc.',
    '192.168.1.20\t11:22:33:44:55:66\tApple, Inc. (DUP: 2)',
    '192.168.1.21\taa:bb:cc:11:22:33\t',
    '2 packets received by filter, 0 packets dropped by kernel',
  ].join('\n');
  assert.deepEqual(parseArpScanOutput(raw), [
    { ip: '192.168.1.20', mac: '11:22:33:44:55:66', vendor: 'Apple, Inc.', replies: 2 },
    { ip: '192.168.1.21', mac: 'aa:bb:cc:11:22:33', vendor: undefined, replies: 1 },
  ]);
});

test('ARP first reply time, VLAN tags and a different MAC answering for the same IP', () => {
  const rows = parseArpScanOutput(
    [
      '192.168.1.6\t00:1B:63:01:02:03 (00:10:20:30:40:50)\tExample Ltd (802.1Q VLAN=30)\tRTT=0.071 ms',
      '192.168.1.6\t00:1b:63:01:02:03\tExample Ltd (DUP: 2)\tRTT=0.831 ms',
      '192.168.1.6\taa:bb:cc:dd:ee:ff\t(Unknown: locally administered) (DUP: 3)\tRTT=4.600 ms',
      '192.168.1.7\t00:1b:63:01:02:03\t(Unknown)\tRTT=bad ms',
      '192.168.1.9\tb8:27:eb:01:02:03\t(Unknown) (802.2 LLC/SNAP) (802.1Q VLAN=40) (ARP Proto=0x1000)\tRTT=0.034 ms',
      '192.168.300.7\t00:1b:63:01:02:03\tbad IP',
      '192.168.1.8\t:::::::::::::::::\tbad MAC',
    ].join('\r\n'),
  );
  assert.deepEqual(rows, [
    { ip: '192.168.1.6', mac: '00:1b:63:01:02:03', vendor: 'Example Ltd', replies: 2, rttMs: 0.071, vlan: 30, sharedIp: true },
    { ip: '192.168.1.6', mac: 'aa:bb:cc:dd:ee:ff', vendor: undefined, replies: 1, rttMs: 4.6, sharedIp: true },
    { ip: '192.168.1.7', mac: '00:1b:63:01:02:03', vendor: undefined, replies: 1 },
    { ip: '192.168.1.9', mac: 'b8:27:eb:01:02:03', vendor: undefined, replies: 1, vlan: 40, rttMs: 0.034 },
  ]);
});

test('neighbour states decode Linux NUD bitmasks and enrich/filter entries cleanly', () => {
  assert.equal(neighbourStateInfo(0x02).label, 'Reachable');
  assert.equal(neighbourStateInfo(0x02).tone, 'success');
  assert.equal(neighbourStateInfo(0x04).label, 'Stale');
  assert.equal(neighbourStateInfo(0x20).label, 'Failed');
  assert.equal(neighbourStateInfo(0x20).tone, 'destructive');
  assert.equal(neighbourStateInfo(0x01).label, 'Incomplete');

  const rows = enrichNeighbours(
    [
      { ip: '192.168.1.50', mac: 'AA:BB:CC:DD:EE:01', dev: 'br-lan', family: 'ipv4', state: 0x04 },
      { ip: 'fe80::1', mac: 'AA:BB:CC:DD:EE:02', dev: 'eth1', family: 'ipv6', state: 0x02 },
      { ip: '192.168.1.99', mac: null, dev: 'br-lan', family: 'ipv4', state: 0x20 },
    ],
    { 'aa:bb:cc:dd:ee:01': { name: 'laptop.lan', ipaddrs: ['192.168.1.50'] } },
    { v4: [{ macaddr: 'aa:bb:cc:dd:ee:02', hostname: 'isp-gw' }], v6: [] },
  );

  // Reachable sorts before Stale before Failed
  assert.deepEqual(
    rows.map((r) => [r.ip, r.hostname, r.stateInfo.label]),
    [
      ['fe80::1', 'isp-gw', 'Reachable'],
      ['192.168.1.50', 'laptop', 'Stale'],
      ['192.168.1.99', undefined, 'Failed'],
    ],
  );
  assert.equal(filterNeighbours(rows, 'ipv6', '', '').length, 1);
  assert.equal(filterNeighbours(rows, 'all', 'br-lan', 'laptop').length, 1);
  assert.equal(filterNeighbours(rows, 'all', '', 'failed').length, 1);
});

test('validateHost: four numbers are an address, and one with leading zeros says how to write it', () => {
  assert.equal(validateHost('192.168.1.010'), 'Write it without leading zeros: 192.168.1.10.');
  assert.equal(validateHost('192.168.1.256'), 'Enter a valid IPv4 address.');
  assert.equal(validateHost('192.168.1.10'), undefined);
  assert.equal(validateHost('010.example.com'), undefined);
});

test('diagnostics quickTargets, sourceDevices, and localScanDevices follow resolved Multi-WAN uplinks', () => {
  const inv = invertedDualWan();
  const uplinks = resolveUplinks(inv.interfaces, inv.config, inv.health);
  const defaults = { ping: 'openwrt.org', route: 'openwrt.org', dns: 'openwrt.org' };

  const targets = quickTargets(inv.interfaces, defaults, false, uplinks);
  assert.equal(targets[0]?.host, '203.0.113.1', 'uses primary mfwan_lan1 gateway, not secondary wan');
  assert.equal(targets[1]?.host, '9.9.9.9', 'uses primary mfwan_lan1 DNS, not secondary wan');

  const sources = sourceDevices(inv.interfaces, uplinks);
  assert.equal(sources[0]?.iface, 'mfwan_lan1');
  assert.equal(sources[0].device, 'lan1.35');

  const scans = localScanDevices(inv.interfaces, uplinks);
  assert.equal(scans[0]?.iface, 'lan');

  const soft = softFailoverDualWan();
  const softUplinks = resolveUplinks(soft.interfaces, soft.config, soft.health);
  const softTargets = quickTargets(soft.interfaces, defaults, false, softUplinks);
  assert.equal(softTargets[0]?.host, '198.51.100.1');
  assert.equal(softTargets[1]?.host, '1.1.1.1');
});
