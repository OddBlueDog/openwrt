import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  candidates,
  changes,
  readPlan,
  newLine,
  lineError,
  planError,
  ruleError,
  schema,
  type Config,
  type Plan,
  type WanRule,
} from '@/features/multi-wan/model';
import { routeForm, routeFormSchema } from '@/features/static-routes/model';
import { activated } from '@/features/multi-wan/api';
import { vlanDataOf } from '@/features/vlans/api';
import { applied, section } from './uci-fixture.ts';
import { list, str } from '@/lib/api/uci';

const config = (): Config => ({
  network: [
    section('interface', 'lan', { device: 'br-lan' }),
    section('device', 'bridge', { type: 'bridge', name: 'br-lan', ports: ['lan1', 'lan2'] }),
    section('interface', 'wan', { device: 'eth1', proto: 'dhcp', metric: '17' }),
    section('interface', 'wan6', { proto: 'dhcpv6' }),
    section('interface', 'usb', { proto: 'qmi' }),
  ],
  firewall: [section('zone', 'outside', { name: 'wan', network: ['wan', 'wan6', 'usb'] })],
  ports: ['lan1', 'lan2'].map((device) => ({ role: 'lan', device })),
  mwan3: [section('globals', 'globals', { enabled: '0', mmx_mask: '0x3F00' })],
});
const plan: Plan = {
  enabled: true,
  strategy: 'backup',
  links: [newLine('wan', 'ipv4'), newLine('mfwan_lan2', 'ipv4', 'lan2')],
  rules: [],
};
const rule: WanRule = {
  family: 'ipv4',
  link: 'wan',
  source: '192.168.1.12',
  destination: '',
  proto: 'tcp',
  port: '8000-8100',
  sticky: true,
  fallback: true,
};
function save(c: Config, p: Plan): Config {
  const result = applied({ network: c.network, firewall: c.firewall, mwan3: c.mwan3 }, changes(p, c));
  return { ...c, ...result };
}
test('Failover takes an unused LAN port out of the bridge, puts it in WAN and restores original metrics on disable', () => {
  const c = config();
  assert.deepEqual(
    candidates(c).map((l) => l.name),
    ['wan', 'wan6', 'usb', 'mfwan_lan1', 'mfwan_lan2'],
  );
  const on = save(c, plan);
  assert.deepEqual(readPlan(on), plan);
  assert.deepEqual(list(on.network[1], 'ports'), ['lan1']);
  assert.equal(str(on.network.at(-1), 'proto'), 'dhcp');
  assert.equal(str(on.network.at(-1), 'metric'), '20');
  assert.ok(list(on.firewall[0], 'network').includes('mfwan_lan2'));
  assert.equal(
    str(
      on.mwan3.find((s) => s['.name'] === 'mf_m1'),
      'metric',
    ),
    '2',
  );
  const off = save(on, { ...plan, enabled: false });
  assert.deepEqual(off.network, c.network);
  assert.deepEqual(off.firewall, c.firewall);
  assert.deepEqual(readPlan(off), { ...plan, enabled: false });
});
test('a route pinned to a secondary port keeps its WAN interface when Multi-WAN stops', () => {
  for (const type of ['route', 'route6']) {
    const on = save(config(), plan);
    on.network.push(section(type, 'office', { interface: 'mfwan_lan2', target: type === 'route' ? '10.0.0.0/8' : 'fd00::/64' }));
    const off = save(on, { ...plan, enabled: false });
    const wan = off.network.find((s) => s['.name'] === 'mfwan_lan2');
    assert.equal(str(wan, 'device'), 'lan2');
    assert.equal(str(wan, 'mf_managed'), undefined);
    assert.deepEqual(list(off.network[1], 'ports'), ['lan1']);
    assert.ok(list(off.firewall[0], 'network').includes('mfwan_lan2'));
    assert.deepEqual(changes(readPlan(off), off), []);
  }
});

