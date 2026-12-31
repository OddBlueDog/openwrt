// Several pages on one router: Subnets & VLANs, Send through a VPN, Remote
// access, Tailscale, DNS and Device control each save with their own loader and model
// onto one config (a pretend Flint 2, tests/fake-router.ts), the way a
// household sets a router up over an evening. After every save three things
// hold: the config is sound (nothing names a zone, network or device that
// isn't there); the Firewall page has no warning to show, from what fw4
// would say of it (tests/fw4-mirror.ts); and every page is settled (loading
// it again finds nothing of its own to put back, so no page undoes or
// disturbs another's). Then the sequences people do: a subnet given to a
// tunnel and removed, its name taken again; the DNS intercept on while
// subnets come and go; the main network moved to another address; several
// tunnels, WireGuard and OpenVPN, turned off and on; and everything removed
// again, which leaves the router as it started.
//
// With FW4_STATES=<dir>, each firewall config checked is also written there
// (<n>.firewall, as uci export writes it), for a router test to put
// through the real fw4.
import assert from 'node:assert/strict';
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, test } from 'node:test';
import { loadDdns } from '../src/features/ddns/api.ts';
import { formOf as ddnsFormOf, toSaveChanges as ddnsSaveChanges } from '../src/features/ddns/model.ts';
import { parsePeople, type PersonForm, personRules, PRESETS } from '../src/features/device-control/model.ts';
import { NO_CHOICE } from '../src/features/dnsfilter/choice.ts';
import { loadHousehold } from '../src/features/dnsfilter/api.ts';
import { networkChanges } from '../src/features/dnsfilter/who.ts';
import { loadDns } from '../src/features/dns/api.ts';
import { INTERCEPT_SECTIONS } from '../src/features/dns/intercept.ts';
import { toChanges as dnsChanges } from '../src/features/dns/model.ts';
import { loadFirewall, zoneForIp } from '../src/features/firewall/api.ts';
import { natFormOf } from '../src/features/firewall/nat-form.ts';
import { zoneForm } from '../src/features/firewall/zone-form.ts';
import { fw4Warnings } from '../src/features/firewall/model.ts';
import { loadLan, loadTaken } from '../src/features/lan/api.ts';
import { lanSchema, toChanges as lanChanges } from '../src/features/lan/model.ts';
import { loadConfig as loadMultiWan } from '../src/features/multi-wan/api.ts';
import { changes as multiWanChanges, newLine, type Plan, readPlan } from '../src/features/multi-wan/model.ts';
import { wanTable } from '../src/features/multi-wan/sections.ts';
import { EXTRA_IDS } from '../src/features/networks.ts';
import { loadServer } from '../src/features/remote-access/api.ts';
import {
  drift as remoteDrift,
  endpointChoices,
  endpointHost,
  endpointNotices,
  removal as remoteRemoval,
} from '../src/features/remote-access/model.ts';
import { loadSqm } from '../src/features/sqm/api.ts';
import { loadTailscale } from '../src/features/tailscale/api.ts';
import { drift as tailscaleDrift } from '../src/features/tailscale/build.ts';
import type { TailscaleForm } from '../src/features/tailscale/model.ts';
import { loadVlans } from '../src/features/vlans/api.ts';
import { l2Wanted, vlanOf } from '../src/features/vlans/bridge.ts';
import { toForm } from '../src/features/vlans/model.ts';
import { vnetWanted, withAddress } from '../src/features/vlans/vnet.ts';
import { loadClient } from '../src/features/vpn-client/api.ts';
import { type ClientData, type TunnelForm, drift as vpnDrift } from '../src/features/vpn-client/model.ts';
import { type Profile, saveAsChanges, saveWithProfile, withProfile } from '../src/features/vpn-client/profiles.ts';
import { reconcile } from '../src/lib/api/owned.ts';
import { newAwg } from '../src/lib/api/amneziawg.ts';
import { list, type Section, str } from '../src/lib/api/uci.ts';
import { formErrors } from '../src/lib/form/errors.ts';
import { type FakeRouter, fakeRouter, pppSession } from './fake-router.ts';
import { fw4Check } from './fw4-mirror.ts';
import { ovpnServerOn, pages, type Phone, type Provider, serverOn } from './pages.ts';
import { applied, section, uciText } from './uci-fixture.ts';

const KEY = `${'a'.repeat(42)}A=`;
const OTHER = `${'b'.repeat(42)}E=`;
const PORTS = ['lan1', 'lan2', 'lan3', 'lan4', 'lan5'];
const SAM = 'devctl_s4m0';
const IPAD = 'aa:00:00:00:00:01';
const PROVIDER: Provider = {
  privateKey: KEY,
  address: '10.64.12.7/32',
  publicKey: OTHER,
  endpoint: 'vpn.example.com',
  dns: ['10.64.0.1'],
};
const PHONE: Phone = { name: 'Phone', publicKey: OTHER };

