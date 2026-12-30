// The Tailscale page's settings and what its blocks write: read back as
// saved, refused when they can't work, each block's firewall, routing and
// DNS there while it's on and gone after, and a save that settles (loading
// it again finds nothing to change).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  consequences,
  drift,
  nextStep,
  overTailnet,
  shutsOut,
  type TailscaleData,
  toChanges,
  wanted,
} from '../src/features/tailscale/build.ts';
import { managerOf } from '../src/features/firewall/model.ts';
import { vpnsOn } from '../src/features/vpn-running.ts';
import { bricks } from '../src/features/tailscale/bricks/index.ts';
import { byHandText, madeByHand } from '../src/features/tailscale/by-hand.ts';
import { turn } from '../src/features/tailscale/bricks/brick.ts';
import { hasKit, kits, withKit } from '../src/features/tailscale/kits.ts';
import {
  AUTO,
  DEFAULTS,
  formSchema,
  type HomeNetwork,
  isSetUp,
  rangeError,
  type TailscaleForm,
  toForm,
} from '../src/features/tailscale/model.ts';
import { isTailscaleSection } from '../src/features/tailscale/sections.ts';
import { describe, passedBy, written } from '../src/features/tailscale/summary.ts';
import type { Section } from '../src/lib/api/uci.ts';
import { formErrors } from '../src/lib/form/errors.ts';
import { status } from './tailscale-fixture.ts';
import { applied, section } from './uci-fixture.ts';

const NETWORKS: HomeNetwork[] = [
  { id: 'lan', label: 'Home network', zone: 'lan', range: '192.168.1.0/24' },
  { id: 'guest', label: 'Guests', zone: 'guest', range: '192.168.9.0/24' },
];

/** A router with `form` saved, or never set up. */
function router(form?: Partial<TailscaleForm>): TailscaleData {
  const fresh: TailscaleData = {
    form: DEFAULTS,
    setUp: false,
    networks: NETWORKS,
    wanZone: 'wan',
    ports: new Map([['51820', 'WireGuard']]),
    routerName: 'home-router',
    otherVpns: [],
    present: {
      milkflint: [section('tailscale', 'tailscale', { enabled: '0' })],
      tailscale: [section('settings', 'settings', { port: '41641', fw_mode: 'nftables' })],
      firewall: [section('zone', 'cfg02', { name: 'lan' }), section('rule', 'mine', { name: 'Mine', src: 'wan' })],
      network: [section('interface', 'lan', { device: 'br-lan' })],
      dhcp: [section('dnsmasq', 'cfg01', { domain: 'lan', localservice: '1' })],
    },
  };
  return form === undefined ? fresh : save({ ...DEFAULTS, enabled: true, ...form }, fresh);
}

/** What the page loads after `form` is saved. */
function save(form: TailscaleForm, data: TailscaleData): TailscaleData {
  const present = applied(data.present, toChanges(form, data)) as TailscaleData['present'];
  const find = (sections: readonly Section[], name: string): Section | undefined => sections.find((s) => s['.name'] === name);
  const settings = find(present.milkflint, 'tailscale');
  return {
    ...data,
    present,
    setUp: isSetUp(settings),
    form: toForm(settings, find(present.tailscale, 'settings'), data.networks),
  };
}

const named = (data: TailscaleData, config: 'firewall' | 'network', name: string): Section | undefined =>
  data.present[config].find((s) => s['.name'] === name);
const made = (data: TailscaleData, config: 'firewall' | 'network'): string[] =>
  data.present[config].map((s) => s['.name']).filter(isTailscaleSection);
const errors = (form: Partial<TailscaleForm>): Partial<Record<string, string>> =>
  formErrors(formSchema(router()), { ...DEFAULTS, enabled: true, ...form });

// ---- settings ----

test('a section with only the image’s switch in it was never set up', () => {
  assert.equal(isSetUp(undefined), false);
  assert.equal(isSetUp(section('tailscale', 'tailscale', { enabled: '0' })), false);
  assert.equal(router().setUp, false);
  assert.deepEqual(toForm(undefined, undefined, NETWORKS), DEFAULTS);
  assert.equal(router({}).setUp, true);
});