test('Load balance, custom priority, both address families and first-match policy order round-trip', () => {
  const p: Plan = {
    ...plan,
    strategy: 'balance',
    links: [...plan.links, { ...newLine('usb', 'ipv4'), weight: '3', tier: '2' }, newLine('wan6', 'ipv6')],
  };
  const on = save(config(), p);
  assert.equal(
    str(
      on.mwan3.find((s) => s['.name'] === 'mf_m2'),
      'metric',
    ),
    '1',
  );
  const custom: Plan = { ...p, strategy: 'custom', rules: [rule, { ...rule, link: 'usb', fallback: false }] };
  const edited = save(on, custom);
  assert.deepEqual(readPlan(edited), custom);
  assert.equal(
    str(
      edited.mwan3.find((s) => s['.name'] === 'mf_m2'),
      'metric',
    ),
    '2',
  );
  assert.equal(
    str(
      edited.mwan3.find((s) => s['.name'] === 'mf_m2'),
      'weight',
    ),
    '3',
  );
  assert.deepEqual(
    edited.mwan3.filter((s) => s['.type'] === 'rule').map((s) => s['.name']),
    ['mf_rule0', 'mf_rule1', 'mf_default_ipv4', 'mf_default_ipv6'],
  );
  assert.deepEqual(
    list(
      edited.mwan3.find((s) => s['.name'] === 'mf_p1'),
      'use_member',
    ),
    ['mf_r1m2'],
  );
  assert.deepEqual(save(edited, custom), edited);
});
test('Reject an incomplete or mismatched plan and protect external setup and VLAN membership', () => {
  const c = config();
  assert.notEqual(planError({ ...plan, links: [newLine('wan', 'ipv4'), newLine('wan6', 'ipv6')] }, c), undefined);
  assert.notEqual(planError({ ...plan, links: [...plan.links, newLine('mfwan_lan1', 'ipv4', 'lan1')] }, c), undefined);
  assert.notEqual(ruleError({ ...rule, source: '192.168.1.999' }, plan.links), undefined);
  assert.notEqual(ruleError({ ...rule, port: '99999' }, plan.links), undefined);
  assert.notEqual(ruleError({ ...rule, family: 'ipv6' }, plan.links), undefined);
  assert.notEqual(lineError({ ...newLine('usb', 'ipv4'), reliability: '3' }), undefined);
  assert.notEqual(lineError({ ...newLine('usb', 'ipv4'), targets: 'example.net' }), undefined);
  c.network.push(section('bridge-vlan', 'tagged', { device: 'br-lan', vlan: '5' }));
  assert.equal(
    candidates(c).some((l) => l.port !== ''),
    false,
  );
  assert.throws(() => changes(plan, c), /missing link/);
  c.mwan3.push(section('policy', 'custom'));
  assert.throws(() => changes(plan, c), /outside/);
});

test('Multi-WAN follows the primary firewall zone and leaves VPN routing alone', () => {
  const c = config();
  c.firewall = [
    section('zone', 'outside', { name: 'internet', network: ['wan', 'wan6'], masq: '1' }),
    section('zone', 'vpn', { name: 'wg_out', network: ['wg_out'] }),
  ];
  c.network.push(
    section('rule', 'wg_out_via', { priority: '1001', lookup: '2100', mark: '0x10000000/0xf0000000' }),
    section('interface', 'wg_out', { proto: 'wireguard', mf_managed: '1' }),
  );
  const on = save(c, plan);
  assert.deepEqual(list(on.firewall[0], 'network'), ['wan', 'wan6', 'mfwan_lan2']);
  assert.deepEqual(save(on, { ...plan, enabled: false }).network, c.network);
  for (const opts of [{ priority: '6001' }, { lookup: '30002' }]) {
    assert.match(planError(plan, { ...c, network: [...c.network, section('rule', 'taken', opts)] }) ?? '', /conflict/);
  }
  assert.throws(
    () => save({ ...c, firewall: [section('zone', 'same', { name: 'same', network: ['lan', 'wan'] })] }, plan),
    /missing/,
  );
  assert.throws(() => save(c, { ...plan, links: [newLine('wan', 'ipv4'), newLine('wan6', 'ipv4')] }), /IPv6/i);
});
test('A WAN socket cannot become a VLAN port and never rejoins a changed bridge on disable', () => {
  const c = config();
  const on = save(c, plan);
  const data = vlanDataOf({ ...on, builtin: c.ports, dhcp: [], wireless: [], milkflint: [], interfaces: [] });
  assert.deepEqual(
    data.l2.ports.map((p) => p.device),
    ['lan1'],
  );
  on.network.push(section('bridge-vlan', 'tagged', { device: 'br-lan', vlan: '2', ports: ['lan1:u*'] }));
  assert.deepEqual(changes(plan, on), []);
  const off = save({ ...on, ports: [] }, { ...plan, enabled: false });
  assert.deepEqual(list(off.network[1], 'ports'), ['lan1']);
  assert.deepEqual(off.firewall, c.firewall);
  c.network.push(section('interface', 'manual', { device: 'lan2.100' }));
  assert.throws(() => save(c, plan), /missing/);
});
// mfwan_lan2 as Multi-WAN made it, then changed in LuCI
const edited = (values: Record<string, string>, over: Partial<Config> = {}): Config => {
  const on = save(config(), plan);
  const { network = [] } = applied({ network: on.network }, [{ op: 'set', config: 'network', section: 'mfwan_lan2', values }]);
  return { ...on, network, ...over };
};
const own: Plan = { ...plan, links: [newLine('wan', 'ipv4'), newLine('mfwan_lan2', 'ipv4')] };

