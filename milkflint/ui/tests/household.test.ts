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
import { parsePeople, type PersonForm, personRules, PRESETS } from '../src/features/device-control/model.ts';
import { loadDns } from '../src/features/dns/api.ts';
import { INTERCEPT_SECTIONS } from '../src/features/dns/intercept.ts';
import { toChanges as dnsChanges } from '../src/features/dns/model.ts';
import { loadFirewall } from '../src/features/firewall/api.ts';
import { fw4Warnings } from '../src/features/firewall/model.ts';
import { loadLan, loadTaken } from '../src/features/lan/api.ts';
import { lanSchema, toChanges as lanChanges } from '../src/features/lan/model.ts';
import { EXTRA_IDS } from '../src/features/networks.ts';
import { loadServer } from '../src/features/remote-access/api.ts';
import { drift as remoteDrift, removal as remoteRemoval } from '../src/features/remote-access/model.ts';
import { loadTailscale } from '../src/features/tailscale/api.ts';
import { drift as tailscaleDrift } from '../src/features/tailscale/build.ts';
import type { TailscaleForm } from '../src/features/tailscale/model.ts';
import { loadVlans } from '../src/features/vlans/api.ts';
import { l2Wanted, vlanOf } from '../src/features/vlans/bridge.ts';
import { toForm } from '../src/features/vlans/model.ts';
import { vnetWanted } from '../src/features/vlans/vnet.ts';
import { loadClient } from '../src/features/vpn-client/api.ts';
import { drift as vpnDrift } from '../src/features/vpn-client/model.ts';
import { reconcile } from '../src/lib/api/owned.ts';
import { list, type Section, str } from '../src/lib/api/uci.ts';
import { formErrors } from '../src/lib/form/errors.ts';
import { type FakeRouter, fakeRouter } from './fake-router.ts';
import { fw4Check } from './fw4-mirror.ts';
import { pages, type Phone, type Provider, serverOn } from './pages.ts';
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
async function start(): Promise<FakeRouter> {
  router = fakeRouter(flint());
  const dns = await loadDns();
  router.apply(dnsChanges(dns.form, dns));
  return router;
}

// ---- what must hold after every save ----

/** Nothing in the config names a zone, network or device that isn't there. */
function sound(r: FakeRouter, after: string): void {
  const { network = [], wireless = [], dhcp = [], firewall = [], milkflint = [], sqm = [] } = r.configs;
  const of = (sections: readonly Section[], type: string): Section[] => sections.filter((s) => s['.type'] === type);
  const interfaces = new Set(of(network, 'interface').map((s) => s['.name']));
  const zones = new Set(of(firewall, 'zone').map((s) => str(s, 'name') ?? ''));
  const bridges = of(network, 'device').filter((s) => str(s, 'type') === 'bridge');
  const vlanDevices = new Set(of(network, 'bridge-vlan').map((s) => `${str(s, 'device') ?? ''}.${str(s, 'vlan') ?? ''}`));
  const devices = new Set([
    'lo',
    'eth1',
    ...PORTS,
    ...bridges.map((s) => str(s, 'name') ?? ''),
    ...vlanDevices,
    // a tunnel's device has its interface's name
    ...interfaces,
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
  for (const s of [...of(network, 'rule'), ...of(network, 'rule6')])
    ok(
      str(s, 'in') === undefined || interfaces.has(str(s, 'in') ?? ''),
      `the routing rule ${s['.name']} is for ${str(s, 'in') ?? ''}, which isn't there`,
    );
  for (const s of of(sqm, 'queue'))
    ok(devices.has(str(s, 'interface') ?? ''), `the queue ${s['.name']} is on ${str(s, 'interface') ?? ''}, which nothing makes`);
  for (const s of milkflint)
    for (const g of list(s, 'guests')) ok(zones.has(g), `milkflint.${s['.name']} lists ${g}, which isn't there`);
  for (const s of milkflint.filter((x) => ['vlan_network', 'guest_network'].includes(x['.type'])))
    ok(interfaces.has(s['.name']), `the label of ${s['.name']} is left without its network`);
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

test('a subnet given to a tunnel and to Remote access, then removed: nothing names it, and its name taken again starts clean', async () => {
  const r = await start();
  const p = pages(r.apply);
  const cameras = await p.addSubnet('cameras', '30', ['lan3']);
  const tunnel = await p.addTunnel(PROVIDER, { who: 'none', guests: [cameras] });
  await p.remoteAccess(serverOn([cameras], [PHONE], KEY));
  await check(r, 'the cameras given to a tunnel and to Remote access');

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