/** A Flint 2 as MilkFlint ships it: one network on five ports, Wi-Fi on both bands, the firewall dropping what isn't let through. */
function flint(): Record<string, Section[]> {
  return {
    network: [
      section('interface', 'loopback', { device: 'lo', proto: 'static', ipaddr: ['127.0.0.1/8'] }),
      section('device', 'cfg030f15', { name: 'br-lan', type: 'bridge', ports: [...PORTS] }),
      section('interface', 'lan', { device: 'br-lan', proto: 'static', ipaddr: ['192.168.1.1/24'], ip6assign: '60' }),
      section('interface', 'wan', { device: 'eth1', proto: 'dhcp' }),
      section('interface', 'wan6', { device: 'eth1', proto: 'dhcpv6' }),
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
    sqm: [],
    // the image has OpenVPN: its config, with no instance yet
    openvpn: [],
    // and Tailscale, off
    tailscale: [section('settings', 'settings', { port: '41641', fw_mode: 'nftables' })],
  };
}

let router: FakeRouter | undefined;
afterEach(() => {
  router?.restore();
  router = undefined;
});
/** The router as shipped, the DNS page's own settings written once (as its first save, or the image's defaults, leaves them). */
async function start(reply?: Parameters<typeof fakeRouter>[1]): Promise<FakeRouter> {
  router = fakeRouter(flint(), reply);
  const dns = await loadDns();
  router.apply(dnsChanges(dns.form, dns));
  return router;
}

test('DNS, NAT and forwarding use the active zones after an internet zone is renamed', async () => {
  router = fakeRouter({
    ...flint(),
    firewall: [
      section('zone', 'stale', { name: 'wan', network: ['wan', 'lan'], enabled: 'no' }),
      section('zone', 'main', { name: 'lan', network: ['lan'] }),
      section('zone', 'current', { name: 'outside', network: ['wan', 'wan6'], masq: 'on' }),
      section('zone', 'ipv6', { name: 'uplink6', network: ['dsl'], masq6: 'yes' }),
      section('zone', 'rooms', { name: 'net1', network: ['net1'] }),
    ],
  });
  const data = await loadFirewall();
  assert.equal((await loadDns()).wanZone, 'outside');
  assert.deepEqual((await loadHousehold()).networks, ['lan', 'net1']);
  assert.deepEqual(zoneForm(undefined, data).to, ['outside']);
  assert.equal(natFormOf(undefined, data.cfg).src, 'outside');
  data.networks = [{ name: 'lan', up: true, device: 'br-lan', ipv4: { address: '192.168.1.1', prefix: 24 } }];
  assert.equal(zoneForIp(data, '192.168.1.44'), 'lan');
});

// ---- what must hold after every save ----

/** Nothing in the config names a zone, network or device that isn't there. */
function sound(r: FakeRouter, after: string): void {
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
    ...PORTS,
    ...bridges.map((s) => str(s, 'name') ?? ''),
    ...dot1qDevices,
    ...vlanDevices,
    // a tunnel's device has its interface's name, and `@<iface>` aliases follow it
    ...interfaces,
    ...[...interfaces].map((i) => `@${i}`),
  ]);
  const ok = (cond: boolean, what: string): void => {
    assert.ok(cond, `after ${after}: ${what}`);
  };

  for (const s of of(firewall, 'zone'))
    for (const n of list(s, 'network')) ok(interfaces.has(n), `zone ${str(s, 'name') ?? ''} has network ${n}, which isn't there`);
  for (const s of firewall.filter((x) => ['forwarding', 'rule', 'redirect', 'nat'].includes(x['.type'])))
    for (const end of ['src', 'dest']) {
      const zone = str(s, end);
      ok(
        zone === undefined || zone === '*' || zones.has(zone),
        `firewall.${s['.name']} names zone ${zone ?? ''}, which isn't there`,
      );
    }
  for (const s of of(firewall, 'redirect'))
    for (const rz of list(s, 'reflection_zone'))
      ok(zones.has(rz), `firewall.${s['.name']} reflection_zone names zone ${rz}, which isn't there`);
  for (const s of of(firewall, 'forwarding'))
    ok(str(s, 'src') !== undefined && str(s, 'dest') !== undefined, `firewall.${s['.name']} is a forwarding with an end missing`);
  for (const s of of(wireless, 'wifi-iface'))
    for (const n of list(s, 'network')) ok(interfaces.has(n), `access point ${s['.name']} is on network ${n}, which isn't there`);
  for (const s of of(dhcp, 'dhcp'))
    ok(
      interfaces.has(str(s, 'interface') ?? ''),
      `the DHCP pool ${s['.name']} is for ${str(s, 'interface') ?? ''}, which isn't there`,
    );
  for (const s of of(network, 'interface')) {
    const device = str(s, 'device');
    ok(device === undefined || devices.has(device), `network.${s['.name']} is on ${device ?? ''}, which nothing makes`);
  }
  for (const s of bridges)
    for (const port of list(s, 'ports'))
      ok(devices.has(port), `bridge ${str(s, 'name') ?? ''} has port ${port}, which nothing makes`);
  for (const s of of(network, 'bridge-vlan')) {
    const bridge = bridges.find((b) => str(b, 'name') === str(s, 'device'));
    ok(
      bridge !== undefined && str(bridge, 'vlan_filtering') === '1',
      `VLAN ${s['.name']} is on a bridge that doesn't filter VLANs`,
    );
  }
  // with VLANs on its bridge, the main network is on one of them (on the bridge itself nothing would reach it)
  const lanDevice = str(
    network.find((s) => s['.name'] === 'lan'),
    'device',
  );
  if (of(network, 'bridge-vlan').length > 0)
    ok(vlanDevices.has(lanDevice ?? ''), `the main network is on ${lanDevice ?? ''} while its bridge has VLANs`);
  for (const s of [...of(network, 'route'), ...of(network, 'route6')])
    ok(
      interfaces.has(str(s, 'interface') ?? ''),
      `network.${s['.name']} routes through ${str(s, 'interface') ?? ''}, which isn't there`,
    );
  for (const s of [...of(network, 'rule'), ...of(network, 'rule6')]) {
    ok(
      str(s, 'in') === undefined || interfaces.has(str(s, 'in') ?? ''),
      `the routing rule ${s['.name']} is for ${str(s, 'in') ?? ''}, which isn't there`,
    );
    ok(
      str(s, 'out') === undefined || interfaces.has(str(s, 'out') ?? ''),
      `the routing rule ${s['.name']} outputs on ${str(s, 'out') ?? ''}, which isn't there`,
    );
  }
  for (const s of of(sqm, 'queue'))
    ok(devices.has(str(s, 'interface') ?? ''), `the queue ${s['.name']} is on ${str(s, 'interface') ?? ''}, which nothing makes`);
  for (const s of milkflint)
    for (const g of list(s, 'guests')) ok(zones.has(g), `milkflint.${s['.name']} lists ${g}, which isn't there`);
  for (const s of milkflint.filter((x) => ['vlan_network', 'guest_network'].includes(x['.type'])))
    ok(interfaces.has(s['.name']), `the label of ${s['.name']} is left without its network`);
  // mwan3 referential integrity: every tracked interface, member, policy and rule points to something present
  const mwanIfaces = new Set(of(mwan3, 'interface').map((s) => s['.name']));
  const mwanMembers = new Set(of(mwan3, 'member').map((s) => s['.name']));
  const mwanPolicies = new Set(of(mwan3, 'policy').map((s) => s['.name']));
  const mwanOn =
    str(
      mwan3.find((s) => s['.name'] === 'globals'),
      'enabled',
    ) === '1';
  if (mwanOn) {
    for (const s of of(mwan3, 'interface'))
      ok(interfaces.has(s['.name']), `mwan3 interface ${s['.name']} names a network interface that isn't there`);
  }
  for (const s of of(mwan3, 'member'))
    ok(
      mwanIfaces.has(str(s, 'interface') ?? ''),
      `mwan3 member ${s['.name']} names missing interface ${str(s, 'interface') ?? ''}`,
    );
  for (const s of of(mwan3, 'policy'))
    for (const m of list(s, 'use_member')) ok(mwanMembers.has(m), `mwan3 policy ${s['.name']} uses missing member ${m}`);
  for (const s of of(mwan3, 'rule')) {
    const pol = str(s, 'use_policy');
    ok(
      pol === undefined || ['default', 'unreachable', 'blackhole'].includes(pol) || mwanPolicies.has(pol),
      `mwan3 rule ${s['.name']} uses missing policy ${pol ?? ''}`,
    );
  }
  // ddns referential integrity: enabled network-sourced entries reference a present interface
  for (const s of of(ddns, 'service')) {
    if (str(s, 'enabled') !== '1') continue;
    if (str(s, 'ip_source') === 'network') {
      const ipNet = str(s, 'ip_network');
      ok(ipNet !== undefined && interfaces.has(ipNet), `ddns.${s['.name']} reads address of missing interface ${ipNet ?? ''}`);
    }
  }
  // routing table & priority non-collision with mwan3
  const mwanCount = mwanIfaces.size;
  for (const s of [...of(network, 'rule'), ...of(network, 'rule6')]) {
    const table = str(s, 'lookup');
    if (table !== undefined && table !== 'main') {
      ok(!wanTable(Number(table), mwanCount), `routing rule ${s['.name']} collides with mwan3 table ${table}`);
    }
  }
  // a section's name once in its config
  for (const [config, sections] of Object.entries(r.configs))
    ok(new Set(sections.map((s) => s['.name'])).size === sections.length, `${config} has two sections of one name`);
}