test('a port’s interface edited in LuCI stays a link, and is the user’s own from the next save', () => {
  const vlan = section('device', 'vlan35', { type: '8021q', ifname: 'lan2', vid: '35', name: 'lan2.35' });
  for (const [values, extra] of [
    [{ device: 'lan2.35' }, []],
    [{ device: 'lan2.35' }, [vlan]],
    [{ device: 'lan2.35' }, [section('bridge-vlan', 'tagged', { device: 'br-lan', vlan: '5' })]],
    [{ proto: 'pppoe' }, []],
    [{ proto: 'static' }, []],
    [{ device: 'lan2.35', proto: 'pppoe' }, []],
  ] as const) {
    const c = edited(values);
    c.network.push(...extra);
    const what = JSON.stringify([values, extra]);
    // once, and not as a spare port too
    assert.deepEqual(
      candidates(c)
        .filter((l) => l.name === 'mfwan_lan2')
        .map((l) => l.port),
      [''],
      what,
    );
    assert.deepEqual(readPlan(c), own, what);
    assert.equal(planError(own, c), undefined, what);
    const saved = save(c, own);
    const link = saved.network.find((s) => s['.name'] === 'mfwan_lan2');
    assert.deepEqual(
      ['mf_managed', 'mf_bridge', 'mf_metric', 'metric'].map((o) => str(link, o)),
      [undefined, undefined, '20', '20'],
      what,
    );
    assert.equal(
      str(
        saved.mwan3.find((s) => s['.name'] === 'mfwan_lan2'),
        'mf_port',
      ),
      undefined,
      what,
    );
    assert.deepEqual(changes(own, saved), [], what);
  }
});

test('turning Multi-WAN off, or taking the link out, leaves an edited interface where it is', () => {
  const c = edited({ device: 'lan2.35' });
  const kept = (s: Config): void => {
    assert.equal(
      str(
        s.network.find((n) => n['.name'] === 'mfwan_lan2'),
        'device',
      ),
      'lan2.35',
    );
    assert.deepEqual(list(s.network[1], 'ports'), ['lan1']);
    assert.ok(list(s.firewall[0], 'network').includes('mfwan_lan2'));
  };
  for (const before of [c, save(c, own)]) {
    const off = save(before, { ...own, enabled: false });
    kept(off);
    assert.deepEqual(readPlan(off), { ...own, enabled: false });
    assert.deepEqual(readPlan(save(off, own)), own);
    const without = save(before, { ...own, links: [newLine('wan', 'ipv4'), newLine('usb', 'ipv4')] });
    kept(without);
    assert.equal(
      without.mwan3.some((s) => s['.name'] === 'mfwan_lan2'),
      false,
    );
  }
  // put back as Multi-WAN made it, it's a port of Multi-WAN's again
  assert.deepEqual(readPlan(edited({})), plan);
});

test('an edited interface that can’t be a link is still reported', () => {
  for (const values of [{ disabled: '1' }, { defaultroute: '0' }, { proto: 'none' }]) {
    const c = edited({ device: 'lan2.35', ...values });
    assert.match(planError(readPlan(c), c) ?? '', /missing link mfwan_lan2/, JSON.stringify(values));
  }
  const unzoned = edited({ device: 'lan2.35' }, { firewall: config().firewall });
  assert.match(planError(readPlan(unzoned), unzoned) ?? '', /missing link mfwan_lan2/);
  const v6 = edited({ proto: 'dhcpv6' });
  assert.match(planError(readPlan(v6), v6) ?? '', /IPV6/);
  // an interface another page keeps is no link, whatever its zone
  const c = config();
  c.network.push(section('interface', 'tunnel', { proto: 'dhcp', mf_managed: '1' }));
  c.firewall = [section('zone', 'outside', { name: 'wan', network: ['wan', 'tunnel'] })];
  assert.deepEqual(
    candidates(c).flatMap((l) => (l.port === '' ? [l.name] : [])),
    ['wan'],
  );
});

