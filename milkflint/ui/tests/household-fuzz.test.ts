// Seeded stateful sequence fuzzer ("Chaos Household"): drives random valid
// sequences of saves across Subnets & VLANs, Firewall (rules, ordering, NAT,
// port forwards), Multi-WAN, Dynamic DNS, VPN client (WireGuard + OpenVPN +
// direct sites), Remote access, Tailscale, DNS intercept, Device control,
// Static routes and LAN IP moves onto one pretend Flint 2 (tests/fake-router.ts).
//
// After every single step, asserts:
//   1. Referential soundness across every UCI package
//   2. Zero Firewall page warnings under fw4-mirror
//   3. Zero packet-mark, ip-rule priority, or routing-table collisions
//   4. Zero page drift (every page reloads settled with nothing to rewrite)
//
// Configure depth with env vars:
//   FUZZ_SEEDS=25 FUZZ_STEPS=35   (default: fast CI run, ~1-2 s)
//   FUZZ_SEED=7                   (replay one exact seed)
//   FW4_FUZZ_STATES=/tmp/dir      (export unique firewall snapshots for real fw4)
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, test } from 'node:test';
import { enableAdGuard } from '../src/features/adguardhome/api.ts';
import { limitChanges, readLimits } from '../src/features/clients/limits.ts';
import { loadDdns } from '../src/features/ddns/api.ts';
import { formOf as ddnsFormOf, toSaveChanges as ddnsSaveChanges } from '../src/features/ddns/model.ts';
import { parsePeople, type PersonForm, personRules, PRESETS } from '../src/features/device-control/model.ts';
import { loadDns } from '../src/features/dns/api.ts';
import { INTERCEPT_SECTIONS, interceptSection } from '../src/features/dns/intercept.ts';
import { toChanges as dnsChanges } from '../src/features/dns/model.ts';
import { enableFilter } from '../src/features/dnsfilter/api.ts';
import { loadFirewall } from '../src/features/firewall/api.ts';
import { fw4Warnings } from '../src/features/firewall/model.ts';
import { loadInternetData } from '../src/features/internet/api.ts';
import { loadLan, loadTaken } from '../src/features/lan/api.ts';
import { lanSchema, toChanges as lanChanges } from '../src/features/lan/model.ts';
import { bridgeOffloadChange } from '../src/features/mode/api.ts';
import { initialForm, toRequest } from '../src/features/mode/model.ts';
import { loadConfig as loadMultiWan } from '../src/features/multi-wan/api.ts';
import {
  candidates as mwanCandidates,
  changes as multiWanChanges,
  newLine,
  type Plan,
  planError,
  readPlan,
  schema as multiWanSchema,
} from '../src/features/multi-wan/model.ts';
import { wanTable } from '../src/features/multi-wan/sections.ts';
import type { ExtraId } from '../src/features/networks.ts';
import { loadPasswords } from '../src/features/ppsk/api.ts';
import { passwordChanges, passwordsOf, passwordsSchema } from '../src/features/ppsk/model.ts';
import { loadPriorities } from '../src/features/priorities/api.ts';
import { toChanges as priorityChanges } from '../src/features/priorities/model.ts';
import { loadServer } from '../src/features/remote-access/api.ts';
import { drift as remoteDrift, removal as remoteRemoval } from '../src/features/remote-access/model.ts';
import { routesOf } from '../src/features/static-routes/model.ts';
import { loadTailscale } from '../src/features/tailscale/api.ts';
import { drift as tailscaleDrift } from '../src/features/tailscale/build.ts';
import { loadVlans } from '../src/features/vlans/api.ts';
import { l2Wanted, MAIN_KEY, netKey, vlanOf } from '../src/features/vlans/bridge.ts';
import { rangesBesides, toForm } from '../src/features/vlans/model.ts';
import type { PortView } from '../src/features/vlans/ports.ts';
import { freeAddress, type Internet, type Kind, vnetWanted, withAddress } from '../src/features/vlans/vnet.ts';
import { loadClient } from '../src/features/vpn-client/api.ts';
import { drift as vpnDrift } from '../src/features/vpn-client/model.ts';
import { isGuestNetwork } from '../src/features/wifi-guest/guest.ts';
import { inSubnet } from '../src/lib/api/network.ts';
import { reconcile } from '../src/lib/api/owned.ts';
import { bool, list, type Section, str } from '../src/lib/api/uci.ts';
import { formErrors } from '../src/lib/form/errors.ts';
import { type FakeRouter, fakeRouter, pppSession } from './fake-router.ts';
import { fw4Check } from './fw4-mirror.ts';
import { type Pages, ovpnServerOn, pages, type Phone, type Provider, serverOn } from './pages.ts';
import { applied, section, uciText } from './uci-fixture.ts';

const PORTS = ['lan1', 'lan2', 'lan3', 'lan4', 'lan5'] as const;
const KEY = `${'a'.repeat(42)}A=`;
const OTHER = `${'b'.repeat(42)}E=`;
const PHONE: Phone = { name: 'Phone', publicKey: OTHER };
const SAM = 'devctl_fuz1';
const MACS = ['aa:00:00:00:00:01', 'aa:00:00:00:00:02', 'aa:00:00:00:00:03'] as const;
const KINDS: readonly Kind[] = ['visitors', 'devices', 'cameras', 'work', 'custom'];
const INTERNETS: readonly Internet[] = ['full', 'no-upstream', 'none'];
const LAN_IPS = ['192.168.1.1', '10.0.0.1', '172.16.50.1'] as const;

/** Fast deterministic PRNG (mulberry32). */
class Rng {
  private s: number;
  constructor(seed: number) {
    this.s = seed >>> 0;
  }
  next(): number {
    this.s = (this.s + 0x6d2b79f5) >>> 0;
    let t = Math.imul(this.s ^ (this.s >>> 15), 1 | this.s);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  }
  int(max: number): number {
    return Math.floor(this.next() * max);
  }
  bool(p = 0.5): boolean {
    return this.next() < p;
  }
  pick<T>(items: readonly T[]): T {
    const item = items[this.int(items.length)];
    assert.ok(item !== undefined, 'cannot pick from empty list');
    return item;
  }
}