/** Every page, loaded again, has nothing of its own to put back. */
async function settled(r: FakeRouter, after: string): Promise<void> {
  const d = await loadVlans();
  const form = toForm(d);
  const l2 = l2Wanted(d.l2, form.vlans, d.l2.extraBridges, d.present.network, d.present.milkflint);
  assert.deepEqual(
    reconcile(l2.wanted, l2.owned, d.present),
    [],
    `after ${after}: Subnets & VLANs would rewrite the switch side`,
  );
  for (const f of form.nets) {
    const net = d.nets.find((n) => n.id === f.id);
    assert.ok(net !== undefined);
    const part = vnetWanted(f, net, vlanOf(form.vlans, f.id)?.vid ?? '', d.ctx);
    assert.deepEqual(
      [reconcile(part.wanted, part.owned, d.present), part.deleted],
      [[], []],
      `after ${after}: Subnets & VLANs would rewrite ${f.label}`,
    );
  }
  assert.deepEqual(vpnDrift(await loadClient()), [], `after ${after}: Send through a VPN would put parts back`);
  assert.deepEqual(remoteDrift(await loadServer()), [], `after ${after}: Remote access would put parts back`);
  assert.deepEqual(tailscaleDrift(await loadTailscale()), [], `after ${after}: Tailscale would put parts back`);
  const dns = await loadDns();
  assert.deepEqual(
    applied(r.configs, dnsChanges(dns.form, dns)),
    r.configs,
    `after ${after}: a DNS save with nothing changed would change something`,
  );
  const fw = await loadFirewall();
  for (const person of parsePeople(fw.milkflint)) {
    const rules = personRules(fw.cfg, fw.sections, person);
    assert.deepEqual(
      [rules.byHand, rules.guestDrift],
      [[], false],
      `after ${after}: Device control no longer knows ${person.name ?? person.id}'s rules as its own`,
    );
  }
  const mw = await loadMultiWan();
  if (mw?.mwan3.some((s) => s['.type'] === 'interface') === true) {
    const plan = readPlan(mw);
    assert.deepEqual(multiWanChanges(plan, mw), [], `after ${after}: Multi-WAN would rewrite its sections`);
  }
  const ddns = await loadDdns();
  for (const entry of ddns.entries) {
    assert.deepEqual(
      ddnsSaveChanges(ddnsFormOf(entry, ddns.connections), entry, ddns.sections),
      [],
      `after ${after}: Dynamic DNS would rewrite ${entry.section}`,
    );
  }
}

/** The Firewall page's warnings, from what fw4 would say of the firewall config: none. */
function quiet(r: FakeRouter, after: string): void {
  const firewall = r.configs['firewall'] ?? [];
  assert.deepEqual(fw4Warnings(fw4Check(firewall), 0, firewall), [], `after ${after}: the Firewall page would warn`);
}

const statesDir = process.env['FW4_STATES'];
if (statesDir !== undefined) mkdirSync(statesDir, { recursive: true });
let states = 0;

async function check(r: FakeRouter, after: string): Promise<void> {
  if (statesDir !== undefined) {
    states += 1;
    const file = join(statesDir, `${String(states).padStart(3, '0')}.firewall`);
    writeFileSync(file, `# after ${after.replaceAll('\n', ' ')}\n${uciText('firewall', r.configs['firewall'] ?? [])}`);
  }
  sound(r, after);
  quiet(r, after);
  await settled(r, after);
}

const bedtime = PRESETS.find((p) => p.id === 'bedtime')?.window;
const sam = (guest: boolean): PersonForm => ({
  name: 'Sam',
  devices: [IPAD],
  windows: bedtime === undefined ? [] : [bedtime],
  always: false,
  safeSearch: false,
  filtering: 'everyone',
  lists: [],
  youtube: 'off',
  guest,
});

/** Tailscale on, with home and `networks` in the tailnet, both ways, and out through its exit node. */
const everythingOn =
  (networks: string[]) =>
  (f: TailscaleForm): TailscaleForm => ({
    ...f,
    enabled: true,
    share: true,
    shareNets: ['lan', ...networks],
    serveDns: true,
    admin: true,
    reach: true,
    reachNets: ['lan', ...networks],
    names: true,
    offerExit: false,
    useExit: true,
    exitNode: '100.64.0.9',
    exitName: 'server',
    exitNets: networks,
    exitRouter: true,
  });

const names = (sections: readonly Section[] | undefined): string[] => (sections ?? []).map((s) => s['.name']);
const intercepts = (r: FakeRouter): string[] => names(r.configs['firewall']).filter((n) => INTERCEPT_SECTIONS.includes(n));

// ---- the evenings ----

test('a router as shipped is sound, and every page loads it with nothing to do', async () => {
  await check(await start(), 'nothing');
});

test('a household sets everything up, page by page: each save leaves the config sound and the other pages settled', async () => {
  const r = await start();
  const p = pages(r.apply);
  const cameras = await p.addSubnet('cameras', '30', ['lan3']);
  await check(r, 'a cameras subnet on LAN 3');
  assert.equal(
    str(
      r.configs['network']?.find((s) => s['.name'] === 'lan'),
      'device',
    ),
    'br-lan.1',
  );
  const iot = await p.addSubnet('devices', '20');
  await check(r, 'a smart home subnet on Wi-Fi alone');
  const guest = await p.addSubnet('visitors', '9');
  await check(r, 'a guest network');
  assert.deepEqual([cameras, iot, guest], ['net1', 'net2', 'guest']);

  await p.dnsIntercept(true);
  await check(r, 'the DNS intercept turned on');
  assert.equal(intercepts(r).length, 4, 'the home network and each subnet');

  const tunnel = await p.addTunnel(PROVIDER, { who: 'all', guests: [guest] });
  await check(r, 'a tunnel for everyone at home and the guests');

  await p.remoteAccess(serverOn([cameras], [PHONE], KEY));
  await check(r, 'Remote access on, reaching home and the cameras');
  assert.equal(intercepts(r).length, 5, 'Remote access’s zone is caught too');

  await p.person(SAM, sam(true));
  await check(r, 'bedtime for Sam, Guest Wi-Fi too');

  // a subnet added now gets what the pages before it set up for every network: the intercept's redirect
  const work = await p.addSubnet('work', '40', ['lan4']);
  await check(r, 'a work subnet on LAN 4, added last');
  assert.equal(work, 'net3');
  assert.equal(intercepts(r).length, 6);

  // and each page still shows what was saved on it
  const vpn = await loadClient();
  assert.deepEqual(
    vpn.tunnels.map((t) => [t.name, t.who, t.guests]),
    [[tunnel, 'all', [guest]]],
  );
  assert.deepEqual((await loadServer()).form.networks, [cameras]);
  assert.equal((await loadDns()).form.intercept, true);
  // the subnets too: what each may reach is as its kind set it, whatever the other pages added around it
  const reach = (await p.subnets()).saved.nets.map((n) => [n.id, n.internet, n.toLan, n.fromLan, n.router]);
  assert.deepEqual(reach, [
    [guest, 'full', false, false, false],
    [cameras, 'none', false, true, false],
    [iot, 'full', false, true, false],
    [work, 'full', false, false, false],
  ]);
});