test('every setting comes back as it was saved', () => {
  const all: TailscaleForm = {
    enabled: true,
    loginServer: 'https://headscale.example.com',
    hostname: 'attic',
    port: '41700',
    direct: false,
    share: true,
    shareNets: ['lan', 'guest'],
    shareRanges: ['192.168.100.1'],
    snat: false,
    offerExit: false,
    serveDns: true,
    admin: true,
    ssh: true,
    reach: false,
    reachNets: [],
    names: false,
    acceptRoutes: true,
    keepAddresses: false,
    useExit: true,
    exitNode: '100.64.0.9',
    exitName: 'server',
    exitNets: ['guest'],
    exitRouter: true,
    killSwitch: false,
  };
  assert.deepEqual(router(all).form, all);
  assert.deepEqual(router({}).form, { ...DEFAULTS, enabled: true });
});

test('a network that’s gone is left out, and saving again tidies up after it', () => {
  const both = router({ share: true, shareNets: ['lan', 'guest'] });
  const one = { ...both, networks: NETWORKS.slice(0, 1) };
  const settings = both.present.milkflint.find((s) => s['.name'] === 'tailscale');
  const now = { ...one, form: toForm(settings, both.present.tailscale[0], one.networks) };
  assert.deepEqual(now.form.shareNets, ['lan']);
  assert.ok(drift(now).some((c) => c.op === 'delete' && c.section === 'tailscale_to_guest'));
});

// ---- checks ----

test('ranges that can and can’t be shared', () => {
  for (const ok of ['192.168.8.0/24', '10.1.2.3', 'fd00:1::/64']) assert.equal(rangeError(ok), undefined, ok);
  assert.match(rangeError('nas') ?? '', /isn’t an address/);
  assert.match(rangeError('10.0.0.0/33') ?? '', /isn’t an address/);
  assert.match(rangeError('0.0.0.0/0') ?? '', /exit node/);
  assert.match(rangeError('192.168.001.0/24') ?? '', /192\.168\.1\.0\/24/);
});

test('settings that can’t work say so, on the setting', () => {
  assert.deepEqual(errors({}), {});
  assert.notEqual(errors({ hostname: 'my router' })['hostname'], undefined);
  assert.notEqual(errors({ hostname: '-a' })['hostname'], undefined);
  assert.notEqual(errors({ loginServer: 'headscale.example.com' })['loginServer'], undefined);
  assert.notEqual(errors({ loginServer: 'https://a b' })['loginServer'], undefined);
  assert.notEqual(errors({ loginServer: `https://example.com/${'a'.repeat(236)}` })['loginServer'], undefined);
  for (const port of ['0', '65536', 'x', '', '1-5']) assert.notEqual(errors({ port })['port'], undefined, port);
  assert.match(errors({ port: '51820' })['port'] ?? '', /WireGuard/);
  assert.notEqual(errors({ share: true, shareNets: [] })['shareNets'], undefined);
  assert.deepEqual(errors({ share: true, shareNets: [], shareRanges: ['10.0.0.1'] }), {});
  assert.notEqual(errors({ reachNets: [] })['reachNets'], undefined);
  assert.notEqual(errors({ useExit: true })['exitNode'], undefined);
  assert.notEqual(errors({ useExit: true, exitNode: AUTO, exitNets: [] })['exitNets'], undefined);
  assert.deepEqual(errors({ useExit: true, exitNode: AUTO, exitNets: [], exitRouter: true }), {});
  assert.notEqual(errors({ useExit: true, exitNode: AUTO, offerExit: true })['useExit'], undefined);
  assert.notEqual(errors({ useExit: true, exitNode: AUTO, acceptRoutes: true, keepAddresses: true })['keepAddresses'], undefined);
});

test('what’s off isn’t checked', () => {
  assert.deepEqual(errors({ share: false, shareNets: [], reach: false, reachNets: [], useExit: false, exitNode: '' }), {});
  // disabling Tailscale itself is never blocked by stale sub-block selections or a taken port
  assert.deepEqual(
    errors({
      enabled: false,
      port: '51820',
      share: true,
      shareNets: [],
      reach: true,
      reachNets: [],
      useExit: true,
      exitNode: '',
      exitNets: [],
    }),
    {},
  );
});

// ---- blocks ----

test('off leaves only the settings, and nobody else’s sections are touched', () => {
  const on = router({ share: true, serveDns: true, useExit: true, exitNode: AUTO });
  assert.ok(made(on, 'firewall').length > 5);
  const off = save({ ...on.form, enabled: false }, on);
  assert.deepEqual([made(off, 'firewall'), made(off, 'network')], [[], []]);
  assert.deepEqual(off.present.firewall, router().present.firewall);
  assert.equal(off.present.dhcp[0]?.['localservice'], '1');
  assert.equal(off.form.share, true, 'the blocks are kept for next time');
});

