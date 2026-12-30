// The global kernel routing & packet-marking contract across every MilkFlint
// feature that installs marks, ip rules, routing tables or nftables hooks:
//   - VPN client slots 1..15 (src/features/vpn-client/sections.ts)
//   - VPN inbound-reply conntrack bit (features/vpn/nftables.d/*)
//   - Tailscale exit node & own-traffic mark (src/features/tailscale/sections.ts)
//   - Multi-WAN mwan3 marks, tables & rules (../package/milkflint/mwan3/routing.patch)
//   - Static routes (src/features/static-routes/model.ts)
//
// If two features ever claim overlapping mark bits, ip rule priorities or
// routing table IDs, traffic breaks silently only when both are on together.
// This test asserts disjointness statically across the entire design space AND
// dynamically on a router with every feature active at once.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { afterEach, test } from 'node:test';
import { newLine, type Plan } from '../src/features/multi-wan/model.ts';
import { wanTable } from '../src/features/multi-wan/sections.ts';
import { OWN_MARK as TS_OWN_MARK, PRIORITY as TS_PRIORITY, TABLE as TS_TABLE } from '../src/features/tailscale/sections.ts';
import {
  MARK_MASK as VPN_MARK_MASK,
  slotMark,
  slotPriority,
  slotTable,
  tunnelRules,
} from '../src/features/vpn-client/sections.ts';
import { list, str } from '../src/lib/api/uci.ts';
import { type FakeRouter, fakeRouter } from './fake-router.ts';
import { pages, type Provider, serverOn } from './pages.ts';
import { section } from './uci-fixture.ts';

const REPO_ROOT = resolve(import.meta.dirname, '..', '..');

interface MaskClaim {
  owner: string;
  space: 'fwmark' | 'ctmark';
  mask: number;
}

/** Parse "0xVAL/0xMASK" or "0xMASK" as an unsigned 32-bit integer. */
function parseMask(spec: string): number {
  const part = spec.includes('/') ? (spec.split('/')[1] ?? '') : spec;
  const n = Number.parseInt(part.trim(), 16);
  assert.ok(Number.isFinite(n) && n > 0, `bad mask: ${spec}`);
  return n >>> 0;
}

/** Assert every pair of claims in the same mark space is bitwise-disjoint. */
function assertDisjointMasks(claims: readonly MaskClaim[]): void {
  for (let i = 0; i < claims.length; i++) {
    for (let j = i + 1; j < claims.length; j++) {
      const a = claims[i];
      const b = claims[j];
      assert.ok(a !== undefined && b !== undefined);
      if (a.space !== b.space) continue;
      const overlap = (a.mask & b.mask) >>> 0;
      assert.equal(
        overlap,
        0,
        `${a.space} bit collision between ${a.owner} (0x${a.mask.toString(16)}) and ${b.owner} (0x${b.mask.toString(16)}): overlap 0x${overlap.toString(16)}`,
      );
    }
  }
}

