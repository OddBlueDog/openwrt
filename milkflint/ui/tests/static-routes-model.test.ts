// Static routes as LuCI's Routing page keeps them: read whichever way LuCI
// wrote them, saved as it saves them, and with what the page doesn't edit
// kept.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  enabledChanges,
  type RouteForm,
  routeChanges,
  routeForm,
  routeFormSchema,
  routesOf,
} from '../src/features/static-routes/model.ts';
import { formErrors } from '../src/lib/form/errors.ts';
import { applied, section } from './uci-fixture.ts';

const network = [
  section('interface', 'lan', { proto: 'static' }),
  section('interface', 'wan', { proto: 'dhcp' }),
  // LuCI's older pages: the netmask apart
  section('route', 'cfg01', { interface: 'lan', target: '10.98.0.0', netmask: '255.255.0.0', gateway: '192.168.1.50' }),
  section('route6', 'cfg02', { interface: 'lan', target: 'fd99::/64', type: 'unreachable', disabled: '1' }),
  // a bare address: a route to it alone
  section('route', 'cfg03', { interface: 'wan', target: '198.51.100.7' }),
  // Send through a VPN's route into its table
  section('route', 'wg_out_default', { interface: 'wg_out', target: '0.0.0.0/0', table: '2100' }),
];

test('routes read as LuCI shows them: the netmask folded into the network, a bare address as /32', () => {
  const routes = routesOf(network);
  assert.deepEqual(
    routes.map((r) => [r.section, r.family, r.target, r.enabled, r.vpn]),
    [
      ['cfg01', 'ipv4', '10.98.0.0/16', true, false],
      ['cfg03', 'ipv4', '198.51.100.7/32', true, false],
      ['wg_out_default', 'ipv4', '0.0.0.0/0', true, true],
      ['cfg02', 'ipv6', 'fd99::/64', false, false],
    ],
  );
  // what the page doesn't edit is said, and the netmask isn't (it's in the network)
  assert.deepEqual(routes.find((r) => r.section === 'cfg02')?.others, ['type unreachable']);
  assert.deepEqual(routes.find((r) => r.section === 'cfg01')?.others, []);
});

test('a route6 with its prefix length in netmask reads as LuCI shows it', () => {
  const route = section('route6', 'cfg09', { interface: 'lan', target: 'fd42::', netmask: '48' });
  assert.equal(routesOf([route])[0]?.target, 'fd42::/48');
});

test('a route only the VPN page names is its: a route of yours on a tunnel stays yours', () => {
  const mine = section('route', 'cfg09', { interface: 'wg_out', target: '10.8.0.0/24' });
  assert.equal(routesOf([mine])[0]?.vpn, false);
});

test('a new route is an unnamed section with only what was filled in', () => {
  const f: RouteForm = { ...routeForm(undefined, 'ipv6', 'lan'), target: 'fd00:20::/64', gateway: 'fd00::2' };
  assert.deepEqual(routeChanges(f, undefined, network), [
    { op: 'add', config: 'network', type: 'route6', values: { interface: 'lan', target: 'fd00:20::/64', gateway: 'fd00::2' } },
  ]);
});

test('one address on its own is saved with its prefix, as LuCI writes it', () => {
  const f: RouteForm = { ...routeForm(undefined, 'ipv4', 'wan'), target: '198.51.100.9' };
  assert.deepEqual(routeChanges(f, undefined, network), [
    { op: 'add', config: 'network', type: 'route', values: { interface: 'wan', target: '198.51.100.9/32' } },
  ]);
  const v6: RouteForm = { ...routeForm(undefined, 'ipv6', 'lan'), target: 'fd00::9' };
  assert.equal((routeChanges(v6, undefined, network)[0] as { values: Record<string, string> }).values['target'], 'fd00::9/128');
});

test('saving an old-style route writes the network as LuCI does, and keeps what the page does not edit', () => {
  const route = routesOf(network).find((r) => r.section === 'cfg01');
  assert.ok(route);
  const f = { ...routeForm(route, 'ipv4', 'lan'), metric: '10' };
  const after = applied({ network }, routeChanges(f, route, network))['network']?.find((s) => s['.name'] === 'cfg01');
  assert.deepEqual(after, {
    '.type': 'route',
    '.name': 'cfg01',
    interface: 'lan',
    target: '10.98.0.0/16',
    gateway: '192.168.1.50',
    metric: '10',
  });
  // the IPv6 route's type stays when it's turned on
  const v6 = routesOf(network).find((r) => r.section === 'cfg02');
  assert.ok(v6);
  assert.deepEqual(enabledChanges(v6, true, network), [
    { op: 'unset', config: 'network', section: 'cfg02', options: ['disabled'] },
  ]);
});

test('the form checks each address against the family, and the interface against the list', () => {
  const schema = routeFormSchema(['lan', 'wan']);
  const base = routeForm(undefined, 'ipv4', 'lan');
  assert.deepEqual(formErrors(schema, { ...base, target: '10.0.20.0/24', gateway: '192.168.1.2' }), {});
  assert.deepEqual(formErrors(schema, { ...base, target: '10.0.20.5' }), {});
  assert.deepEqual(Object.keys(formErrors(schema, { ...base, target: '10.0.20.0/33' })), ['target']);
  assert.deepEqual(Object.keys(formErrors(schema, { ...base, target: 'fd00::/64' })), ['target']);
  assert.deepEqual(Object.keys(formErrors(schema, { ...base, target: '10.0.0.0/8', gateway: 'fd00::2' })), ['gateway']);
  assert.deepEqual(Object.keys(formErrors(schema, { ...base, target: '10.0.0.0/8', interface: 'guest' })), ['interface']);
  assert.deepEqual(Object.keys(formErrors(schema, { ...base, target: '10.0.0.0/8', metric: '-1', table: '1 2' })), [
    'metric',
    'table',
  ]);
  for (const [metric, table] of [
    ['010', ''],
    ['', '0100'],
    ['', '0'],
    ['4294967296', ''],
  ]) {
    assert.equal(
      Object.keys(formErrors(schema, { ...base, target: '10.0.0.0/8', metric, table })).length,
      1,
      `${metric}/${table}`,
    );
  }
  assert.deepEqual(formErrors(schema, { ...base, target: '10.0.0.0/8', metric: '0', table: '100' }), {});
  // no leading zeros: netifd would read /024 as octal, and refuse 10.0.020.0
  for (const target of ['10.0.20.0/024', '10.0.20.0/08', '10.0.020.0/24', '010.0.20.0']) {
    assert.deepEqual(Object.keys(formErrors(schema, { ...base, target })), ['target'], target);
  }
  // a blackhole on loopback, as LuCI offers it
  assert.deepEqual(
    formErrors(routeFormSchema(['loopback', 'lan']), { ...base, target: '10.66.0.0/16', interface: 'loopback' }),
    {},
  );
  const v6 = routeForm(undefined, 'ipv6', 'lan');
  assert.deepEqual(formErrors(schema, { ...v6, target: '2001:db8::/32', gateway: 'fe80::1', table: 'main' }), {});
  assert.deepEqual(Object.keys(formErrors(schema, { ...v6, target: '2001:db8::/129' })), ['target']);
});