test('nothing comes in until a block lets it', () => {
  const d = router({});
  const zone = named(d, 'firewall', 'tailscale');
  assert.equal(zone?.['input'], 'REJECT');
  assert.equal(zone['forward'], 'REJECT');
  assert.deepEqual(zone['device'], ['tailscale0']);
  assert.deepEqual(made(d, 'firewall'), ['tailscale', 'tailscale_from_lan', 'tailscale_port']);
  assert.equal(
    d.present.firewall.some((s) => s['src'] === 'tailscale'),
    false,
  );
  assert.equal(named(router({ direct: false }), 'firewall', 'tailscale_port'), undefined);
  assert.equal(named(router({ admin: true }), 'firewall', 'tailscale')?.['input'], 'ACCEPT');
});

test('shared networks and ranges are let in, at the router’s address unless that’s off', () => {
  const d = router({ share: true, shareNets: ['guest'], shareRanges: ['192.168.100.1'] });
  assert.equal(named(d, 'firewall', 'tailscale_to_guest')?.['dest'], 'guest');
  assert.equal(named(d, 'firewall', 'tailscale_to_lan'), undefined);
  assert.deepEqual(named(d, 'firewall', 'tailscale_ranges')?.['dest_ip'], ['192.168.100.1']);
  assert.equal(named(d, 'firewall', 'tailscale_nat')?.['src_ip'], '100.64.0.0/10');
  assert.equal(named(router({ share: true, snat: false }), 'firewall', 'tailscale_nat'), undefined);
});

test('as an exit node, the internet is let through, IPv6 always at the router’s address', () => {
  const d = router({ offerExit: true, snat: false });
  assert.equal(named(d, 'firewall', 'tailscale_to_internet')?.['dest'], 'wan');
  assert.equal(named(d, 'firewall', 'tailscale_nat'), undefined);
  assert.equal(named(d, 'firewall', 'tailscale_nat6')?.['src'], 'wan');
});

test('DNS for the tailnet opens the port and has dnsmasq answer it, and puts both back', () => {
  const on = router({ serveDns: true });
  assert.equal(named(on, 'firewall', 'tailscale_dns')?.['dest_port'], '53');
  assert.equal(on.present.dhcp[0]?.['localservice'], '0');
  const off = save({ ...on.form, serveDns: false }, on);
  assert.equal(named(off, 'firewall', 'tailscale_dns'), undefined);
  assert.equal(off.present.dhcp[0]?.['localservice'], '1');
});

test('tailnet DNS restores the original dnsmasq setting after edits, including an absent option', () => {
  for (const options of [{ localservice: '0' }, { localservice: '1' }, { localservice: 'yes' }, {}]) {
    const d = router({});
    const byHand = { ...d, present: { ...d.present, dhcp: [section('dnsmasq', 'cfg01', { domain: 'lan', ...options })] } };
    assert.deepEqual(drift(byHand), []);
    const on = save({ ...d.form, serveDns: true }, byHand);
    assert.equal(on.present.dhcp[0]?.['localservice'], '0');
    const edit = save({ ...on.form, hostname: 'kitchen' }, on);
    assert.deepEqual(drift(edit), []);
    for (const off of [{ serveDns: false }, { enabled: false }]) {
      const after = save({ ...edit.form, ...off }, edit);
      assert.deepEqual(after.present.dhcp, byHand.present.dhcp);
      assert.deepEqual(drift(after), []);
    }
  }
});

test('other sites see the router’s address, or the devices’ own', () => {
  assert.equal(named(router({ acceptRoutes: true }), 'firewall', 'tailscale')?.['masq'], '1');
  const own = named(router({ acceptRoutes: true, keepAddresses: true }), 'firewall', 'tailscale');
  assert.deepEqual([own?.['masq'], own?.['masq6']], [undefined, undefined]);
  // the switch inside a block that's off does nothing
  assert.equal(named(router({ keepAddresses: true }), 'firewall', 'tailscale')?.['masq'], '1');
});