test('packet and conntrack mark masks are pairwise disjoint and match the router nftables/mwan3 drop-ins', () => {
  const inboundPre = readFileSync(
    resolve(
      REPO_ROOT,
      '../package/milkflint/milkflint-ui/files/features/vpn/nftables.d/chain-pre/forward_wan/35-milkflint-vpn-inbound.nft',
    ),
    'utf8',
  );
  const inboundPost = readFileSync(
    resolve(
      REPO_ROOT,
      '../package/milkflint/milkflint-ui/files/features/vpn/nftables.d/chain-post/mangle_prerouting/35-milkflint-vpn-inbound.nft',
    ),
    'utf8',
  );
  const mwan3Config = readFileSync(resolve(REPO_ROOT, '../package/milkflint/mwan3/mwan3.config'), 'utf8');

  const inboundBitMatch = /ct mark or (0x[0-9a-f]+)/i.exec(inboundPre);
  assert.ok(inboundBitMatch?.[1] !== undefined, 'could not parse VPN inbound ct mark bit');
  const inboundBit = parseMask(inboundBitMatch[1]);

  const clearMaskMatch = /meta mark and (0x[0-9a-f]+)/i.exec(inboundPost);
  assert.ok(clearMaskMatch?.[1] !== undefined, 'could not parse VPN inbound clear mask');
  const clearMask = parseMask(clearMaskMatch[1]);
  const vpnMask = parseMask(VPN_MARK_MASK);
  assert.equal((clearMask ^ vpnMask) >>> 0, 0xffffffff, 'inbound reply clear mask must clear only VPN slot bits');

  const mwanMaskMatch = /option mmx_mask\s+'?(0x[0-9a-f]+)'?/i.exec(mwan3Config);
  assert.ok(mwanMaskMatch?.[1] !== undefined, 'could not parse mwan3 mmx_mask');
  const mwanMask = parseMask(mwanMaskMatch[1]);
  const tsMask = parseMask(TS_OWN_MARK);
  assert.equal(TS_OWN_MARK, '0x80000/0xff0000');
  assert.deepEqual([mwanMask, vpnMask, inboundBit], [0x3f00, 0xf0000000, 0x08000000]);

  // The AdGuard DNS proxy borrows its tunnel's slot. It must replace
  // only those bits, even when another mark was already on this packet.
  const rust = (file: string) => readFileSync(resolve(REPO_ROOT, 'rust/crates', file), 'utf8');
  const owner = rust('milkflint-security/src/adguardhome/model.rs');
  const keep = /meta skuid \{uid\} meta mark set meta mark & (0x[\da-f]+) \| \{mark:/.exec(owner)?.[1];
  assert.ok(keep !== undefined);
  assert.equal(parseMask(keep), clearMask);
  assert.match(rust('milkflint-sys/src/vpn.rs'), /VPN_USER: &str = "adguardvpn"/);
  for (let slot = 1; slot <= 15; slot++) {
    const old = mwanMask | tsMask | inboundBit;
    const marked: number = ((old & parseMask(keep)) | Number.parseInt(slotMark(slot), 16)) >>> 0;
    assert.equal((marked & vpnMask) >>> 0, slot * 0x10000000);
    assert.equal(marked & clearMask, old);
  }

  // fwmark space: VPN slots, Tailscale own mark, Multi-WAN mwan3
  assertDisjointMasks([
    { owner: 'vpn-client slots (0xf0000000)', space: 'fwmark', mask: vpnMask },
    { owner: 'tailscale own traffic', space: 'fwmark', mask: tsMask },
    { owner: 'mwan3 multi-wan', space: 'fwmark', mask: mwanMask },
  ]);

  // ctmark space: VPN inbound reply bit and mwan3 conntrack restore mask (mwan3 stores mmx_mask in connmark too)
  assertDisjointMasks([
    { owner: 'vpn inbound reply ct mark', space: 'ctmark', mask: inboundBit },
    { owner: 'mwan3 connmark', space: 'ctmark', mask: mwanMask },
    { owner: 'tailscale mark (if ever mirrored)', space: 'ctmark', mask: tsMask },
    { owner: 'vpn slot bits', space: 'ctmark', mask: vpnMask },
  ]);

  // Clearing VPN slot bits on inbound replies must leave mwan3 and Tailscale marks completely intact
  assert.equal((mwanMask & clearMask) >>> 0, mwanMask, 'VPN inbound clear must preserve mwan3 fwmark');
  assert.equal((tsMask & clearMask) >>> 0, tsMask, 'VPN inbound clear must preserve Tailscale fwmark');
});

test('priorities change DSCP, and CAKE only reads packet marks when a mask is configured', () => {
  const classifier = readFileSync(resolve(REPO_ROOT, 'rust/crates/milkflint-network/src/priorities/nft.rs'), 'utf8');
  assert.match(classifier, /dscp set/);
  assert.doesNotMatch(classifier, /\b(?:meta|ct) mark set\b/);
  // Read the tracked kernel patch. The later KUnit diff writes test
  // packets' marks deliberately and is not part of the classifier.
  const cake =
    readFileSync(resolve(REPO_ROOT, 'ui/tests/fixtures/cake-mark.txt'), 'utf8').split(/^diff --git .*KUnit/m, 1)[0] ?? '';
  assert.match(cake, /mark = mask \? \(skb->mark & mask\) >> __ffs\(mask\) : 0/);
  assert.doesNotMatch(cake, /skb->mark\s*(?:[|&^]?=(?!=)|\+\+|--)/);
});

test('ip rule priorities and routing table IDs are strictly disjoint and ordered across VPN, Tailscale and Multi-WAN', () => {
  // Parse mwan3 priority & table offsets directly from routing.patch so drift is caught immediately
  const mwanPatch = readFileSync(resolve(REPO_ROOT, '../package/milkflint/mwan3/routing.patch'), 'utf8');
  assert.match(mwanPatch, /\$\(\(id\+5000\)\)/, 'mwan3 iif rule offset');
  assert.match(mwanPatch, /\$\(\(id\+6000\)\)/, 'mwan3 fwmark lookup rule offset');
  assert.match(mwanPatch, /\$\(\(id\+7000\)\)/, 'mwan3 unreachable rule offset');
  assert.match(mwanPatch, /\$\(\(30000\+id\)\)/, 'mwan3 routing table base');

  const priorities = new Map<number, string>();
  const tables = new Map<number, string>();
  const claimPrio = (p: number, owner: string): void => {
    const prev = priorities.get(p);
    assert.equal(prev, undefined, `ip rule priority ${p} collision: ${prev ?? ''} vs ${owner}`);
    priorities.set(p, owner);
  };
  const claimTable = (t: number, owner: string): void => {
    const prev = tables.get(t);
    assert.equal(prev, undefined, `routing table ${t} collision: ${prev ?? ''} vs ${owner}`);
    tables.set(t, owner);
  };

  // Tailscale static priorities (and tailscaled's own 5210, 5230, 5250, 5270)
  for (const [k, p] of Object.entries(TS_PRIORITY)) claimPrio(p, `tailscale.${k}`);
  for (const p of [5210, 5230, 5250, 5270]) claimPrio(p, `tailscaled.${p}`);
  claimTable(Number(TS_TABLE), 'tailscale');

  // All 15 possible VPN client slots
  for (let slot = 1; slot <= 15; slot++) {
    const base = slotPriority(slot);
    const rules = tunnelRules('wg_out');
    for (let i = 0; i < rules.length; i++) claimPrio(base + i, `vpn.slot${slot}.${rules[i] ?? ''}`);
    claimTable(Number(slotTable(slot)), `vpn.slot${slot}`);
    // Verify slotMark format round-trips
    assert.match(slotMark(slot), /^0x[1-9a-f]0000000\/0xf0000000$/);
  }

  // Up to 16 Multi-WAN interfaces (id = 1..16, plus blackhole=254, unreachable=253)
  for (let id = 1; id <= 16; id++) {
    claimPrio(5000 + id, `mwan3.iif.${id}`);
    claimPrio(6000 + id, `mwan3.fwmark.${id}`);
    claimPrio(7000 + id, `mwan3.unreachable.${id}`);
    claimTable(30000 + id, `mwan3.table.${id}`);
    assert.ok(wanTable(30000 + id, 16), `wanTable must guard table ${30000 + id}`);
  }
  claimPrio(6253, 'mwan3.unreachable_policy');
  claimPrio(6254, 'mwan3.blackhole_policy');

  // Ordering invariants that data-plane correctness depends on (widen to number so TS verifies dynamically too):
  const num = (v: number): number => v;
  // 1. Tailscale local/tailnet (890, 900) MUST precede VPN tunnels (1000+) so tailnet traffic doesn't get hijacked by a VPN.
  assert.ok(num(TS_PRIORITY.tailnet) < slotPriority(1), 'tailnet routes must run before VPN slot 1');
  // 2. All 15 VPN slots (1000..1143) MUST precede Tailscale exit (1500) so explicit VPN policy wins over default exit.
  assert.ok(slotPriority(15) + 3 < num(TS_PRIORITY.exit), 'all VPN slots must finish before Tailscale exit');
  // 3. Tailscale exit + stop + rest (1500..1590) MUST precede mwan3 (5001+) so a stopped exit node cannot leak to WAN2.
  assert.ok(num(TS_PRIORITY.rest) < 5001, 'Tailscale exit/stop rules must precede mwan3');
  // 4. Tailscale own-traffic jump (5200 -> 5300) MUST leap over tailscaled (5210..5270) and still land BEFORE mwan3 fwmark (6001+)
  //    so tailscaled's own encapsulated packets still hit mwan3's active WAN!
  assert.ok(
    num(TS_PRIORITY.own) < 5210 && num(TS_PRIORITY.after) > 5270 && num(TS_PRIORITY.after) < 6001,
    'Tailscale own jump must reach mwan3',
  );
  // 5. All VPN slots + Tailscale kill switches MUST precede mwan3 fwmark lookup (6001+) so a kill switch never leaks to either WAN.
  assert.ok(slotPriority(15) + 2 < 6001 && num(TS_PRIORITY.stop) < 6001, 'kill switches must beat Multi-WAN');
});

const KEY = `${'a'.repeat(42)}A=`;
const OTHER = `${'b'.repeat(42)}E=`;
const PROVIDER: Provider = {
  privateKey: KEY,
  address: '10.64.12.7/32',
  publicKey: OTHER,
  endpoint: 'vpn.example.com',
  dns: ['10.64.0.1'],
};

let router: FakeRouter | undefined;
afterEach(() => {
  router?.restore();
  router = undefined;
});

test('a fully-loaded router with VLANs, Dual WAN, 4 VPNs, Tailscale, Remote Access, DDNS and static routes has zero collisions', async () => {
  router = fakeRouter({
    network: [
      section('interface', 'loopback', { device: 'lo', proto: 'static', ipaddr: ['127.0.0.1/8'] }),
      section('device', 'cfg030f15', { name: 'br-lan', type: 'bridge', ports: ['lan1', 'lan2', 'lan3', 'lan4', 'lan5'] }),
      section('interface', 'lan', { device: 'br-lan', proto: 'static', ipaddr: ['192.168.1.1/24'], ip6assign: '60' }),
      section('interface', 'wan', { device: 'eth1', proto: 'dhcp' }),
      section('interface', 'wan6', { device: 'eth1', proto: 'dhcpv6' }),
      section('interface', 'wan_usb', { device: 'usb0', proto: 'dhcp' }),
    ],
    wireless: [
      section('wifi-device', 'radio0', { band: '2g', country: 'DE' }),
      section('wifi-device', 'radio1', { band: '5g', country: 'DE' }),
      section('wifi-iface', 'default_radio0', { device: 'radio0', mode: 'ap', network: ['lan'], ssid: 'Home', dtim_period: '1' }),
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
        network: ['wan', 'wan6', 'wan_usb'],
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
    sqm: [],
    openvpn: [],
    tailscale: [section('settings', 'settings', { port: '41641', fw_mode: 'nftables' })],
  });

  const p = pages(router.apply);
  const cam = await p.addSubnet('cameras', '30', ['lan3']);
  const iot = await p.addSubnet('devices', '20', ['lan4']);
  const work = await p.addSubnet('work', '40', ['lan5']);
  const guest = await p.addSubnet('visitors', '9');

  await p.multiWan((): Plan => ({
    enabled: true,
    strategy: 'custom',
    links: [newLine('wan', 'ipv4'), newLine('wan_usb', 'ipv4')],
    rules: [
      {
        family: 'ipv4',
        source: '192.168.40.0/24',
        destination: '',
        proto: 'all',
        port: '',
        link: 'wan',
        sticky: true,
        fallback: true,
      },
    ],
  }));
  await p.addDdns({ provider: 'duckdns', duckSubdomain: 'home-follow', password: 'tok', ipSource: 'web' });
  await p.addDdns({
    provider: 'duckdns',
    duckSubdomain: 'home-wan1',
    password: 'tok',
    ipSource: 'network',
    interfaceName: 'wan',
  });
  await p.addTunnel(PROVIDER, { who: 'only', macs: ['aa:00:00:00:00:01'], guests: [work], killSwitch: true });
  await p.addTunnel({ ...PROVIDER, address: '10.64.12.8/32' }, { who: 'none', guests: [guest], killSwitch: true });
  await p.addOvpnTunnel('uk.example.com 1194 (UDP)', { who: 'none', guests: [iot], killSwitch: true });
  await p.remoteAccess(serverOn([cam, iot], [{ name: 'Phone', publicKey: OTHER }], KEY));
  await p.tailscale((f) => ({
    ...f,
    enabled: true,
    share: true,
    shareNets: ['lan', cam],
    reach: true,
    reachNets: ['lan', cam],
    useExit: true,
    exitNode: '100.64.0.9',
    exitName: 'exit',
    exitNets: [cam],
    exitRouter: true,
  }));
  await p.addStaticRoute('ipv4', { target: '10.99.0.0/24', gateway: '192.168.1.254', interface: 'lan' });

  // Audit every live UCI routing rule & mark across the assembled config
  const net = router.configs['network'] ?? [];
  const fw = router.configs['firewall'] ?? [];
  const mwan = router.configs['mwan3'] ?? [];
  const mwanLinkCount = mwan.filter((s) => s['.type'] === 'interface').length;

  const seenRules = new Map<string, string>();
  const seenTables = new Map<string, Set<string>>();
  for (const s of net.filter((x) => x['.type'] === 'rule' || x['.type'] === 'rule6')) {
    const prio = Number(str(s, 'priority'));
    assert.ok(Number.isFinite(prio), `rule ${s['.name']} has valid priority`);
    const key = `${s['.type']}:${prio}`;
    // Tailscale can intentionally share priority 1500/1510 across multiple networks (different `in`),
    // so key by (family, priority, in, mark) and verify no two distinct features share a priority!
    const feature = s['.name'].startsWith('tailscale_') ? 'tailscale' : s['.name'].replace(/_(main|via|kill|out)6?$/, '');
    const prev = seenRules.get(key);
    assert.ok(
      prev === undefined || prev === feature,
      `priority collision on ${key}: ${prev ?? ''} vs ${feature} (${s['.name']})`,
    );
    seenRules.set(key, feature);

    // Must not land inside mwan3's reserved priority bands (5001..5000+N, 6001..6000+N, 7001..7000+N)
    for (let id = 1; id <= mwanLinkCount; id++) {
      assert.notEqual(prio, 5000 + id, `${s['.name']} collides with mwan3 iif rule`);
      assert.notEqual(prio, 6000 + id, `${s['.name']} collides with mwan3 fwmark rule`);
      assert.notEqual(prio, 7000 + id, `${s['.name']} collides with mwan3 unreachable rule`);
    }

    const lookup = str(s, 'lookup');
    if (lookup !== undefined && lookup !== 'main') {
      assert.ok(!wanTable(Number(lookup), mwanLinkCount), `${s['.name']} looks up mwan3 table ${lookup}`);
      const owners = seenTables.get(lookup) ?? new Set<string>();
      owners.add(feature);
      seenTables.set(lookup, owners);
    }
  }
  for (const [table, owners] of seenTables) {
    assert.equal(owners.size, 1, `routing table ${table} claimed by multiple features: ${[...owners].join(', ')}`);
  }

  // Every firewall MARK rule must only touch bits disjoint from mwan3 (0x3f00) and Tailscale (0xff0000)
  const mwanMask = 0x3f00;
  const tsMask = 0xff0000;
  const seenSlots = new Map<number, string>();
  for (const s of fw.filter((x) => x['.type'] === 'rule' && str(x, 'target')?.toUpperCase() === 'MARK')) {
    const xmark = str(s, 'set_xmark') ?? str(s, 'set_mark');
    assert.ok(xmark !== undefined, `MARK rule ${s['.name']} has mark`);
    const [valHex = '', maskHex = '0xffffffff'] = xmark.split('/');
    const val = Number.parseInt(valHex, 16) >>> 0;
    const mask = Number.parseInt(maskHex, 16) >>> 0;
    assert.equal((mask & mwanMask) >>> 0, 0, `${s['.name']} mark mask collides with mwan3`);
    assert.equal((mask & tsMask) >>> 0, 0, `${s['.name']} mark mask collides with Tailscale`);
    const tunnel = s['.name'].replace(/_mark6?_.*$/, '');
    const prev = seenSlots.get(val);
    assert.ok(
      prev === undefined || prev === tunnel,
      `VPN mark value 0x${val.toString(16)} shared by ${prev ?? ''} and ${tunnel}`,
    );
    seenSlots.set(val, tunnel);
  }
  assert.equal(seenSlots.size, 3, 'three distinct VPN tunnels have three distinct non-overlapping marks');
  // Every WAN link in mwan3 is also in the wan firewall zone
  const wanZoneNets = new Set(
    list(
      fw.find((s) => s['.type'] === 'zone' && str(s, 'name') === 'wan'),
      'network',
    ),
  );
  for (const iface of mwan.filter((s) => s['.type'] === 'interface')) {
    assert.ok(wanZoneNets.has(iface['.name']), `mwan3 interface ${iface['.name']} is missing from wan zone`);
  }
});