test('a tunnel’s Smart Queue goes off and on with it, and stays off once it’s turned off by hand', async () => {
  // the driver is in the image
  const wgStatus = { amneziawg: true, installed: true, now: 0, interfaces: [], nftset: true, tunnels: {} };
  const r = await start((method) => (method === 'milkflint.vpn.status' ? [0, wgStatus] : undefined));
  const p = pages(r.apply);
  const set = (config: string, name: string, option: string, value: string): void => {
    const s = r.configs[config]?.find((x) => x['.name'] === name);
    assert.ok(s !== undefined, `${config}.${name}`);
    s[option] = value;
  };
  const queue = (t: string): string | undefined =>
    str(
      r.configs['sqm']?.find((s) => s['.name'] === t),
      'enabled',
    );
  const shaped = { shaper: true, downMbit: '100', upMbit: '20' };
  const wg = await p.addTunnel(PROVIDER, { who: 'only', macs: ['02:00:00:00:00:50'], ...shaped });
  const ovpn = await p.addOvpnTunnel('vpn.example.net', { who: 'only', macs: ['02:00:00:00:00:51'], ...shaped });
  const awg = await p.addTunnel(
    { ...PROVIDER, address: '10.64.12.8/32' },
    { who: 'only', macs: ['02:00:00:00:00:52'], awg: newAwg(), ...shaped },
  );
  assert.equal(
    str(
      r.configs['network']?.find((s) => s['.name'] === awg),
      'proto',
    ),
    'amneziawg',
  );
  for (const t of [wg, ovpn, awg]) {
    assert.equal(queue(t), '1');
    await p.tunnelOn(t, false);
    await check(r, `${t} turned off`);
    assert.equal(queue(t), '0');
    await p.tunnelOn(t, true);
    await check(r, `${t} turned on again`);
    assert.equal(queue(t), '1');

    // the tunnel turned off in LuCI, its queue left on
    const off = (): void => {
      if (t === ovpn) set('openvpn', t, 'enabled', '0');
      else set('network', t, 'disabled', '1');
    };
    off();
    await p.tunnelOn(t, true);
    assert.equal(queue(t), '1');
    // and the queue too
    set('sqm', t, 'enabled', '0');
    off();
    assert.equal((await loadClient()).tunnels.find((x) => x.name === t)?.shaper, false);
    // with no zone to say who turned it off, it's taken for the page
    const { firewall } = r.configs;
    r.configs['firewall'] = (firewall ?? []).filter((s) => s['.name'] !== t);
    assert.equal((await loadClient()).tunnels.find((x) => x.name === t)?.shaper, true);
    r.configs['firewall'] = firewall ?? [];
    await p.tunnelOn(t, true);
    await check(r, `${t} on again without its queue`);
    assert.equal(queue(t), undefined);

    // turned off by hand while the tunnel is on
    await p.editTunnel(t, shaped);
    set('sqm', t, 'enabled', '0');
    await p.tunnelOn(t, false);
    await p.tunnelOn(t, true);
    assert.equal(queue(t), undefined);
  }
});

test('a save on one tunnel keeps another’s Smart Queue as it is: on, off with its tunnel, and gone once turned off by hand', async () => {
  const r = await start();
  const p = pages(r.apply);
  const queue = (t: string): Section | undefined => r.configs['sqm']?.find((s) => s['.name'] === t);
  const shaped = { shaper: true, downMbit: '100', upMbit: '20' };
  const one = await p.addTunnel(PROVIDER, { who: 'only', macs: ['02:00:00:00:00:50'], ...shaped });
  const two = await p.addTunnel(
    { ...PROVIDER, address: '10.64.12.8/32' },
    { who: 'only', macs: ['02:00:00:00:00:51'], ...shaped },
  );
  const mine = queue(one);
  assert.ok(mine !== undefined);
  // an option of somebody's own, for LuCI's page to keep
  mine['qdisc'] = 'cake';
  mine['debug_logging'] = '1';

  await p.editTunnel(two, { downMbit: '50' });
  assert.deepEqual([str(queue(one), 'enabled'), str(queue(one), 'debug_logging')], ['1', '1']);
  // off with its tunnel: its rates are there for the next time, whatever is saved meanwhile
  await p.tunnelOn(one, false);
  await p.editTunnel(two, { downMbit: '40' });
  await p.tunnelOn(two, false);
  await p.tunnelOn(two, true);
  assert.deepEqual(
    ['enabled', 'download', 'upload', 'debug_logging'].map((o) => str(queue(one), o)),
    ['0', '100000', '20000', '1'],
  );
  await p.tunnelOn(one, true);
  await check(r, 'both on, after saves on the other');
  assert.deepEqual([str(queue(one), 'enabled'), str(queue(one), 'download')], ['1', '100000']);

  // turned off by hand, the next save on either takes it away: left there,
  // nothing would tell it from one that went off with its tunnel
  const off = queue(one);
  assert.ok(off !== undefined);
  off['enabled'] = '0';
  await p.editTunnel(two, { downMbit: '30' });
  await check(r, 'a queue turned off by hand, and a save on the other');
  assert.deepEqual([queue(one), str(queue(two), 'download')], [undefined, '30000']);
});

test('a tunnel switched to another profile has that one’s Smart Queue', async () => {
  const r = await start();
  const p = pages(r.apply);
  const queue = (t: string): (string | undefined)[] | undefined => {
    const s = r.configs['sqm']?.find((x) => x['.name'] === t);
    return s && ['enabled', 'download', 'upload'].map((o) => str(s, o));
  };
  const find = async (name: string): Promise<{ d: ClientData; t: TunnelForm; profile: (name: string) => Profile }> => {
    const d = await loadClient();
    const t = d.tunnels.find((x) => x.name === name);
    assert.ok(t !== undefined);
    const profile = (label: string): Profile => d.profiles.find((x) => x.name === label) ?? assert.fail(`no profile ${label}`);
    return { d, t, profile };
  };
  const t = await p.addTunnel(PROVIDER, { who: 'only', macs: [IPAD], shaper: true, downMbit: '100', upMbit: '20' });
  let now = await find(t);
  r.apply(saveAsChanges('Fast', now.t, now.d));
  now = await find(t);
  const plain = { ...now.t, shaper: false };
  r.apply([...saveWithProfile(plain, now.d, undefined), ...saveAsChanges('Plain', plain, now.d)]);
  assert.equal(queue(t), undefined);

  const use = async (label: string): Promise<void> => {
    const { d, t: cur, profile } = await find(t);
    r.apply(saveWithProfile(withProfile(cur, profile(label)), d, profile(label)));
    await check(r, `the profile ${label}`);
  };
  await use('Fast');
  assert.deepEqual(queue(t), ['1', '100000', '20000']);
  // switched while the tunnel is off: the queue comes and goes with the profile, off
  await p.tunnelOn(t, false);
  await use('Plain');
  assert.equal(queue(t), undefined);
  await use('Fast');
  assert.deepEqual(queue(t), ['0', '100000', '20000']);
  await p.tunnelOn(t, true);
  assert.deepEqual(queue(t), ['1', '100000', '20000']);
});