test('the tailnet’s routes go before a VPN tunnel’s and Multi-WAN’s, never its way out', () => {
  const rule = named(router({}), 'network', 'tailscale_tailnet');
  assert.equal(rule?.['.type'], 'rule');
  assert.equal(named(router({}), 'network', 'tailscale_tailnet6')?.['.type'], 'rule6');
  assert.equal(rule['suppress_prefixlength'], '0');
  assert.deepEqual([rule['mark'], rule['invert']], ['0x80000/0xff0000', '1']);
  const priority = (name: string): number => Number(named(router({}), 'network', name)?.['priority']);
  assert.ok(priority('tailscale_local') < priority('tailscale_tailnet'));
  // the first VPN tunnel's rules are at 1000
  assert.ok(priority('tailscale_tailnet') < 1000);
});

test('an exit node takes only what’s chosen', () => {
  const d = router({ useExit: true, exitNode: AUTO, exitNets: ['guest'] });
  for (const six of ['', '6']) {
    assert.deepEqual(named(d, 'network', `tailscale_exit_guest${six}`)?.['in'], 'guest');
    assert.equal(named(d, 'network', `tailscale_stop_guest${six}`)?.['action'], 'unreachable');
    assert.equal(named(d, 'network', `tailscale_exit_lan${six}`), undefined);
    const rest = named(d, 'network', `tailscale_rest${six}`);
    // everything else, the router's own traffic too, over Tailscale's rules (5210 to 5270)
    assert.deepEqual([rest?.['goto'], rest?.['in'], rest?.['invert']], ['5300', undefined, undefined]);
    assert.equal(named(d, 'network', `tailscale_after${six}`)?.['priority'], '5300');
  }
  // guests go out through it, but reach nothing in the tailnet
  assert.equal(named(d, 'firewall', 'tailscale_from_guest')?.['dest'], 'tailscale');
  assert.equal(named(d, 'firewall', 'tailscale_only_exit_guest')?.['target'], 'REJECT');
  const both = router({ useExit: true, exitNode: AUTO, exitNets: ['lan'], exitRouter: true, killSwitch: false });
  assert.equal(named(both, 'firewall', 'tailscale_only_exit_lan'), undefined, 'home may reach the tailnet');
  assert.equal(named(both, 'network', 'tailscale_stop_lan'), undefined);
  assert.deepEqual(
    [named(both, 'network', 'tailscale_rest')?.['in'], named(both, 'network', 'tailscale_rest')?.['invert']],
    ['loopback', '1'],
  );
});

test('without an exit node no routing rule sends anything out', () => {
  assert.deepEqual(made(router({ share: true, acceptRoutes: true }), 'network'), [
    'tailscale_local',
    'tailscale_local6',
    'tailscale_tailnet',
    'tailscale_tailnet6',
    'tailscale_own',
    'tailscale_own6',
    'tailscale_after',
    'tailscale_after6',
  ]);
});

test('Tailscale’s own packets skip its rules, so they go out by the line Multi-WAN picks', () => {
  const d = router({});
  const priority = (name: string): number => Number(named(d, 'network', name)?.['priority']);
  for (const six of ['', '6']) {
    const own = named(d, 'network', `tailscale_own${six}`);
    assert.deepEqual([own?.['mark'], own?.['invert'], own?.['goto']], ['0x80000/0xff0000', undefined, '5300']);
    // Tailscale's rules are at 5210 to 5270, Multi-WAN's marks from 6000
    assert.ok(priority(`tailscale_own${six}`) < 5210);
    assert.ok(priority(`tailscale_after${six}`) > 5270 && priority(`tailscale_after${six}`) < 6000);
    assert.equal(named(d, 'network', `tailscale_after${six}`)?.['suppress_prefixlength'], '0');
  }
});

test('whatever is on, a save settles and passes its own checks', () => {
  for (const kit of kits) {
    const f = { ...withKit(kit, { ...DEFAULTS, enabled: true }, router()), exitNode: AUTO };
    assert.deepEqual(formErrors(formSchema(router()), f), {}, kit.id);
    assert.deepEqual(drift(router(f)), [], kit.id);
  }
  for (const brick of bricks) {
    const f = { ...turn(brick, true, { ...DEFAULTS, enabled: true }, router()), exitNode: AUTO };
    assert.deepEqual(drift(router(f)), [], brick.id);
  }
});

test('sections have names uci takes, once each', () => {
  const f: TailscaleForm = {
    ...DEFAULTS,
    enabled: true,
    share: true,
    serveDns: true,
    useExit: true,
    exitNode: AUTO,
    exitNets: ['lan', 'guest'],
  };
  const all = wanted(f, router()).map((w) => `${w.config}.${w.name}`);
  assert.equal(new Set(all).size, all.length);
  for (const name of all) assert.match(name, /^\w+\.\w+$/);
});