function flintWithUsb(): Record<string, Section[]> {
  return {
    network: [
      section('interface', 'loopback', { device: 'lo', proto: 'static', ipaddr: ['127.0.0.1/8'] }),
      section('device', 'cfg030f15', { name: 'br-lan', type: 'bridge', ports: [...PORTS] }),
      section('interface', 'lan', { device: 'br-lan', proto: 'static', ipaddr: ['192.168.1.1/24'], ip6assign: '60' }),
      section('interface', 'wan', { device: 'eth1', proto: 'dhcp' }),
      section('interface', 'wan6', { device: 'eth1', proto: 'dhcpv6' }),
      section('interface', 'wan_usb', { device: 'usb0', proto: 'dhcp' }),
    ],
    wireless: [
      section('wifi-device', 'radio0', { band: '2g', country: 'DE' }),
      section('wifi-device', 'radio1', { band: '5g', country: 'DE' }),
      ...['radio0', 'radio1'].map((device) =>
        section('wifi-iface', 'default_' + device, {
          device,
          mode: 'ap',
          network: ['lan'],
          ssid: 'Home',
          encryption: 'sae-mixed',
          key: 'home-password',
          dtim_period: '1',
        }),
      ),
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
    milkflint: [section('tailscale', 'tailscale', { enabled: '0' }), section('dnsfilter', 'dnsfilter', { enabled: '0' })],
    adguardhome: [section('adguardhome', 'config', { enabled: '0' })],
    dnsproxy: [section('dnsproxy', 'global', { enabled: '0' }), section('dnsproxy', 'servers')],
    mwan3: [section('globals', 'globals', { enabled: '0', mmx_mask: '0x3F00' })],
    ddns: [section('ddns', 'global', {})],
    sqm: [],
    openvpn: [],
    tailscale: [section('settings', 'settings', { port: '41641', fw_mode: 'nftables' })],
  };
}

const exportDir = process.env['FW4_FUZZ_STATES'];
const exportedHashes = new Set<string>();
let exportIndex = 0;
if (exportDir !== undefined) mkdirSync(exportDir, { recursive: true });

function maybeExportFw4(firewall: readonly Section[], label: string): void {
  if (exportDir === undefined) return;
  const text = uciText('firewall', firewall);
  const hash = createHash('sha256').update(text).digest('hex').slice(0, 12);
  if (exportedHashes.has(hash)) return;
  exportedHashes.add(hash);
  exportIndex += 1;
  const file = join(exportDir, `${String(exportIndex).padStart(4, '0')}.firewall`);
  writeFileSync(file, `# after ${label.replaceAll('\n', ' ')}\n${text}`);
}

interface Violation {
  kind: string;
  message: string;
}

/** Check every cross-package invariant and return any violations (empty = clean). */
async function checkInvariants(r: FakeRouter, after: string): Promise<Violation[]> {
  const violations: Violation[] = [];
  const { network = [], wireless = [], dhcp = [], firewall = [], milkflint = [], sqm = [], mwan3 = [], ddns = [] } = r.configs;
  const of = (sections: readonly Section[], type: string): Section[] => sections.filter((s) => s['.type'] === type);
  const interfaces = new Set(of(network, 'interface').map((s) => s['.name']));
  const zones = new Set(of(firewall, 'zone').map((s) => str(s, 'name') ?? ''));
  const bridges = of(network, 'device').filter((s) => str(s, 'type') === 'bridge');
  const dot1qDevices = new Set(
    of(network, 'device')
      .filter((s) => ['8021q', '8021ad'].includes(str(s, 'type') ?? ''))
      .map((s) => str(s, 'name') ?? ''),
  );
  const vlanDevices = new Set(of(network, 'bridge-vlan').map((s) => `${str(s, 'device') ?? ''}.${str(s, 'vlan') ?? ''}`));
  const devices = new Set([
    'lo',
    'eth1',
    'usb0',
    ...PORTS,
    ...bridges.map((s) => str(s, 'name') ?? ''),
    ...dot1qDevices,
    ...vlanDevices,
    ...interfaces,
    ...[...interfaces].map((i) => `@${i}`),
    ...of(network, 'interface')
      .filter((s) => str(s, 'proto') === 'pppoe')
      .map(pppSession),
  ]);
  const check = (cond: boolean, kind: string, what: string): void => {
    if (!cond) violations.push({ kind, message: `after ${after}: ${what}` });
  };

  for (const s of of(firewall, 'zone'))
    for (const n of list(s, 'network'))
      check(interfaces.has(n), 'dangling-zone-network', `zone ${str(s, 'name') ?? ''} has missing network ${n}`);
  for (const s of firewall.filter((x) => ['forwarding', 'rule', 'redirect', 'nat'].includes(x['.type'])))
    for (const end of ['src', 'dest']) {
      const zone = str(s, end);
      check(
        zone === undefined || zone === '*' || zones.has(zone),
        `dangling-fw-${s['.type']}`,
        `firewall.${s['.name']} (${s['.type']}) names missing zone ${zone ?? ''}`,
      );
    }
  for (const s of wireless.filter((s) => ['wifi-iface', 'wifi-vlan'].includes(s['.type'])))
    for (const n of list(s, 'network'))
      check(interfaces.has(n), 'dangling-wifi', `wifi ${s['.name']} names missing network ${n}`);
  const aps = new Set(of(wireless, 'wifi-iface').map((s) => s['.name']));
  const stations = of(wireless, 'wifi-station');
  for (const vlan of of(wireless, 'wifi-vlan')) {
    for (const ap of list(vlan, 'iface'))
      check(
        aps.has(ap) && stations.some((s) => str(s, 'vid') === str(vlan, 'vid') && list(s, 'iface').includes(ap)),
        'orphan-vlan',
        vlan['.name'],
      );
  }
  const passwords = await loadPasswords();
  for (const name of passwords.names) {
    const keys = passwordsOf(wireless, name);
    check(keys.length === stations.length && passwordChanges(wireless, name, keys).length === 0, 'ppsk-drift', name.ssid);
  }
  // Only the fuzzer's own forwards and routes have known, local /24 targets.
  for (const s of of(firewall, 'redirect')) {
    if (str(s, 'name')?.startsWith('Fwd') !== true || !bool(s, 'enabled', true)) continue;
    const ip = str(s, 'dest_ip') ?? '';
    check(inSubnet(ip, subnetBaseIp(r, str(s, 'dest') ?? '') ?? '', 24), 'forward-target', `${s['.name']} points to ${ip}`);
  }
  for (const route of routesOf(network)) {
    if (!route.enabled || route.gateway === undefined || route.vpn) continue;
    check(
      inSubnet(route.gateway, subnetBaseIp(r, route.interface ?? '') ?? '', 24),
      'route-gateway',
      `${route.section} via ${route.gateway}`,
    );
  }
  for (const s of of(dhcp, 'dhcp'))
    check(
      interfaces.has(str(s, 'interface') ?? ''),
      'dangling-dhcp',
      `dhcp.${s['.name']} names missing interface ${str(s, 'interface') ?? ''}`,
    );
  for (const s of of(network, 'interface')) {
    const dev = str(s, 'device');
    check(dev === undefined || devices.has(dev), 'dangling-iface-dev', `network.${s['.name']} uses missing device ${dev ?? ''}`);
  }
  for (const s of of(network, 'bridge-vlan')) {
    const br = bridges.find((b) => str(b, 'name') === str(s, 'device'));
    check(br !== undefined && str(br, 'vlan_filtering') === '1', 'vlan-no-filter', `bridge-vlan ${s['.name']} without filtering`);
  }
  if (of(network, 'bridge-vlan').length > 0) {
    const lanDev = str(
      network.find((s) => s['.name'] === 'lan'),
      'device',
    );
    check(vlanDevices.has(lanDev ?? ''), 'lan-not-on-vlan', `lan is on ${lanDev ?? ''} while bridge-vlans exist`);
  }
  for (const s of [...of(network, 'route'), ...of(network, 'route6')])
    check(
      interfaces.has(str(s, 'interface') ?? ''),
      'dangling-route',
      `network.${s['.name']} routes through missing interface ${str(s, 'interface') ?? ''}`,
    );
  for (const s of [...of(network, 'rule'), ...of(network, 'rule6')])
    check(
      str(s, 'in') === undefined || interfaces.has(str(s, 'in') ?? ''),
      'dangling-rule',
      `network.${s['.name']} matches missing interface ${str(s, 'in') ?? ''}`,
    );
  for (const s of of(sqm, 'queue'))
    check(
      devices.has(str(s, 'interface') ?? ''),
      'dangling-sqm',
      `sqm.${s['.name']} targets missing device ${str(s, 'interface') ?? ''}`,
    );
  for (const s of milkflint)
    for (const g of list(s, 'guests'))
      check(zones.has(g), 'dangling-milkflint-guest', `milkflint.${s['.name']} lists missing ${g}`);

  // mwan3 & ddns referential integrity
  const mwanIfaces = new Set(of(mwan3, 'interface').map((s) => s['.name']));
  const mwanOn =
    str(
      mwan3.find((s) => s['.name'] === 'globals'),
      'enabled',
    ) === '1';
  if (mwanOn) {
    for (const s of of(mwan3, 'interface'))
      check(interfaces.has(s['.name']), 'dangling-mwan-iface', `mwan3 interface ${s['.name']} missing in network`);
  }
  for (const s of of(ddns, 'service')) {
    if (str(s, 'enabled') !== '1') continue;
    if (str(s, 'ip_source') === 'network') {
      const ipNet = str(s, 'ip_network');
      check(
        ipNet !== undefined && interfaces.has(ipNet),
        'dangling-ddns-iface',
        `ddns.${s['.name']} reads missing interface ${ipNet ?? ''}`,
      );
    }
  }

  // Routing table & priority collision check
  const mwanCount = mwanIfaces.size;
  const seenPrio = new Map<string, string>();
  for (const s of [...of(network, 'rule'), ...of(network, 'rule6')]) {
    const prio = Number(str(s, 'priority'));
    const feature = s['.name'].startsWith('tailscale_') ? 'tailscale' : s['.name'].replace(/_(main|via|kill|out)6?$/, '');
    const key = `${s['.type']}:${prio}`;
    const prev = seenPrio.get(key);
    check(prev === undefined || prev === feature, 'prio-collision', `priority ${key} shared by ${prev ?? ''} and ${feature}`);
    seenPrio.set(key, feature);
    const table = str(s, 'lookup');
    if (table !== undefined && table !== 'main') {
      check(!wanTable(Number(table), mwanCount), 'table-collision', `rule ${s['.name']} hits mwan3 table ${table}`);
    }
  }

  // Duplicate section names
  for (const [config, sections] of Object.entries(r.configs)) {
    check(new Set(sections.map((s) => s['.name'])).size === sections.length, 'dup-section', `duplicate section in ${config}`);
  }

  // fw4-mirror warnings
  const warnings = fw4Warnings(fw4Check(firewall), 0, firewall);
  check(warnings.length === 0, 'fw4-warning', `Firewall page warnings: ${warnings.join('; ')}`);
  if (warnings.length === 0) maybeExportFw4(firewall, after);

  // Page idempotency / settled checks
  const d = await loadVlans();
  const vform = toForm(d);
  const l2 = l2Wanted(d.l2, vform.vlans, d.l2.extraBridges, d.present.network, d.present.milkflint);
  check(reconcile(l2.wanted, l2.owned, d.present).length === 0, 'vlan-l2-drift', 'Subnets & VLANs L2 drift');
  for (const f of vform.nets) {
    const net = d.nets.find((n) => n.id === f.id);
    if (net !== undefined) {
      const part = vnetWanted(f, net, vlanOf(vform.vlans, f.id)?.vid ?? '', d.ctx);
      check(
        reconcile(part.wanted, part.owned, d.present).length === 0 && part.deleted.length === 0,
        'vlan-net-drift',
        `Subnets & VLANs drift on ${f.id}`,
      );
    }
  }
  check(vpnDrift(await loadClient()).length === 0, 'vpn-drift', 'VPN client drift');
  check(remoteDrift(await loadServer()).length === 0, 'remote-drift', 'Remote access drift');
  check(tailscaleDrift(await loadTailscale()).length === 0, 'tailscale-drift', 'Tailscale drift');
  const dns = await loadDns();
  const redirects = firewall.filter((s) => INTERCEPT_SECTIONS.includes(s['.name']) && bool(s, 'enabled', true));
  const wanted = dns.form.intercept ? dns.interceptZones : [];
  check(
    redirects.length === wanted.length &&
      wanted.every((zone) =>
        redirects.some(
          (s) =>
            s['.name'] === interceptSection(zone) &&
            s['.type'] === 'redirect' &&
            str(s, 'src') === zone &&
            str(s, 'src_dport') === '53' &&
            str(s, 'target') === 'DNAT',
        ),
      ),
    'dns-intercept',
    'wrong zones or redirect targets',
  );
  check(readLimits(milkflint).size === of(milkflint, 'speed_limit').length, 'speed-limit', 'invalid or duplicate device limit');
  check(
    JSON.stringify(applied(r.configs, dnsChanges(dns.form, dns))) === JSON.stringify(r.configs),
    'dns-drift',
    'DNS save drift',
  );
  const fw = await loadFirewall();
  for (const person of parsePeople(fw.milkflint)) {
    const rules = personRules(fw.cfg, fw.sections, person);
    check(rules.byHand.length === 0 && !rules.guestDrift, 'devctl-drift', `Device control drift on ${person.id}`);
  }
  const mw = await loadMultiWan();
  if (mw?.mwan3.some((s) => s['.type'] === 'interface') === true) {
    check(multiWanChanges(readPlan(mw), mw).length === 0, 'mwan-drift', 'Multi-WAN drift');
  }
  const ddnsData = await loadDdns();
  for (const entry of ddnsData.entries) {
    check(
      ddnsSaveChanges(ddnsFormOf(entry, ddnsData.connections), entry, ddnsData.sections).length === 0,
      'ddns-drift',
      `DDNS drift on ${entry.section}`,
    );
  }
  return violations;
}

interface StepContext {
  r: FakeRouter;
  p: Pages;
  rng: Rng;
  step: number;
  customRules: string[];
  customNats: string[];
  customForwards: string[];
  customRoutes: string[];
  passthroughVids: string[];
  ddnsSections: string[];
  nextPort: number;
}

function subnetBaseIp(r: FakeRouter, id: string): string | undefined {
  const s = (r.configs['network'] ?? []).find((x) => x['.type'] === 'interface' && x['.name'] === id);
  const raw = str(s, 'ipaddr') ?? list(s, 'ipaddr')[0];
  if (raw === undefined) return undefined;
  return raw.split('/')[0];
}

async function runOneRandomAction(ctx: StepContext): Promise<string | undefined> {
  const { r, p, rng } = ctx;
  const vlans = await p.subnets();
  const activeNets = vlans.saved.nets.map((n) => n.id);
  const availPorts = vlans.d.l2.ports.map((x) => x.device);
  const vpn = await loadClient();
  const activeTunnels = vpn.tunnels.map((t) => t.name);
  const editableTunnels = vpn.tunnels.filter((t) => t.who !== 'none' || t.guests.length > 0);
  const usedVids = new Set(vlans.saved.vlans.map((v) => v.vid));

  const action = rng.int(28);
  switch (action) {
    case 0: {
      // Add VLAN / guest subnet
      const kind = rng.pick(KINDS);
      const canAdd = kind === 'visitors' ? vlans.d.freeGuestIds.length > 0 : vlans.d.freeIds.length > 0;
      if (!canAdd || activeNets.length >= 4) return undefined;
      let vid = String(10 + rng.int(80));
      while (usedVids.has(vid)) vid = String(10 + rng.int(300));
      const accessPort = availPorts.length > 1 && rng.bool(0.5) ? [rng.pick(availPorts.slice(1))] : [];
      const taggedPort =
        availPorts.length > 2 && rng.bool(0.4)
          ? availPorts.filter((x) => !accessPort.includes(x) && x !== availPorts[0]).slice(0, 1)
          : [];
      const id = await p.addSubnet(
        kind,
        vid,
        accessPort,
        {
          internet: rng.pick(INTERNETS),
          toLan: rng.bool(0.3),
          fromLan: rng.bool(0.6),
          router: rng.bool(0.2),
          ipv6: rng.bool(0.5),
          mdns: rng.bool(0.35),
          downMbit: rng.bool(0.25) ? '25' : '',
        },
        taggedPort,
      );
      return `addSubnet(${kind}, vid=${vid}) -> ${id}`;
    }
    case 1: {
      // Edit existing subnet
      if (activeNets.length === 0) return undefined;
      const id = rng.pick(activeNets);
      const others = activeNets.filter((x) => x !== id && rng.bool(0.4));
      await p.editSubnet(id, {
        internet: rng.pick(INTERNETS),
        toLan: rng.bool(0.35),
        fromLan: rng.bool(0.6),
        router: rng.bool(0.2),
        others,
        ipv6: rng.bool(0.5),
        mdns: rng.bool(0.35),
        downMbit: rng.bool(0.2) ? '15' : '',
      });
      return `editSubnet(${id}, others=[${others.join(',')}])`;
    }
    case 2: {
      // Remove existing subnet (avoid leaving 0 subnets if nothing else exists, still exercise often)
      if (activeNets.length === 0) return undefined;
      const id = rng.pick(activeNets);
      await p.removeSubnet(id);
      // Drop tracked sections that belong to the removed subnet if vnetRemoval removed them
      const fwNames = new Set((r.configs['firewall'] ?? []).map((s) => s['.name']));
      const netNames = new Set((r.configs['network'] ?? []).map((s) => s['.name']));
      ctx.customRules = ctx.customRules.filter((s) => fwNames.has(s));
      ctx.customForwards = ctx.customForwards.filter((s) => fwNames.has(s));
      ctx.customNats = ctx.customNats.filter((s) => fwNames.has(s));
      ctx.customRoutes = ctx.customRoutes.filter((s) => netNames.has(s));
      return `removeSubnet(${id})`;
    }
    case 3: {
      // Reassign a switch port role (keep lan1 on main so user isn't locked out of router)
      if (availPorts.length < 2 || activeNets.length === 0) return undefined;
      const port = rng.pick(availPorts.slice(1));
      const mode = rng.int(3);
      let view: PortView;
      if (mode === 0) {
        view = { mode: 'access', vlan: rng.bool(0.3) ? MAIN_KEY : netKey(rng.pick(activeNets)) };
      } else if (mode === 1) {
        const tagged = activeNets.filter(() => rng.bool(0.6)).map((id) => netKey(id));
        if (tagged.length === 0) tagged.push(netKey(rng.pick(activeNets)));
        view = { mode: 'trunk', native: rng.bool(0.7) ? MAIN_KEY : undefined, tagged };
      } else {
        view = { mode: 'off' };
      }
      await p.setPort(port, view);
      return `setPort(${port}, ${view.mode})`;
    }
    case 4: {
      // Add or remove a pass-through VLAN (local=false)
      if (ctx.passthroughVids.length > 0 && rng.bool(0.5)) {
        const vid = ctx.passthroughVids.pop();
        if (vid !== undefined && usedVids.has(vid)) {
          await p.removeVlan(vid);
          return `removeVlan(${vid})`;
        }
        return undefined;
      }
      if (availPorts.length < 3 || ctx.passthroughVids.length >= 2) return undefined;
      let vid = String(100 + rng.int(100));
      while (usedVids.has(vid)) vid = String(100 + rng.int(400));
      const port = rng.pick(availPorts.slice(1));
      await p.addPassthroughVlan(vid, `Transit${vid}`, { [port]: { tagged: true, pvid: false } });
      ctx.passthroughVids.push(vid);
      return `addPassthroughVlan(${vid} on ${port})`;
    }
    case 5: {
      // Multi-WAN: enable (backup / balance / custom with VLAN CIDR rule) or disable
      const cfg = await loadMultiWan();
      if (cfg === null) return undefined;
      const cur = readPlan(cfg);
      if (cur.enabled && rng.bool(0.35)) {
        await p.multiWan((prev) => ({ ...prev, enabled: false }));
        return 'multiWan(disable)';
      }
      const cands = mwanCandidates(cfg).filter((l) => l.family === 'ipv4');
      const primary = cands.find((l) => l.name === 'wan');
      const backups = cands.filter((l) => l.name !== 'wan');
      if (primary === undefined || backups.length === 0) return undefined;
      const backup = rng.pick(backups);
      const strategies = ['backup', 'balance', 'custom'] as const;
      const strategy = rng.pick(strategies);
      const invert = rng.bool(0.45);
      const first = invert ? newLine(backup.name, 'ipv4', backup.port) : newLine(primary.name, 'ipv4');
      const second = invert ? newLine(primary.name, 'ipv4') : newLine(backup.name, 'ipv4', backup.port);
      const links =
        strategy === 'custom' && rng.bool(0.5)
          ? [
              { ...first, tier: '2' },
              { ...second, tier: '1' },
            ]
          : [first, second];
      const rules: Plan['rules'] = [];
      if (strategy === 'custom' && activeNets.length > 0) {
        const netId = rng.pick(activeNets);
        const ip = subnetBaseIp(r, netId);
        if (ip !== undefined) {
          rules.push({
            family: 'ipv4',
            source: `${ip.replace(/\.\d+$/, '.0')}/24`,
            destination: '',
            proto: 'all',
            port: '',
            link: rng.bool(0.5) ? primary.name : backup.name,
            sticky: rng.bool(0.5),
            fallback: rng.bool(0.7),
          });
        }
      }
      const next: Plan = { enabled: true, strategy, links, rules };
      if (Object.keys(formErrors(multiWanSchema(cfg), next)).length > 0 || planError(next, cfg) !== undefined) return undefined;
      await p.multiWan(() => next);
      return `multiWan(${strategy}, ${links.map((l) => l.name).join('+')})`;
    }
    case 6: {
      // DDNS: add, edit or remove
      if (ctx.ddnsSections.length > 0 && rng.bool(0.4)) {
        const sec = ctx.ddnsSections.pop();
        if (sec !== undefined) {
          await p.removeDdns(sec);
          return `removeDdns(${sec})`;
        }
      }
      if (ctx.ddnsSections.length >= 3) return undefined;
      const ddns = await loadDdns();
      const useWeb = rng.bool(0.5);
      const v4Links = ddns.connections.links.filter((l) => l.family === 'ipv4').map((l) => l.name);
      const iface = v4Links.length > 0 ? rng.pick(v4Links) : 'wan';
      const sec = await p.addDdns({
        provider: 'duckdns',
        duckSubdomain: `fuzz${ctx.step}`,
        password: 'token',
        ipSource: useWeb ? 'web' : 'network',
        interfaceName: iface,
      });
      ctx.ddnsSections.push(sec);
      return `addDdns(${sec}, ${useWeb ? 'web' : `network:${iface}`})`;
    }
    case 7: {
      // Add WireGuard or OpenVPN client tunnel
      if (activeTunnels.length >= 4) return undefined;
      const guests: ExtraId[] = activeNets.filter((id) => !vpn.tunnels.some((t) => t.guests.includes(id)) && rng.bool(0.5));
      const usedMacs = new Set(vpn.tunnels.flatMap((t) => t.macs));
      const freeMac = MACS.find((m) => !usedMacs.has(m));
      const whoLanTaken = vpn.tunnels.some((t) => t.who === 'all' || t.who === 'except');
      const who: { who: 'only' | 'none'; macs: string[] } =
        freeMac !== undefined && !whoLanTaken && rng.bool(0.6) ? { who: 'only', macs: [freeMac] } : { who: 'none', macs: [] };
      if (who.who === 'none' && guests.length === 0) return undefined;
      if (rng.bool(0.6)) {
        const provider: Provider = {
          privateKey: KEY,
          address: `10.64.${10 + activeTunnels.length}.2/32`,
          publicKey: OTHER,
          endpoint: `vpn${ctx.step}.example.com`,
          dns: ['10.64.0.1'],
        };
        const name = await p.addTunnel(provider, { ...who, guests, killSwitch: rng.bool(0.7), useVpnDns: rng.bool(0.5) });
        return `addTunnel(${name}, who=${who.who}, guests=[${guests.join(',')}])`;
      }
      const name = await p.addOvpnTunnel(`ovpn${ctx.step}.example.com 1194 (UDP)`, {
        ...who,
        guests,
        killSwitch: rng.bool(0.7),
      });
      return `addOvpnTunnel(${name}, who=${who.who}, guests=[${guests.join(',')}])`;
    }
    case 8: {
      // Toggle or remove VPN tunnel, or update direct sites
      if (activeTunnels.length === 0) return undefined;
      if (rng.bool(0.3)) {
        const sites = rng.bool(0.5) ? ['direct.example.net', 'bank.example.net'] : [];
        await p.setDirectSites(sites);
        return `setDirectSites([${sites.join(',')}])`;
      }
      const t = rng.pick(vpn.tunnels);
      if (rng.bool(0.5)) {
        await p.tunnelOn(t.name, !t.enabled);
        return `tunnelOn(${t.name}, ${String(!t.enabled)})`;
      }
      await p.removeTunnel(t.name);
      return `removeTunnel(${t.name})`;
    }
    case 9: {
      // Remote access on/off, change allowed VLANs, or pick a configured DDNS hostname
      const srv = await loadServer();
      if (srv.form.enabled && rng.bool(0.35)) {
        r.apply(remoteRemoval(srv));
        return 'remoteAccess(remove)';
      }
      const allowed = activeNets.filter(() => rng.bool(0.6));
      const enabledDdns = (srv.ddns ?? []).filter((d) => d.enabled);
      const endpoint = enabledDdns.length > 0 && rng.bool(0.5) ? rng.pick(enabledDdns).hostname : srv.form.endpoint;
      await p.remoteAccess((f, d) => ({ ...serverOn(allowed, [PHONE], KEY)(f, d), endpoint }));
      return `remoteAccess([${allowed.join(',')}], ep=${endpoint === '' ? 'auto' : endpoint})`;
    }
    case 10: {
      // Tailscale on/off or update exit/shared VLANs
      const ts = await loadTailscale();
      if (ts.form.enabled && rng.bool(0.35)) {
        await p.tailscale((f) => ({ ...f, enabled: false }));
        return 'tailscale(off)';
      }
      const pickNets = activeNets.filter(() => rng.bool(0.5));
      const useExit = rng.bool(0.6);
      const exitRouter = useExit && (pickNets.length === 0 || rng.bool(0.5));
      await p.tailscale((f) => ({
        ...f,
        enabled: true,
        share: true,
        shareNets: ['lan', ...pickNets],
        reach: true,
        reachNets: ['lan', ...pickNets],
        useExit,
        offerExit: !useExit && rng.bool(0.5),
        exitNode: useExit ? '100.64.0.9' : '',
        exitName: useExit ? 'exit' : '',
        exitNets: useExit ? pickNets : [],
        exitRouter,
      }));
      return `tailscale(on, exit=${String(useExit)}, nets=[${pickNets.join(',')}])`;
    }
    case 11: {
      // DNS intercept toggle
      const dns = await loadDns();
      await p.dnsIntercept(!dns.form.intercept);
      return `dnsIntercept(${String(!dns.form.intercept)})`;
    }
    case 12: {
      // Device control person add/edit/remove
      const bedtime = PRESETS.find((x) => x.id === 'bedtime')?.window;
      const fw = await loadFirewall();
      const exists = parsePeople(fw.milkflint).some((x) => x.id === SAM);
      if (exists && rng.bool(0.4)) {
        await p.person(SAM, undefined);
        return 'person(remove)';
      }
      const form: PersonForm = {
        name: 'Sam',
        devices: [MACS[0]],
        windows: bedtime === undefined ? [] : [bedtime],
        always: rng.bool(0.3),
        safeSearch: false,
        filtering: 'everyone',
        lists: [],
        youtube: 'off',
        guest: rng.bool(0.5),
      };
      await p.person(SAM, form);
      return `person(save, always=${String(form.always)}, guest=${String(form.guest)})`;
    }
    case 13: {
      // Port forward to LAN or an active VLAN
      if (ctx.customForwards.length > 0 && rng.bool(0.4)) {
        const sec = ctx.customForwards.pop();
        if (sec !== undefined) {
          await p.deletePortForward(sec);
          return `deletePortForward(${sec})`;
        }
      }
      if (ctx.customForwards.length >= 3) return undefined;
      const targetNet = activeNets.length > 0 && rng.bool(0.6) ? rng.pick(activeNets) : 'lan';
      const base = subnetBaseIp(r, targetNet);
      if (base === undefined) return undefined;
      const ip = base.replace(/\.\d+$/, '.50');
      const port = String(ctx.nextPort++);
      const sec = await p.portForward(`Fwd${port}`, port, ip, { proto: rng.bool(0.5) ? 'tcp' : 'udp' });
      ctx.customForwards.push(sec);
      return `portForward(${port} -> ${ip} [${targetNet}])`;
    }
    case 14: {
      // Custom firewall rule: add, reorder, or delete
      if (ctx.customRules.length >= 2 && rng.bool(0.35)) {
        await p.moveRule(ctx.customRules[0] ?? '', ctx.customRules[ctx.customRules.length - 1] ?? '');
        return 'moveRule';
      }
      if (ctx.customRules.length > 0 && rng.bool(0.35)) {
        const sec = ctx.customRules.pop();
        if (sec !== undefined) {
          await p.deleteRule(sec);
          return `deleteRule(${sec})`;
        }
      }
      if (ctx.customRules.length >= 3) return undefined;
      const zoneChoices = ['lan', 'wan', ...activeNets];
      const src = rng.pick(zoneChoices);
      const dest = rng.pick(zoneChoices.filter((z) => z !== src));
      const port = String(1000 + rng.int(50000));
      const sec = await p.addRule({
        name: `R${ctx.step}`,
        src,
        dest,
        proto: ['tcp'],
        conds: { dest_port: { include: [port], exclude: [], excluding: false } },
        target: rng.bool(0.5) ? 'DROP' : 'ACCEPT',
      });
      ctx.customRules.push(sec);
      return `addRule(${src}->${dest}:${port})`;
    }
    case 15: {
      // Custom NAT rule on wan or a VLAN zone
      if (ctx.customNats.length > 0 && rng.bool(0.45)) {
        const sec = ctx.customNats.pop();
        if (sec !== undefined) {
          await p.deleteNat(sec);
          return `deleteNat(${sec})`;
        }
      }
      if (ctx.customNats.length >= 2) return undefined;
      const src = activeNets.length > 0 && rng.bool(0.4) ? rng.pick(activeNets) : 'wan';
      const sec = await p.addNat({ name: `Nat${ctx.step}`, target: 'MASQUERADE', src });
      ctx.customNats.push(sec);
      return `addNat(${src})`;
    }
    case 16: {
      // Static route on lan, wan or an active VLAN
      if (ctx.customRoutes.length > 0 && rng.bool(0.45)) {
        const sec = ctx.customRoutes.pop();
        if (sec !== undefined) {
          const present = routesOf(r.configs['network'] ?? []);
          if (present.some((x) => x.section === sec)) {
            await p.deleteStaticRoute(sec);
            return `deleteStaticRoute(${sec})`;
          }
        }
      }
      if (ctx.customRoutes.length >= 2) return undefined;
      const secondary = (r.configs['network'] ?? [])
        .filter((s) => s['.type'] === 'interface' && s['.name'].startsWith('mfwan_'))
        .map((s) => s['.name']);
      const iface = rng.pick(['lan', ...activeNets, ...secondary]);
      const base = subnetBaseIp(r, iface);
      const gw = base?.replace(/\.\d+$/, '.254') ?? '';
      const sec = await p.addStaticRoute('ipv4', {
        target: `10.${200 + (ctx.step % 50)}.0.0/24`,
        gateway: gw,
        interface: iface,
      });
      ctx.customRoutes.push(sec);
      return `addStaticRoute(iface=${iface}, gw=${gw})`;
    }
    case 17: {
      // Move LAN IP to another private subnet (when it doesn't overlap an active VLAN)
      const before = await loadLan();
      const taken = await loadTaken();
      const target = rng.pick(LAN_IPS);
      if (target === before.ipaddr) return undefined;
      const moved = { ...before, ipaddr: target };
      if (Object.keys(formErrors(lanSchema(before, taken), moved)).length > 0) return undefined;
      r.apply(lanChanges(moved, before));
      return `moveLan(${target})`;
    }
    case 18: {
      // Edit a primary or secondary WAN connection in the Internet tab (VLAN ID / DHCP / PPPoE / IPv6)
      const internet = await loadInternetData();
      const editable = internet.connections.filter((c) => c.form.port !== '' && c.form.proto !== 'usb');
      if (editable.length === 0) return undefined;
      const target = rng.pick(editable);
      const nextVlan = rng.bool(0.5) ? String(rng.pick([35, 40, 101])) : '';
      const nextProto = rng.bool(0.4) ? 'pppoe' : 'dhcp';
      await p.editInternet(target.iface, {
        proto: nextProto,
        ...(nextProto === 'pppoe' ? { username: `isp_${target.iface}`, password: 'pw' } : {}),
        vlan: nextVlan,
        ipv6: rng.bool(0.5),
      });
      return `editInternet(${target.iface}, proto=${nextProto}, vlan=${nextVlan === '' ? 'none' : nextVlan})`;
    }
    case 19: {
      // Smart Queue (SQM) toggle on WAN or VPN tunnel shaper toggle
      if (editableTunnels.length > 0 && rng.bool(0.45)) {
        const t = rng.pick(editableTunnels);
        const shaper = !t.shaper;
        await p.editTunnel(t.name, { shaper, ...(shaper ? { downMbit: '30', upMbit: '15' } : {}) });
        return `vpnShaper(${t.name}, ${String(shaper)})`;
      }
      await p.sqm((f) => ({
        ...f,
        enabled: !f.enabled,
        downloadMbit: f.downloadMbit === '0' ? '100' : f.downloadMbit,
        uploadMbit: f.uploadMbit === '0' ? '40' : f.uploadMbit,
        link: 'ethernet',
      }));
      return 'sqm(toggle)';
    }
    case 20: {
      // OpenVPN Remote Access (ovpn_in) UDP/TCP + device toggle alongside WireGuard / VLANs / Multi-WAN
      const allowed = activeNets.filter(() => rng.bool(0.5));
      const tcp = rng.bool(0.4);
      const devOn = rng.bool(0.75);
      await p.remoteAccess(
        ovpnServerOn(allowed, [{ section: 'ovpn_in_11223344', name: 'Laptop', enabled: devOn }], { tcp, port: '1194' }),
      );
      return `ovpnRemoteAccess(tcp=${String(tcp)}, dev=${String(devOn)}, nets=[${allowed.join(',')}])`;
    }
    case 21: {
      const guests = vlans.saved.nets.filter((n) => isGuestNetwork(n.id));
      if (vlans.d.freeGuestIds.length > 0 && (guests.length === 0 || rng.bool(0.3))) {
        const vid = String(300 + rng.int(100));
        if (usedVids.has(vid)) return undefined;
        return `guest(add ${await p.addSubnet('visitors', vid)})`;
      }
      if (guests.length === 0) return undefined;
      const { id, wifi } = rng.pick(guests);
      await p.editSubnet(id, {
        wifi: { ...wifi, enabled: !wifi.enabled, isolate: rng.bool(), creds: { ...wifi.creds, ssid: `Visitor-${ctx.step}` } },
      });
      return `guest(${id}, on=${String(!wifi.enabled)})`;
    }
    case 22: {
      const data = await loadPasswords();
      const [name] = data.names;
      if (!name || data.subnets.length === 0) return undefined;
      const passwords = passwordsOf(data.wireless, name);
      const net = rng.pick(data.subnets).id;
      if (passwords.length === 0 || (passwords.length < 4 && rng.bool()))
        passwords.push({ section: '', net, key: `wifi-pass-${ctx.step}` });
      else if (rng.bool()) passwords.splice(rng.int(passwords.length), 1);
      else rng.pick(passwords).net = net;
      passwordsSchema(data, name).parse({ passwords });
      r.apply(passwordChanges(data.wireless, name, passwords));
      assert.deepEqual(
        passwordsOf(r.configs['wireless'] ?? [], name).map((p) => [p.net, p.key]),
        passwords.map((p) => [p.net, p.key]),
      );
      return `passwords(${passwords.map((p) => p.net).join(',')})`;
    }
    case 23: {
      const mac = rng.pick(MACS);
      const down = rng.pick(['', '1.5', '15']),
        up = rng.pick(['', '3']);
      const limits = () => readLimits(r.configs['milkflint'] ?? []).get(mac);
      r.apply(limitChanges(mac, limits(), down, up));
      assert.equal(limits()?.down ?? 0, Number(down) * 1000);
      assert.equal(limits()?.up ?? 0, Number(up) * 1000);
      return `limit(${mac},${down}/${up})`;
    }
    case 24: {
      const data = await loadPriorities();
      const automatic = !data.form.automatic;
      r.apply(priorityChanges({ ...data.form, automatic }, data));
      assert.equal((await loadPriorities()).form.automatic, automatic);
      return `priorities(${String(automatic)})`;
    }
    case 25: {
      if (activeNets.length === 0) return undefined;
      const net = rng.pick(vlans.saved.nets);
      const ipaddr = freeAddress(100 + rng.int(99), rangesBesides(vlans.d, vlans.saved.nets, net.id));
      await p.editSubnet(net.id, withAddress(net, { ipaddr }));
      return `moveSubnet(${net.id},${ipaddr})`;
    }
    case 26: {
      const front = rng.pick(['adguard', 'filter', 'off']);
      await enableFilter(false);
      await enableAdGuard(front === 'adguard');
      if (front === 'filter') await enableFilter(true);
      const d = await loadDns();
      r.apply(dnsChanges({ ...d.form, mode: rng.bool() ? 'encrypted' : 'auto', intercept: rng.bool() }, d));
      const wg = editableTunnels.filter((t) => t.kind === 'wireguard');
      if (wg.length > 0) {
        const t = rng.pick(wg);
        await p.editTunnel(t.name, { useVpnDns: !t.useVpnDns });
      }
      return `dns(${front})`;
    }
    case 27: {
      // Exercise page loaders against the temporary AP configuration. The
      // actual mode switch and the VLAN refusal are tested in QEMU.
      if (activeNets.some((id) => !isGuestNetwork(id) || Object.keys(vlanOf(vlans.saved.vlans, id)?.members ?? {}).length > 0))
        return undefined;
      const saved = r.configs;
      const request = toRequest(initialForm(null, rng.bool()));
      r.apply([
        bridgeOffloadChange('cfg01e63d', request.bridge_offload),
        { op: 'set', config: 'network', section: 'lan', values: { proto: 'dhcp' } },
        { op: 'unset', config: 'network', section: 'lan', options: ['ipaddr'] },
        ...['wan', 'wan6'].map((section) => ({
          op: 'set' as const,
          config: 'network',
          section,
          values: { proto: 'none', auto: '0' },
        })),
        { op: 'set', config: 'dhcp', section: 'lan', values: { ignore: '1', ra: 'disabled', dhcpv6: 'disabled' } },
      ]);
      const [lan] = await Promise.all([
        loadLan(),
        loadVlans(),
        loadInternetData(),
        loadClient(),
        loadServer(),
        loadDns(),
        loadFirewall(),
        loadMultiWan(),
        loadTailscale(),
      ]);
      assert.equal(lan.automatic, true);
      assert.equal(lan.dhcp, false);
      r.configs = saved;
      return `ap(bridge=${String(request.bridge_offload)}) -> router`;
    }
    default:
      return undefined;
  }
}

let router: FakeRouter | undefined;
afterEach(() => {
  router?.restore();
  router = undefined;
});

test('seeded stateful fuzzer across VLANs, Firewall, Multi-WAN, DDNS, VPN, Remote access and Tailscale', async () => {
  const singleSeed = process.env['FUZZ_SEED'];
  const seedCount = singleSeed !== undefined ? 1 : Number(process.env['FUZZ_SEEDS'] ?? '25');
  const stepCount = Number(process.env['FUZZ_STEPS'] ?? '35');
  const startSeed = singleSeed !== undefined ? Number(singleSeed) : 1;
  const ignoreKinds = new Set(
    (process.env['FUZZ_IGNORE_KINDS'] ?? '')
      .split(',')
      .map((k) => k.trim())
      .filter((k) => k !== ''),
  );

  const failures: string[] = [];
  for (let s = 0; s < seedCount; s++) {
    const seed = startSeed + s;
    const rng = new Rng(seed);
    router = fakeRouter(flintWithUsb(), (name, params) => {
      if (name !== 'milkflint.adguardhome.enable' && name !== 'milkflint.dnsfilter.enable') return undefined;
      const guard = name === 'milkflint.adguardhome.enable';
      router?.apply([
        {
          op: 'set',
          config: guard ? 'adguardhome' : 'milkflint',
          section: guard ? 'config' : 'dnsfilter',
          values: { enabled: params['on'] === true ? '1' : '0' },
        },
      ]);
      return [0, { ok: true }];
    });
    const dns = await loadDns();
    router.apply(dnsChanges(dns.form, dns));
    const p = pages(router.apply);

    const ctx: StepContext = {
      r: router,
      p,
      rng,
      step: 0,
      customRules: [],
      customNats: [],
      customForwards: [],
      customRoutes: [],
      passthroughVids: [],
      ddnsSections: [],
      nextPort: 20000,
    };

    const trace: string[] = [];
    for (let step = 1; step <= stepCount; step++) {
      ctx.step = step;
      let label: string | undefined;
      try {
        label = await runOneRandomAction(ctx);
      } catch (err) {
        failures.push(
          `seed=${seed} step=${step} THREW: ${err instanceof Error ? err.message : String(err)}\n  trace: ${trace.join(' -> ')}`,
        );
        break;
      }
      if (label === undefined) continue;
      trace.push(label);
      const violations = (await checkInvariants(router, `seed=${seed} step=${step} (${label})`)).filter(
        (v) => !ignoreKinds.has(v.kind),
      );
      if (violations.length > 0) {
        const first = violations[0];
        assert.ok(first !== undefined);
        failures.push(`seed=${seed} step=${step} [${first.kind}] ${first.message}\n  trace: ${trace.join(' -> ')}`);
        break;
      }
    }
    router.restore();
    router = undefined;
  }

  assert.equal(failures.length, 0, `${failures.length}/${seedCount} seeds failed:\n${failures.slice(0, 10).join('\n\n')}`);
});