test('a subnet given to a tunnel and to Remote access, then removed: nothing names it, and its name taken again starts clean', async () => {
  const r = await start();
  const p = pages(r.apply);
  const cameras = await p.addSubnet('cameras', '30', ['lan3']);
  const tunnel = await p.addTunnel(PROVIDER, { who: 'none', guests: [cameras] });
  await p.remoteAccess(serverOn([cameras], [PHONE], KEY));
  const blocks = [{ apps: ['tiktok'], times: undefined }];
  r.apply(networkChanges(cameras, { ...NO_CHOICE, lists: [], safeSearch: true }, r.configs['milkflint'] ?? [], blocks));
  await check(r, 'the cameras given to a tunnel and to Remote access, with SafeSearch and an app blocked');

  await p.removeSubnet(cameras);
  await check(r, 'the cameras removed');
  for (const [config, sections] of Object.entries(r.configs))
    assert.deepEqual(
      sections
        .filter((s) => JSON.stringify(s).includes(`"${cameras}"`) || s['.name'].includes(cameras))
        .map((s) => `${config}.${s['.name']}`),
      [],
    );
  // the tunnel is still there, carrying no one now
  assert.deepEqual(
    (await loadClient()).tunnels.map((t) => [t.name, t.who, t.guests]),
    [[tunnel, 'none', []]],
  );
  assert.deepEqual((await loadServer()).form.networks, []);

  // the next subnet takes the name: not in the tunnel, not reachable from outside
  const next = await p.addSubnet('devices', '20');
  assert.equal(next, cameras);
  await check(r, 'a new subnet under the old name');
  assert.deepEqual((await loadClient()).tunnels[0]?.guests, []);
  assert.deepEqual((await loadServer()).form.networks, []);
});

test('a subnet changed after the other pages use it: what it reaches, its Wi-Fi and its speed limit, with their parts left alone', async () => {
  const r = await start();
  const p = pages(r.apply);
  const guest = await p.addSubnet('visitors', '9');
  await p.dnsIntercept(true);
  const tunnel = await p.addTunnel(PROVIDER, { who: 'none', guests: [guest] });
  await p.remoteAccess(serverOn([guest], [PHONE], KEY));
  await p.person(SAM, sam(true));
  const others = (): string[] =>
    names(r.configs['firewall']).filter(
      (n) => n.startsWith(tunnel) || n.startsWith('wg_in') || n.startsWith('devctl_') || intercepts(r).includes(n),
    );
  const before = others();
  assert.ok(before.length >= 8, before.join(' '));

  await p.editSubnet(guest, { internet: 'none', fromLan: true, router: true, downMbit: '25', upMbit: '5' });
  await check(r, 'the guests kept off the internet, with a speed limit');
  const wifi = (await p.subnets()).saved.nets.find((n) => n.id === guest)?.wifi;
  assert.ok(wifi !== undefined);
  await p.editSubnet(guest, { wifi: { ...wifi, enabled: false } });
  await check(r, 'the guests’ Wi-Fi off');
  await p.editSubnet(guest, { internet: 'full', fromLan: false, router: false, downMbit: '', upMbit: '' });
  await check(r, 'the guests as they were');
  // the tunnel's, Remote access's, Device control's and the intercept's sections for it: all still there
  assert.deepEqual(others(), before);
});

test('the DNS intercept follows the networks there are: on with subnets, a subnet gone, off again', async () => {
  const r = await start();
  const p = pages(r.apply);
  const guest = await p.addSubnet('visitors', '9');
  await p.dnsIntercept(true);
  const iot = await p.addSubnet('devices', '20');
  await check(r, 'the intercept on, then another subnet');
  assert.deepEqual(intercepts(r).sort(), [
    'milkflint_dns_intercept',
    `milkflint_dns_intercept_${guest}`,
    `milkflint_dns_intercept_${iot}`,
  ]);
  await p.removeSubnet(guest);
  await check(r, 'the guest network removed with the intercept on');
  assert.deepEqual(intercepts(r).sort(), ['milkflint_dns_intercept', `milkflint_dns_intercept_${iot}`]);
  await p.dnsIntercept(false);
  await check(r, 'the intercept off');
  assert.deepEqual(intercepts(r), []);
});

test('the main network moved to another address: its subnets, tunnel and people stay as they are, and a subnet’s range is refused', async () => {
  const r = await start();
  const p = pages(r.apply);
  const iot = await p.addSubnet('devices', '20', ['lan2']);
  await p.addTunnel(PROVIDER, { who: 'only', macs: [IPAD] });
  await p.person(SAM, sam(false));
  const before = await loadLan();
  const taken = await loadTaken();
  const subnet =
    str(
      r.configs['network']?.find((s) => s['.name'] === iot),
      'ipaddr',
    ) ??
    list(
      r.configs['network']?.find((s) => s['.name'] === iot),
      'ipaddr',
    )[0];
  // onto the subnet's own range: refused, by name
  const clash = formErrors(lanSchema(before, taken), { ...before, ipaddr: (subnet ?? '').replace(/\.1(\/\d+)?$/, '.9') });
  assert.match(clash['ipaddr'] ?? '', /uses that range/);
  const moved = { ...before, ipaddr: '10.0.0.1' };
  assert.deepEqual(formErrors(lanSchema(before, taken), moved), {});
  r.apply(lanChanges(moved, before));
  await check(r, 'the main network moved to 10.0.0.1');
});

test('Tailscale beside the other pages: every block with a subnet in it, an exit node each way, off, and the subnet removed', async () => {
  const r = await start();
  const p = pages(r.apply);
  const cameras = await p.addSubnet('cameras', '30', ['lan3']);
  await p.dnsIntercept(true);
  await p.addTunnel(PROVIDER, { who: 'only', macs: [IPAD], killSwitch: true });
  await p.tailscale(everythingOn([cameras]));
  await check(r, 'Tailscale on with everything, an exit node for the cameras');
  // the DNS page's save, and a tunnel's, leave Tailscale's parts as they are
  await p.dnsIntercept(false);
  await check(r, 'the intercept off');
  await p.remoteAccess(serverOn([cameras], [PHONE], KEY));
  await check(r, 'Remote access on beside it');

  await p.tailscale((f) => ({ ...f, useExit: false, offerExit: true, shareRanges: ['192.168.100.1'], snat: false }));
  await check(r, 'the router an exit node itself, devices’ own addresses kept');
  await p.tailscale((f) => ({ ...f, enabled: false }));
  await check(r, 'Tailscale off');
  const left = [...(r.configs['firewall'] ?? []), ...(r.configs['network'] ?? [])].filter((s) =>
    s['.name'].startsWith('tailscale'),
  );
  assert.deepEqual(names(left), []);

  // on again with the cameras in every part, then the cameras removed
  await p.tailscale(everythingOn([cameras]));
  await check(r, 'Tailscale on again');
  await p.removeSubnet(cameras);
  await check(r, 'the cameras removed');
  const next = await p.addSubnet('devices', '20');
  assert.equal(next, cameras);
  await check(r, 'a new subnet under the old name');
  const f = (await loadTailscale()).form;
  assert.deepEqual([f.shareNets, f.reachNets, f.exitNets], [['lan'], ['lan'], []]);
});