test('changed elsewhere, it’s noticed; never set up, there’s nothing to notice', () => {
  const d = router({ share: true });
  assert.deepEqual(drift(d), []);
  const zone = named(d, 'firewall', 'tailscale');
  assert.ok(zone);
  zone['input'] = 'ACCEPT';
  assert.deepEqual(drift(d), [{ op: 'set', config: 'firewall', section: 'tailscale', values: { input: 'REJECT' } }]);
  assert.deepEqual(drift(router()), []);
});

test('a section switched off elsewhere counts as changed, one with enabled 1 written doesn’t', () => {
  const d = router({ useExit: true, exitNode: AUTO, exitNets: ['guest'] });
  const only = named(d, 'firewall', 'tailscale_only_exit_guest');
  const rule = named(d, 'network', 'tailscale_local');
  assert.ok(only && rule);
  only['enabled'] = '1';
  assert.deepEqual(drift(d), []);
  only['enabled'] = '0';
  rule['disabled'] = '1';
  assert.deepEqual(drift(d), [
    { op: 'unset', config: 'network', section: 'tailscale_local', options: ['disabled'] },
    { op: 'unset', config: 'firewall', section: 'tailscale_only_exit_guest', options: ['enabled'] },
  ]);
});

test('a network with another label is no change to its rules', () => {
  const d = router({ useExit: true, exitNode: AUTO, exitNets: ['guest'] });
  const networks = NETWORKS.map((n) => (n.id === 'guest' ? { ...n, label: 'Visitors' } : n));
  assert.deepEqual(drift({ ...d, networks }), []);
});

// ---- set up by hand before ----

/** A router with these in its firewall, and an interface on Tailscale's device. */
function byHand(...sections: Section[]): TailscaleData {
  const d = router();
  const { firewall, network } = d.present;
  return {
    ...d,
    present: {
      ...d.present,
      firewall: [...firewall, ...sections],
      network: [...network, section('interface', 'tailscale', { proto: 'none', device: 'tailscale0' })],
    },
  };
}
const connect = (d: TailscaleData): TailscaleData => save({ ...d.form, enabled: true }, d);
const sectionNames = (d: TailscaleData): string[] => d.present.firewall.map((s) => s['.name']);

test('a zone made for Tailscale by hand goes, whatever it’s called and however it says so', () => {
  const zones: Record<string, string | string[]>[] = [
    { name: 'tailscale', device: ['tailscale0'], input: 'ACCEPT' },
    { name: 'ts', device: 'tailscale+' },
    { name: 'vpn', network: ['tailscale'] },
    { name: 'tailscale', subnet: ['100.64.0.0/10'] },
  ];
  for (const values of zones) {
    const name = String(values['name']);
    const before = byHand(
      section('zone', 'cfg10', values),
      section('forwarding', 'cfg11', { src: 'lan', dest: name }),
      section('rule', 'cfg12', { name: 'SSH from my phone', src: name, dest_port: '22', target: 'ACCEPT' }),
    );
    const text = byHandText(madeByHand(before.present, true)).join(' ');
    assert.equal(
      text,
      `Connecting removes the firewall zone “${name}”, made for Tailscale before, and what names it: lan to ${name} and “SSH from my phone”.`,
    );
    const after = connect(before);
    assert.deepEqual(
      sectionNames(after).filter((n) => !isTailscaleSection(n)),
      ['cfg02', 'mine'],
    );
    assert.equal(named(after, 'firewall', 'tailscale')?.['input'], 'REJECT');
    // the interface does no harm, and may be more to its owner
    assert.ok(named(after, 'network', 'tailscale'));
    assert.deepEqual(drift(after), []);
  }
});

test('Tailscale is taken out of a zone it shares, which stays', () => {
  const before = byHand(
    section('zone', 'home', { name: 'home', network: ['lan', 'tailscale'], device: ['tailscale0'], input: 'ACCEPT' }),
    section('forwarding', 'out', { src: 'home', dest: 'wan' }),
  );
  assert.deepEqual(byHandText(madeByHand(before.present, true)), [
    'Connecting takes Tailscale out of the firewall zone “home”, which stays.',
  ]);
  const after = connect(before);
  const home = named(after, 'firewall', 'home');
  assert.deepEqual([home?.['network'], home?.['device']], [['lan'], undefined]);
  assert.ok(named(after, 'firewall', 'out'));
});