test('Confirmation requires active monitors and installed rules but accepts a disconnected modem', () => {
  const up = {
    running: true,
    up: true,
    tracking: 'active',
    status: 'online',
    track_ip: ['1.1.1.1', '8.8.8.8'].map((ip) => ({ ip, status: 'up' })),
  };
  const interfaces = { wan: up, mfwan_lan2: { ...up, running: false, up: false, tracking: 'paused' } };
  assert.equal(activated(plan, { interfaces, installed: { ipv4: 1 } }), true);
  assert.equal(activated(plan, { interfaces, installed: {} }), false);
  assert.equal(activated({ ...plan, rules: [rule] }, { interfaces, installed: { ipv4: 1 } }), false);
  assert.equal(activated(plan, { interfaces: { ...interfaces, wan: { ...up, running: false } }, installed: { ipv4: 1 } }), false);
});

test('the form rejects unsafe monitor settings and accepts the supported limits', () => {
  const base = newLine('wan', 'ipv4');
  for (const invalid of [
    { targets: '1.1.1.1, 1.1.1.1' },
    { targets: '::1' },
    { targets: ' ' },
    { interval: '0' },
    { interval: '3601' },
    { timeout: '6' },
    { interval: '90', timeout: '61' },
    { up: '0' },
    { down: '101' },
    { weight: '1.5' },
    { tier: '256' },
    { reliability: '0' },
  ])
    assert.notEqual(lineError({ ...base, ...invalid }), undefined, JSON.stringify(invalid));
  const valid = {
    ...base,
    targets: '1.1.1.1, 8.8.8.8',
    reliability: '2',
    interval: '3600',
    timeout: '60',
    up: '100',
    down: '100',
    tier: '255',
    weight: '1000',
  };
  const form = schema(config());
  const draft = { ...plan, links: [valid, newLine('usb', 'ipv4')] };
  assert.ok(form.safeParse(draft).success);
  assert.equal(form.safeParse({ ...draft, links: [valid, valid] }).success, false);
  for (const bad of [{ link: 'gone' }, { proto: 'all' }, { proto: 'all', source: '', port: '' }]) {
    const result = form.safeParse({ ...draft, rules: [{ ...rule, ...bad }] });
    assert.ok(!result.success);
    assert.match(result.error.issues[0]?.message ?? '', /Rule 1/);
  }
});

test('IPv6 failover is independent of IPv4 and a strict policy has no fallback member', () => {
  const c = config();
  c.network.push(section('interface', 'usb6', { proto: 'dhcpv6' }));
  c.firewall = [section('zone', 'outside', { name: 'wan', network: ['wan', 'wan6', 'usb', 'usb6'] })];
  const links = [newLine('wan', 'ipv4'), newLine('wan6', 'ipv6'), newLine('usb', 'ipv4'), newLine('usb6', 'ipv6')];
  const v6: WanRule = {
    ...rule,
    family: 'ipv6',
    link: 'usb6',
    source: '2001:db8::/64',
    destination: '2001:db8:1::1',
    proto: 'udp',
    fallback: false,
  };
  const on = save(c, { ...plan, links, rules: [v6] });
  const get = (name: string) => on.mwan3.find((s) => s['.name'] === name);
  assert.deepEqual(list(get('mf_ipv6'), 'use_member'), ['mf_m1', 'mf_m3']);
  assert.deepEqual(list(get('mf_ipv4'), 'use_member'), ['mf_m0', 'mf_m2']);
  assert.deepEqual(
    [0, 1, 2, 3].map((i) => str(get('mf_m' + String(i)), 'metric')),
    ['1', '1', '2', '2'],
  );
  assert.deepEqual(list(get('mf_p0'), 'use_member'), ['mf_r0m3']);
  assert.equal(str(get('mf_p0'), 'last_resort'), 'unreachable');
  // everything else still tries the usual route when no link answers its pings
  assert.equal(str(get('mf_ipv4'), 'last_resort'), 'default');
  assert.equal(str(get('mf_rule0'), 'dest_port'), '8000:8100');
  assert.equal(str(get('mf_default_ipv6'), 'dest_ip'), '::/0');
  assert.deepEqual(readPlan(on).rules, [v6]);
  assert.deepEqual(save(on, { ...plan, links, rules: [] }), save(c, { ...plan, links, rules: [] }));
});