test('five tunnels, three WireGuard and two OpenVPN, for different devices: each off in turn, then on again', async () => {
  // as a person with several providers' configs leaves them: some for a device or two, one for the guests
  const r = await start();
  const p = pages(r.apply);
  const guest = await p.addSubnet('visitors', '9');
  await p.remoteAccess(serverOn([guest], [PHONE], KEY));
  await p.portForward('Game', '25565', '192.168.1.50');
  await check(r, 'a guest network, Remote access and a port forward');
  const tunnels = [
    await p.addTunnel(PROVIDER, { who: 'only', macs: [IPAD], killSwitch: true }),
    await p.addTunnel({ ...PROVIDER, address: '10.64.12.8/32' }, { who: 'only', macs: ['aa:00:00:00:00:02'] }),
    await p.addTunnel({ ...PROVIDER, address: '10.64.12.9/32' }, { who: 'none', guests: [guest] }),
    await p.addOvpnTunnel('ny.example.com 1194 (UDP)', { who: 'only', macs: ['aa:00:00:00:00:03'], killSwitch: true }),
    await p.addOvpnTunnel('fr.example.com 443 (TCP)', { who: 'only', macs: ['aa:00:00:00:00:04'] }),
  ];
  assert.deepEqual(tunnels, ['wg_out', 'wg_out2', 'wg_out3', 'ovpn_out', 'ovpn_out2']);
  await check(r, 'five tunnels on');
  for (const t of tunnels) {
    await p.tunnelOn(t, false);
    await check(r, `${t} off`);
  }
  await p.remoteAccess((f) => ({ ...f, enabled: false }));
  await check(r, 'every tunnel and Remote access off');
  for (const t of tunnels) {
    await p.tunnelOn(t, true);
    await check(r, `${t} on again`);
  }
  for (const t of tunnels) {
    await p.removeTunnel(t);
    await check(r, `${t} removed`);
  }
});

test('everything removed again leaves the router as it started', async () => {
  const r = await start();
  const p = pages(r.apply);
  const shipped = structuredClone(r.configs);
  const cameras = await p.addSubnet('cameras', '30', ['lan3'], { downMbit: '20' });
  const guest = await p.addSubnet('visitors', '9', ['lan5']);
  await p.dnsIntercept(true);
  const tunnel = await p.addTunnel(PROVIDER, { who: 'except', macs: [IPAD], guests: [guest] });
  await p.remoteAccess(serverOn([cameras, guest], [PHONE], KEY));
  await p.person(SAM, sam(true));
  await check(r, 'everything set up');

  await p.person(SAM, undefined);
  await check(r, 'Sam removed');
  r.apply(remoteRemoval(await loadServer()));
  await check(r, 'Remote access removed');
  await p.removeTunnel(tunnel);
  await check(r, 'the tunnel removed');
  await p.dnsIntercept(false);
  await check(r, 'the intercept off');
  await p.removeSubnet(cameras);
  await check(r, 'the cameras removed');
  await p.removeSubnet(guest);
  await check(r, 'the guest network removed');

  assert.equal(
    EXTRA_IDS.some((id) => names(r.configs['network']).includes(id)),
    false,
  );
  assert.deepEqual(r.configs, shipped);
});