test('nothing for Tailscale there: nothing said, and nothing else touched', () => {
  const others = byHand(
    section('zone', 'vpn', { name: 'vpn', device: ['tun0'] }),
    section('zone', 'cfg20', { name: 'old', device: ['tailscale0'], enabled: '0' }),
  );
  assert.deepEqual(byHandText(madeByHand(others.present, true)), []);
  assert.deepEqual(
    sectionNames(connect(others)).filter((n) => !isTailscaleSection(n)),
    ['cfg02', 'mine', 'vpn', 'cfg20'],
  );
});

test('once set up: another zone on its device is a change to undo, a rule added to its own zone is told of', () => {
  const d = router({});
  d.present.firewall.push(section('rule', 'cfg30', { name: 'My rule', src: 'tailscale', target: 'ACCEPT' }));
  assert.deepEqual(drift(d), []);
  assert.ok(
    describe(d.form, d).some((l) => l.text === 'Firewall rules added elsewhere name that zone, and count as well: “My rule”.'),
  );
  d.present.firewall.push(section('zone', 'cfg31', { name: 'ts', device: ['tailscale0'], input: 'ACCEPT' }));
  assert.deepEqual(drift(d), [{ op: 'delete', config: 'firewall', section: 'cfg31' }]);
  // off, it isn't this page's business
  const off = save({ ...d.form, enabled: false }, d);
  assert.ok(named(off, 'firewall', 'cfg31'));
});

// ---- switches and kits ----

test('a block turned on has something chosen, and turns off what it can’t stand beside', () => {
  const by = (id: string) => bricks.find((b) => b.id === id) ?? assert.fail(id);
  const empty = { ...DEFAULTS, shareNets: [], exitNets: [], offerExit: true, keepAddresses: true };
  assert.deepEqual(turn(by('share'), true, empty, router()).shareNets, ['lan']);
  assert.deepEqual(turn(by('share'), true, { ...empty, shareRanges: ['10.0.0.1'] }, router()).shareNets, []);
  const exit = turn(by('use-exit'), true, empty, router());
  assert.deepEqual([exit.useExit, exit.offerExit, exit.keepAddresses, exit.exitNets], [true, false, false, ['lan']]);
  assert.equal(turn(by('offer-exit'), true, exit, router()).useExit, false);
  assert.equal(turn(by('use-exit'), false, exit, router()).useExit, false);
});

test('a kit puts its blocks on and leaves the rest', () => {
  for (const kit of kits) {
    assert.equal(hasKit(kit, DEFAULTS), false, kit.id);
    assert.equal(hasKit(kit, withKit(kit, { ...DEFAULTS, ssh: true }, router())), true, kit.id);
    assert.equal(withKit(kit, { ...DEFAULTS, ssh: true }, router()).ssh, true, kit.id);
  }
});

// ---- words ----

/** The lines that let something through, and those that don't. */
const said = (form: Partial<TailscaleForm>, data = router()): { yes: string; no: string } => {
  const lines = describe({ ...DEFAULTS, enabled: true, ...form }, data);
  const of = (ok: boolean): string =>
    lines
      .filter((l) => l.ok === ok)
      .map((l) => l.text)
      .join('\n');
  return { yes: of(true), no: of(false) };
};

test('what it sets up is said before it’s saved: the port, the zone and each block', () => {
  const plain = said({ reach: false });
  assert.match(plain.yes, /Opens UDP port 41641 on the internet side/);
  assert.match(plain.yes, /Adds a firewall zone/);
  for (const closed of [
    /reach your home networks/,
    /open this router’s pages/,
    /internet through home/,
    /open your tailnet’s devices/,
  ])
    assert.match(plain.no, closed);

  assert.match(said({ port: '41700' }).yes, /UDP port 41700/);
  const relayed = said({ direct: false });
  assert.doesNotMatch(relayed.yes, /UDP port/);
  assert.match(relayed.no, /No port is open/);

  assert.match(
    said({ share: true, shareNets: ['lan', 'guest'], shareRanges: ['10.9.0.0/24'] }).yes,
    /Home network, Guests and 10\.9\.0\.0\/24/,
  );
  assert.match(said({ reach: true, reachNets: ['guest'] }).yes, /^Guests may open/m);
  // USB drives answer at the home network's address, so only once that's shared
  assert.doesNotMatch(said({ admin: true }).yes, /USB/);
  assert.match(said({ admin: true, share: true, shareNets: ['lan'] }).yes, /USB/);

  const off = describe({ ...DEFAULTS, share: true, enabled: false }, router());
  assert.deepEqual([off.length, off[0]?.ok], [1, false]);
});