test('replacing a hardware backup with a mobile WAN returns the port and eventually restores all route metrics', () => {
  const c = config();
  const active = save(c, plan);
  const draft = { ...plan, links: [newLine('usb', 'ipv4'), newLine('wan', 'ipv4')] };
  const mobile = save(active, draft);
  assert.deepEqual(mobile.firewall, c.firewall);
  assert.deepEqual(list(mobile.network[1], 'ports'), ['lan1', 'lan2']);
  assert.equal(
    mobile.network.some((s) => s['.name'] === 'mfwan_lan2'),
    false,
  );
  assert.equal(
    str(
      mobile.network.find((s) => s['.name'] === 'wan'),
      'metric',
    ),
    '20',
  );
  assert.deepEqual(changes(draft, mobile), []);
  assert.deepEqual(save(mobile, { ...draft, enabled: false }).network, c.network);
});

test('static routes and Multi-WAN reject table collisions whichever is configured first', () => {
  const c = config();
  const on = save(c, plan);
  const form = routeFormSchema(['lan'], on.network);
  const draft = { ...routeForm(undefined, 'ipv4', 'lan'), target: '192.168.99.0/24' };
  for (const table of ['30001', '30002']) {
    assert.equal(form.safeParse({ ...draft, table }).success, false);
    assert.throws(() => changes(plan, { ...c, network: [...c.network, section('route', 'manual', { table })] }), /conflict/);
  }
  for (const table of ['42', '30000', '30003']) assert.ok(form.safeParse({ ...draft, table }).success);
  assert.ok(routeFormSchema(['lan'], c.network).safeParse({ ...draft, table: '30001' }).success);
});

test('a port already assigned to another zone, a private routing table or a custom mark mask blocks activation', () => {
  const c = config();
  assert.throws(
    () => changes(plan, { ...c, firewall: [...c.firewall, section('zone', 'guest', { device: ['lan2'] })] }),
    /already in use/,
  );
  assert.throws(() => changes(plan, { ...c, mwan3: [section('globals', 'globals', { mmx_mask: '0xf0000000' })] }), /outside/);
  const network =
    applied({ network: c.network }, [{ op: 'set', config: 'network', section: 'wan', values: { ip4table: '42' } }])['network'] ??
    [];
  assert.throws(() => changes(plan, { ...c, network }), /separate routing table/);
});

test('releasing a LAN port restores canonical board order on br-lan and updates DDNS services referencing it', () => {
  const base = config();
  const fivePorts = ['lan1', 'lan2', 'lan3', 'lan4', 'lan5'];
  const c: Config = {
    ...base,
    ports: [{ role: 'wan', device: 'eth1' }, ...fivePorts.map((device) => ({ role: 'lan', device }))],
    network: base.network.map((s) =>
      s['.name'] === 'bridge' ? section('device', 'bridge', { name: 'br-lan', type: 'bridge', ports: [...fivePorts] }) : s,
    ),
    ddns: [
      section('service', 'pinned_bak', {
        enabled: '1',
        ip_source: 'network',
        interface: 'mfwan_lan2',
        ip_network: 'mfwan_lan2',
      }),
      section('service', 'web_follow', {
        enabled: '1',
        ip_source: 'web',
        interface: 'mfwan_lan2',
      }),
    ],
  };
  const on = save(c, plan);
  assert.deepEqual(
    list(
      on.network.find((s) => s['.name'] === 'bridge'),
      'ports',
    ),
    ['lan1', 'lan3', 'lan4', 'lan5'],
  );
  const offOps = changes({ ...plan, enabled: false }, on);
  const off = applied({ network: on.network, firewall: on.firewall, mwan3: on.mwan3, ddns: on.ddns ?? [] }, offOps);
  // lan2 returned in canonical board position, not appended at the end
  assert.deepEqual(
    list(
      off['network']?.find((s) => s['.name'] === 'bridge'),
      'ports',
    ),
    fivePorts,
  );
  // pinned DDNS disabled and repointed to wan; web DDNS kept enabled and repointed to wan
  const pinned = off['ddns']?.find((s) => s['.name'] === 'pinned_bak');
  const web = off['ddns']?.find((s) => s['.name'] === 'web_follow');
  assert.equal(str(pinned, 'enabled'), '0');
  assert.equal(str(pinned, 'interface'), 'wan');
  assert.equal(str(pinned, 'ip_network'), 'wan');
  assert.equal(str(web, 'enabled'), '1');
  assert.equal(str(web, 'interface'), 'wan');
});