test('Multi-WAN + VLANs + DDNS + Firewall rules/NAT/forwards + VPN + Remote access + Tailscale all on one router', async () => {
  const r = await start();
  const p = pages(r.apply);

  // Dual WAN takes LAN 2 as backup before VLANs are set up on the remaining ports
  await p.multiWan(() => ({
    enabled: true,
    strategy: 'backup',
    links: [newLine('wan', 'ipv4'), newLine('mfwan_lan2', 'ipv4', 'lan2')],
    rules: [],
  }));
  await check(r, 'Multi-WAN failover using LAN 2');

  // VLANs on remaining ports (LAN 3 access, LAN 4 trunk, LAN 5 access) + pass-through VLAN
  const cameras = await p.addSubnet('cameras', '30', ['lan3'], { internet: 'none', fromLan: true }, ['lan4']);
  await check(r, 'cameras VLAN 30 beside Multi-WAN');
  const iot = await p.addSubnet('devices', '20', ['lan5'], { internet: 'no-upstream', mdns: true }, ['lan4']);
  await check(r, 'IoT VLAN 20 beside Multi-WAN');
  const work = await p.addSubnet('work', '40', [], { internet: 'full', others: [iot] }, ['lan4']);
  await check(r, 'work VLAN 40 with inter-VLAN forwarding to IoT');
  await p.addPassthroughVlan('50', 'Transit', { lan4: { tagged: true, pvid: false } });
  await check(r, 'pass-through VLAN 50 on trunk LAN 4');

  // Multi-WAN custom policy pinning Work VLAN to primary WAN with fallback
  await p.multiWan((cur) => ({
    ...cur,
    strategy: 'custom',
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
  await check(r, 'Multi-WAN custom rule pinning work VLAN to WAN 1');

  // DDNS: one following Multi-WAN (web) and one pinned to WAN 1 (network)
  const dFollow = await p.addDdns({ provider: 'duckdns', duckSubdomain: 'milkflint-auto', password: 'tok', ipSource: 'web' });
  const dWan1 = await p.addDdns({
    provider: 'desec',
    hostname: 'wan1.dedyn.io',
    password: 'tok',
    ipSource: 'network',
    interfaceName: 'wan',
  });
  await check(r, 'DDNS entries for Multi-WAN follow and WAN 1');

  // Custom firewall rules (reordered), NAT rule, port forward to a VLAN device, static route
  const rDrop = await p.addRule({
    name: 'Block-Work-SMB',
    src: work,
    dest: iot,
    proto: ['tcp'],
    conds: { dest_port: { include: ['445'], exclude: [], excluding: false } },
    target: 'DROP',
  });
  const rAllow = await p.addRule({
    name: 'Allow-Work-HTTP',
    src: work,
    dest: iot,
    proto: ['tcp'],
    conds: { dest_port: { include: ['80'], exclude: [], excluding: false } },
    target: 'ACCEPT',
  });
  await p.moveRule(rAllow, rDrop);
  const nat = await p.addNat({ name: 'Custom-Masq', target: 'MASQUERADE', src: 'wan', srcIp: '192.168.40.0/24' });
  const fwd = await p.portForward('Cam-Proxy', '8443', '192.168.30.50', { intPort: '443', proto: 'tcp' });
  const route = await p.addStaticRoute('ipv4', { target: '10.88.0.0/24', gateway: '192.168.1.254', interface: 'lan' });
  await check(r, 'custom firewall rules, NAT, VLAN port forward and static route');

  // WireGuard + OpenVPN + direct sites + Remote access + Tailscale alongside everything
  const wg = await p.addTunnel(PROVIDER, { who: 'only', macs: [IPAD], guests: [work], killSwitch: true });
  await p.setDirectSites(['bank.example.net', 'direct.example.net']);
  const ovpn = await p.addOvpnTunnel('nl.example.com 1194 (UDP)', { who: 'none', guests: [iot], killSwitch: true });
  await p.remoteAccess(serverOn([cameras, iot], [PHONE], KEY));
  await p.tailscale(everythingOn([cameras]));
  await check(r, 'all VPNs, Tailscale, Remote access, Multi-WAN, DDNS and VLANs together');

  // Tear down custom firewall/routing pieces and disable Multi-WAN cleanly (lan2 must stay off VLAN-filtered br-lan)
  await p.deletePortForward(fwd);
  await p.deleteRule(rAllow);
  await p.deleteRule(rDrop);
  await p.deleteNat(nat);
  await p.deleteStaticRoute(route);
  await p.removeDdns(dFollow);
  await p.removeDdns(dWan1);
  await p.removeTunnel(wg);
  await p.removeTunnel(ovpn);
  await p.tailscale((f) => ({ ...f, enabled: false }));
  r.apply(remoteRemoval(await loadServer()));
  await p.multiWan((cur) => ({ ...cur, enabled: false }));
  await check(r, 'Multi-WAN disabled with VLAN-filtered bridge still active');
  assert.ok(
    !list(
      r.configs['network']?.find((s) => str(s, 'name') === 'br-lan'),
      'ports',
    ).includes('lan2'),
  );
});

test('removing a VLAN that is targeted by a port forward, custom firewall rule or static route leaves no dangling references', async () => {
  const r = await start();
  const p = pages(r.apply);
  const cameras = await p.addSubnet('cameras', '30', ['lan3']);
  await p.portForward('Cam-HTTP', '8081', '192.168.30.50', { intPort: '80', proto: 'tcp' });
  await p.addRule({
    name: 'Cam-NTP',
    src: cameras,
    dest: 'wan',
    proto: ['udp'],
    conds: { dest_port: { include: ['123'], exclude: [], excluding: false } },
    target: 'ACCEPT',
  });
  await p.addStaticRoute('ipv4', { target: '10.30.0.0/24', gateway: '192.168.30.254', interface: cameras });
  await check(r, 'cameras with port forward, custom rule and static route');

  await p.removeSubnet(cameras);
  await check(r, 'cameras removed after having a port forward, custom rule and static route');
});

test('Inverted Dual-WAN on lan3/lan4 with VLANs, secondary WAN config, DDNS, and Remote access stay sound and agree on primary uplink', async () => {
  // Simulate live netifd + mwan3 health with lan3 (primary public IP) and lan4 (backup PPPoE), wan unplugged
  const liveMap = new Map<string, { up: boolean; ip4?: string; gw?: string; dns?: string[]; proto?: string }>([
    ['wan', { up: false, proto: 'dhcp' }],
    ['mfwan_lan3', { up: true, ip4: '203.0.113.30', gw: '203.0.113.1', dns: ['9.9.9.9'], proto: 'dhcp' }],
    ['mfwan_lan4', { up: true, ip4: '198.51.100.40', gw: '198.51.100.1', dns: ['1.1.1.1'], proto: 'pppoe' }],
  ]);
  const mwanHealth = {
    mfwan_lan3: { status: 'online', up: true, running: true, tracking: 'active', track_ip: [] },
    mfwan_lan4: { status: 'online', up: true, running: true, tracking: 'active', track_ip: [] },
  };
  router = fakeRouter(flint(), (method, params) => {
    if (method === 'mwan3.status' && params['section'] === 'interfaces') {
      return [0, { interfaces: mwanHealth }];
    }
    if (method === 'network.interface.dump') {
      const net = router?.configs['network'] ?? [];
      return [
        0,
        {
          interface: net
            .filter((s) => s['.type'] === 'interface')
            .map((s) => {
              const name = s['.name'];
              const live = liveMap.get(name);
              const device = str(s, 'device') ?? name;
              if (live !== undefined) {
                return {
                  interface: name,
                  up: live.up,
                  proto: live.proto ?? str(s, 'proto') ?? 'dhcp',
                  device,
                  l3_device: live.proto === 'pppoe' ? pppSession(s) : device,
                  ...(live.ip4 !== undefined ? { 'ipv4-address': [{ address: live.ip4, mask: 24 }] } : {}),
                  ...(live.gw !== undefined ? { route: [{ target: '0.0.0.0', mask: 0, nexthop: live.gw }] } : {}),
                  ...(live.dns !== undefined ? { 'dns-server': live.dns } : {}),
                };
              }
              return { interface: name, up: true, proto: str(s, 'proto') ?? 'static', device, l3_device: device };
            }),
        },
      ];
    }
    return undefined;
  });
  const dns = await loadDns();
  router.apply(dnsChanges(dns.form, dns));
  const p = pages(router.apply);

  // 1. Enable Multi-WAN on lan3 (primary) + lan4 (backup), leaving eth1/wan and lan1 unused
  await p.multiWan((cur) => ({
    ...cur,
    enabled: true,
    strategy: 'backup',
    links: [newLine('mfwan_lan3', 'ipv4', 'lan3'), newLine('mfwan_lan4', 'ipv4', 'lan4')],
  }));
  await check(router, 'Multi-WAN enabled on lan3 and lan4');

  // 2. Configure VLAN 35 on mfwan_lan3 and PPPoE + VLAN 40 + IPv6 on mfwan_lan4 directly via the Internet page
  await p.editInternet('mfwan_lan3', { vlan: '35' });
  await p.editInternet('mfwan_lan4', { proto: 'pppoe', username: 'isp2', password: 'pw', vlan: '40', ipv6: true });
  await check(router, 'secondary WANs configured with 802.1q VLANs and PPPoE in Internet tab');
  assert.equal((await loadSqm()).rttWan?.devices.includes('pppoe-mf4'), true);

  // Subnets & VLANs must exclude both lan3 and lan4 from switch ports even after 802.1q VLAN tagging
  const vlans = await loadVlans();
  assert.ok(!vlans.l2.ports.some((port) => port.device === 'lan3' || port.device === 'lan4'));

  // 3. Add a VLAN subnet on lan5 alongside the two VLAN-tagged WANs
  const cameras = await p.addSubnet('cameras', '30', ['lan5']);
  await check(router, 'VLAN 30 subnet added beside lan3.35 and lan4.40 WANs');

  // 4. DDNS: add an entry following Multi-WAN and verify DDNS summary picks mfwan_lan3's public IP
  const ddnsSec = await p.addDdns({
    provider: 'desec',
    hostname: 'home.dedyn.io',
    password: 'token',
    ipSource: 'web',
  });
  const ddnsData = await loadDdns();
  assert.equal(ddnsData.wan.ipv4, '203.0.113.30');
  assert.equal(ddnsData.wan.reach, 'public');

  // 5. Remote access: resolves mfwan_lan3's public IP as fallback, lists home.dedyn.io in picker
  const raBefore = await loadServer();
  assert.equal(raBefore.wan.ipv4, '203.0.113.30');
  assert.equal(raBefore.wanIface, 'mfwan_lan3');
  assert.deepEqual(
    endpointChoices(raBefore).map((c) => c.hostname),
    ['home.dedyn.io'],
  );

  // Pick home.dedyn.io as Remote access endpoint and enable WireGuard
  await p.remoteAccess((f, d) => ({ ...serverOn([cameras], [PHONE], KEY)(f, d), endpoint: 'home.dedyn.io' }));
  await check(router, 'Remote access enabled with DDNS endpoint on lan3/lan4 Dual-WAN');

  // 6. Pause DDNS entry -> Remote access preserves saved endpoint and surfaces paused notice
  await p.editDdns(ddnsSec, { enabled: false });
  const raPaused = await loadServer();
  assert.equal(raPaused.form.endpoint, 'home.dedyn.io');
  assert.equal(endpointHost(raPaused.form, raPaused), 'home.dedyn.io');
  assert.equal(endpointNotices(raPaused.form, raPaused)[0]?.kind, 'paused');

  // 7. Delete DDNS entry -> Remote access still preserves custom endpoint without warning
  await p.removeDdns(ddnsSec);
  const raDeleted = await loadServer();
  assert.equal(raDeleted.form.endpoint, 'home.dedyn.io');
  assert.deepEqual(endpointNotices(raDeleted.form, raDeleted), []);

  // 8. Simulate soft failover (mfwan_lan3 offline in mwan3, stale lease in netifd) -> fallback shifts to mfwan_lan4
  mwanHealth.mfwan_lan3.status = 'offline';
  const raFailover = await loadServer();
  assert.equal(raFailover.wan.ipv4, '198.51.100.40');
  assert.equal(raFailover.wanIface, 'mfwan_lan4');
  const ddnsFailover = await loadDdns();
  assert.equal(ddnsFailover.wan.ipv4, '198.51.100.40');
});

test('Multi-WAN balance + IPv6 Dual-WAN + SQM (WAN, VPN tunnel & VLAN subnet) + OpenVPN Remote Access + Tailscale all stay sound', async () => {
  const r = await start();
  // Add secondary IPv4 + IPv6 WANs and a stock disabled SQM queue as on a real Flint 2
  r.configs['network']?.push(
    section('interface', 'wan2', { proto: 'dhcp', device: 'lan2' }),
    section('interface', 'wan2_6', { proto: 'dhcpv6', device: 'lan2' }),
  );
  const br = r.configs['network']?.find((s) => str(s, 'name') === 'br-lan');
  if (br !== undefined) br['ports'] = list(br, 'ports').filter((port) => port !== 'lan2');
  const wz = r.configs['firewall']?.find((s) => s['.type'] === 'zone' && str(s, 'name') === 'wan');
  if (wz !== undefined) wz['network'] = [...list(wz, 'network'), 'wan2', 'wan2_6'];
  r.configs['sqm'] = [
    section('queue', 'eth1', {
      enabled: '0',
      interface: 'eth1',
      download: '100000',
      upload: '50000',
      qdisc: 'cake',
      script: 'piece_of_cake.qos',
    }),
  ];

  const p = pages(r.apply);
  const iot = await p.addSubnet('devices', '20', ['lan3'], { ipv6: true, downMbit: '15', upMbit: '8' });
  const cam = await p.addSubnet('cameras', '30', ['lan4'], { internet: 'none' });
  const work = await p.addSubnet('work', '40', ['lan5'], { ipv6: true });
  await check(r, 'VLANs with subnet SQM and IPv6');

  // Dual-stack Multi-WAN in balance mode + sticky rule
  await p.multiWan((): Plan => ({
    enabled: true,
    strategy: 'balance',
    links: [newLine('wan', 'ipv4'), newLine('wan2', 'ipv4'), newLine('wan6', 'ipv6'), newLine('wan2_6', 'ipv6')],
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
  await check(r, 'Dual-stack Multi-WAN balance mode');

  // Enable WAN SQM via Smart Queue page
  await p.sqm((f) => ({
    ...f,
    enabled: true,
    device: 'eth1',
    downloadMbit: '200',
    uploadMbit: '50',
    rttTrack: true,
    rwndClamp: 'auto',
  }));
  await check(r, 'WAN SQM enabled beside Multi-WAN balance');

  // Dual-stack WireGuard with tunnel SQM + OpenVPN client + direct sites
  const wg = await p.addTunnel(
    { ...PROVIDER, address: ['10.66.0.2/32', 'fd66::2/128'] },
    { who: 'none', guests: [work], killSwitch: true, shaper: true, downMbit: '40', upMbit: '20' },
  );
  await p.setDirectSites(['direct.example.net']);
  const ovpn = await p.addOvpnTunnel('uk.example.com 1194 (UDP)', { who: 'none', guests: [iot], killSwitch: true });
  await check(r, 'Dual-stack WG with tunnel SQM + OpenVPN + direct sites');

  // Enable BOTH WireGuard (wg_in) and OpenVPN (ovpn_in) Remote Access, then switch ovpn_in UDP -> TCP -> pause device
  await p.remoteAccess(serverOn([cam], [PHONE], KEY));
  await p.remoteAccess(ovpnServerOn([cam], [{ section: 'ovpn_in_11223344', name: 'Laptop' }], { tcp: false, port: '1194' }));
  await check(r, 'Both WireGuard and OpenVPN Remote Access enabled (UDP)');
  await p.remoteAccess(ovpnServerOn([cam], [{ section: 'ovpn_in_11223344', name: 'Laptop' }], { tcp: true, port: '1194' }));
  await check(r, 'OpenVPN Remote Access switched to TCP');
  await p.remoteAccess(
    ovpnServerOn([cam], [{ section: 'ovpn_in_11223344', name: 'Laptop', enabled: false }], { tcp: true, port: '1194' }),
  );
  await check(r, 'OpenVPN Remote Access device paused');

  // Enable Tailscale exit node for IoT + share LAN/Cam + reach LAN/Work
  await p.tailscale((f) => ({
    ...f,
    enabled: true,
    share: true,
    shareNets: ['lan', cam],
    reach: true,
    reachNets: ['lan', work],
    acceptRoutes: true,
    useExit: true,
    exitNode: '100.64.0.2',
    exitName: 'Exit',
    exitNets: [iot],
    killSwitch: true,
  }));
  await check(r, 'Tailscale + Dual-stack Multi-WAN balance + SQM + dual-stack WG + OpenVPN + both Remote Access servers');

  // Clean teardown
  await p.tailscale((f) => ({ ...f, enabled: false }));
  await p.removeTunnel(wg);
  await p.removeTunnel(ovpn);
  r.apply(remoteRemoval(await loadServer()));
  await p.sqm((f) => ({ ...f, enabled: false }));
  await p.multiWan((cur) => ({ ...cur, enabled: false }));
  await check(r, 'clean full teardown');
});

test('only a forward or gateway left behind by moving a LAN or VLAN is disabled, never retargeted', async () => {
  const r = await start();
  const p = pages(r.apply);
  const work = await p.addSubnet('work', '40');
  const forward = await p.portForward('Printer', '8100', '192.168.1.50');
  const gateway = await p.addStaticRoute('ipv4', { interface: 'lan', gateway: '192.168.1.254', target: '10.20.0.0/16' });
  const office = await p.portForward('Server', '8200', '192.168.40.50');
  const route = await p.addStaticRoute('ipv4', { interface: work, gateway: '192.168.40.254', target: '10.30.0.0/16' });
  const disabled = (s: string) =>
    str(
      r.configs['network']?.find((x) => x['.name'] === s),
      'disabled',
    );
  const rule = (s: string) => r.configs['firewall']?.find((x) => x['.name'] === s);
  const lan = await loadLan();
  assert.ok(
    !lanChanges({ ...lan, ipaddr: '192.168.1.10' }, lan).some((c) => c.op === 'set' && [forward, gateway].includes(c.section)),
  );
  r.apply(lanChanges({ ...lan, ipaddr: '192.168.5.1' }, lan));
  assert.equal(str(rule(forward), 'enabled'), '0');
  assert.equal(str(rule(forward), 'dest_ip'), '192.168.1.50');
  assert.equal(disabled(gateway), '1');
  assert.notEqual(str(rule(office), 'enabled'), '0');
  assert.notEqual(disabled(route), '1');
  const net = (await p.subnets()).saved.nets.find((n) => n.id === work);
  assert.ok(net);
  await p.editSubnet(work, withAddress(net, { ipaddr: '192.168.41.1' }));
  assert.equal(str(rule(office), 'enabled'), '0');
  assert.equal(str(rule(office), 'dest_ip'), '192.168.40.50');
  assert.equal(disabled(route), '1');
  await check(r, 'both networks moved');
});