test('every block says what it adds, and an exit node says who it’s for', () => {
  for (const b of bricks) {
    const f = { ...turn(b, true, { ...DEFAULTS, enabled: true }, router()), exitNode: '100.64.0.9', exitName: 'server' };
    const line = b.adds(f, router());
    assert.match(line, /^[A-Zd].+\.$/s, b.id);
    assert.ok(said(f).yes.includes(line), b.id);
  }
  const exit = { useExit: true, exitNode: '100.64.0.9', exitName: 'server', exitNets: ['guest'], exitRouter: true };
  assert.match(
    said(exit).yes,
    /The internet for Guests and the router itself goes through server\. While .* that network has no internet\./,
  );
  assert.doesNotMatch(said({ ...exit, killSwitch: false }).yes, /no internet/);
  // half filled in, no sentence has a hole in it
  assert.match(said({ share: true, shareNets: [] }).yes, /on the networks you choose\./);
  assert.match(said({ reach: true, reachNets: [] }).yes, /^The networks you choose may open/m);
  assert.match(said({ ...exit, exitNode: '', exitName: '' }).yes, /once both are chosen/);
  assert.match(said({ ...exit, exitNets: [], exitRouter: false }).yes, /once both are chosen/);
});

test('rules an exit node gets past are named: those for the internet’s zone only', () => {
  const d = router();
  const rule = (name: string, options: Record<string, string>): Section =>
    section('rule', name, { name: `Rule ${name}`, src: 'lan', dest: 'wan', target: 'REJECT', ...options });
  const data: TailscaleData = {
    ...d,
    present: {
      ...d.present,
      firewall: [
        ...d.present.firewall,
        rule('tv', {}),
        rule('any_source', { src: '*', target: 'DROP' }),
        rule('everywhere', { dest: '*' }),
        rule('guests', { src: 'guest' }),
        rule('allows', { target: 'ACCEPT' }),
        rule('off', { enabled: '0' }),
        section('rule', 'from_router', { name: 'From router', dest: 'wan', target: 'REJECT' }),
      ],
    },
  };
  const exit: TailscaleForm = {
    ...DEFAULTS,
    enabled: true,
    useExit: true,
    exitNode: '100.64.0.9',
    exitName: 'server',
    exitNets: ['lan'],
  };
  assert.deepEqual(passedBy(exit, data), ['Rule tv', 'Rule any_source']);
  assert.match(
    said(exit, data).no,
    /“Rule tv” and “Rule any_source” block only your own internet connection, .* through server\./,
  );
  assert.deepEqual(passedBy({ ...exit, useExit: false }, data), []);
  assert.deepEqual(
    passedBy({ ...exit, exitNets: [], exitRouter: true }, data),
    [],
    'the router’s own traffic comes from no zone',
  );
});

test('the sections it lists are the ones a save writes', () => {
  const f: TailscaleForm = {
    ...DEFAULTS,
    enabled: true,
    share: true,
    serveDns: true,
    useExit: true,
    exitNode: AUTO,
    exitNets: ['guest'],
  };
  const d = router(f);
  assert.deepEqual(
    written(f, router())
      .flatMap((w) => w.names)
      .sort(),
    [...made(d, 'firewall'), ...made(d, 'network')].sort(),
  );
  assert.deepEqual(written({ ...f, enabled: false }, d), []);
});

test('what a save leaves to do, and what it breaks', () => {
  const d = router({});
  assert.equal(nextStep(d.form, d), undefined);
  assert.equal(
    nextStep({ ...d.form, share: true, offerExit: true }, d),
    'Next, approve the shared networks and the exit node in your tailnet.',
  );
  const shared = router({ share: true });
  assert.equal(nextStep(shared.form, shared), undefined);
  assert.match(nextStep({ ...shared.form, shareNets: ['lan', 'guest'] }, shared) ?? '', /shared networks/);

  assert.deepEqual(consequences(d.form, d), []);
  assert.equal(consequences({ ...d.form, enabled: false }, d).length, 1);
  const exit: TailscaleForm = { ...d.form, useExit: true, exitNode: '100.64.0.9', exitName: 'server', exitRouter: true };
  assert.deepEqual(consequences({ ...exit, exitNode: '', exitName: '' }, d), [], 'nothing to say before one is chosen');
  assert.deepEqual(consequences(exit, d).length, 1);
  assert.match(consequences(exit, d)[0] ?? '', /Home network .* server/);
  const remote: TailscaleData = { ...d, otherVpns: [{ id: 'wg_in', name: 'WireGuard remote access', kind: 'wireguard' }] };
  assert.equal(consequences(exit, remote).length, 2);
  const after = save(exit, remote);
  assert.deepEqual(consequences(after.form, after), [], 'said once, not at every save after');
});

test('someone here through the tailnet is asked before they’re shut out', () => {
  const s = status();
  for (const host of ['100.64.0.1', '[fd7a:115c:a1e0::1]', 'home-router.tail1234.ts.net', 'Home-Router'])
    assert.equal(overTailnet(host, s), true, host);
  assert.equal(overTailnet('192.168.1.1', s), false);
  assert.equal(overTailnet('192.168.1.1', undefined), false);
  const on = { ...DEFAULTS, enabled: true, admin: true };
  assert.equal(shutsOut({ ...on, admin: false }, on), true);
  assert.equal(shutsOut({ ...on, enabled: false }, on), true);
  assert.equal(shutsOut({ ...on, share: true }, on), false);
});

test('the other pages know Tailscale: the Firewall page its sections, the VPN pages that it runs', () => {
  for (const s of router({ share: true, serveDns: true, offerExit: true }).present.firewall.filter((x) =>
    x['.name'].startsWith('tailscale'),
  ))
    assert.deepEqual(managerOf(s['.name']), { page: 'tailscale', title: 'Tailscale' }, s['.name']);
  assert.equal(managerOf('tailscaled'), undefined, 'one of the user’s own');
  const on = (enabled: string): string[] => vpnsOn([], [], [section('tailscale', 'tailscale', { enabled })]).map((v) => v.name);
  assert.deepEqual([on('1'), on('0')], [['Tailscale'], []]);
});

test('other sites need home to be let into the tailnet: turning that on does both, and without it says so', () => {
  const brick = bricks.find((b) => b.id === 'accept-routes');
  assert.ok(brick);
  const d = router();
  const f = turn(brick, true, { ...DEFAULTS, enabled: true, reach: false, reachNets: [] }, d);
  assert.deepEqual([f.acceptRoutes, f.reach, f.reachNets], [true, true, ['lan']]);
  const alone = { ...f, reach: false };
  const { state } = brick;
  assert.ok(state);
  assert.equal(state(alone, status(), d)?.tone, 'problem');
  assert.match(brick.adds(alone, d), /from this router only/);
  assert.notEqual(state(f, status(), d)?.tone, 'problem');
});

test('disabling tailnet DNS preserves an intervening edit and restores older installations', () => {
  const on = router({ serveDns: true });
  for (const settings of [{ localservice: '0' }, { localservice: 'yes', mf_ts_localservice: '0' }]) {
    const data = { ...on, present: { ...on.present, dhcp: [section('dnsmasq', 'cfg01', settings)] } };
    const off = save({ ...data.form, serveDns: false }, data);
    assert.equal(off.present.dhcp[0]?.['localservice'], settings.localservice === '0' ? '1' : 'yes');
    assert.equal(off.present.dhcp[0]['mf_ts_localservice'], undefined);
  }
});

test('DNS follows its own dnsmasq instance across a reorder and remembers a manual change through the next save', () => {
  const on = router({ serveDns: true });
  const other = section('dnsmasq', 'guest', { domain: 'guest', localservice: '1' });
  const home = section('dnsmasq', 'cfg01', { domain: 'lan', localservice: 'yes', mf_ts_localservice: '0' });
  const reordered = { ...on, present: { ...on.present, dhcp: [other, home] } };
  const edited = save({ ...on.form, hostname: 'kitchen' }, reordered);
  assert.deepEqual(edited.present.dhcp[0], other);
  assert.equal(edited.present.dhcp[1]?.['localservice'], '0');
  const off = save({ ...edited.form, serveDns: false }, edited);
  assert.deepEqual(off.present.dhcp, [other, section('dnsmasq', 'cfg01', { domain: 'lan', localservice: 'yes' })]);
});
