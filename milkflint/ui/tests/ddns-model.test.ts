import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  type Connections,
  connectionsOf,
  type DdnsForm,
  ddnsFormSchema,
  type DdnsStatus,
  emptyForm,
  entriesFrom,
  entryState,
  followsLinks,
  formOf,
  isMissingInterface,
  linkOptions,
  moreSettingsSummary,
  newSectionName,
  normaliseDuckSubdomain,
  providerLabel,
  resolvedHostname,
  splitCloudflareDomain,
  toDeleteChanges,
  toSaveChanges,
  toToggleChanges,
  wanSummary,
} from '@/features/ddns/model';
import { changes, newLine, type Config, type Plan } from '@/features/multi-wan/model';
import type { NetworkInterface } from '@/lib/api/network';
import { type Change, type Section, str } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';
import { applied, section as uciSection } from './uci-fixture.ts';
import {
  allUplinksDown,
  customPriorityDualWan,
  invertedDualWan,
  ipv6UnderIpv4OnlyMultiWan,
  softFailoverDualWan,
} from './uplink-fixture.ts';

const section = (name: string, opts: Record<string, string>, type = 'service'): Section => ({
  '.type': type,
  '.name': name,
  ...opts,
});

/** One connection, no Multi-WAN. */
const alone: Connections = { links: [{ name: 'wan', family: 'ipv4' }], shared: [] };
/** Multi-WAN failing over between the WAN port and one on LAN 2. */
const failover: Connections = { links: [...alone.links, { name: 'mfwan_lan2', family: 'ipv4' }], shared: [] };

test('duckdns subdomain normalisation strips trailing domain and whitespace', () => {
  assert.equal(normaliseDuckSubdomain(' myhome '), 'myhome');
  assert.equal(normaliseDuckSubdomain('MyHome.duckdns.org'), 'myhome');
  assert.equal(normaliseDuckSubdomain('my-home.duckdns.org.'), 'my-home');
});

test('cloudflare domain splitting handles subdomain, apex, and plain zone', () => {
  assert.deepEqual(splitCloudflareDomain('home@example.com', 'home.example.com'), {
    zone: 'example.com',
    subdomain: 'home',
  });
  assert.deepEqual(splitCloudflareDomain('@example.com', 'example.com'), {
    zone: 'example.com',
    subdomain: '',
  });
  assert.deepEqual(splitCloudflareDomain('vpn.home@example.co.uk', 'vpn.home.example.co.uk'), {
    zone: 'example.co.uk',
    subdomain: 'vpn.home',
  });
  assert.deepEqual(splitCloudflareDomain('example.com', 'home.example.com'), {
    zone: 'example.com',
    subdomain: 'home',
  });
});

test('entriesFrom skips global section and recognises all five provider kinds', () => {
  const sections: Section[] = [
    section('global', { ddns_loglines: '250' }, 'ddns'),
    section('desec_home', {
      enabled: '1',
      service_name: 'desec.io',
      lookup_host: 'home.dedyn.io',
      domain: 'home.dedyn.io',
      username: 'home.dedyn.io',
      password: 'tok-desec',
    }),
    section('duck_home', {
      enabled: '0',
      service_name: 'duckdns.org',
      lookup_host: 'myhome.duckdns.org',
      domain: 'myhome',
      password: 'tok-duck',
    }),
    section('dynu_home', {
      enabled: '1',
      service_name: 'dynu.com',
      lookup_host: 'home.freeddns.org',
      domain: 'home.freeddns.org',
      username: 'alice',
      password: 'secret',
    }),
    section('cf_home', {
      enabled: '1',
      service_name: 'cloudflare.com-v4',
      lookup_host: 'home.example.com',
      domain: 'home@example.com',
      username: 'Bearer',
      password: 'cf-tok',
      use_ipv6: '1',
    }),
    section('custom_url', {
      enabled: '1',
      update_url: 'https://ddns.example.net/update?host=[DOMAIN]&ip=[IP]',
      lookup_host: 'router.example.net',
      domain: 'router.example.net',
      ip_source: 'web',
    }),
    section('other_svc', {
      enabled: '0',
      service_name: 'dynv6.com',
      lookup_host: 'box.dynv6.net',
      domain: 'box.dynv6.net',
      password: 'v6-tok',
    }),
  ];

  const entries = entriesFrom(sections);
  assert.equal(entries.length, 6);
  const [desec, duck, dynu, cf, customUrl, otherSvc] = entries;
  assert.ok(desec !== undefined);
  assert.ok(duck !== undefined);
  assert.ok(dynu !== undefined);
  assert.ok(cf !== undefined);
  assert.ok(customUrl !== undefined);
  assert.ok(otherSvc !== undefined);

  assert.equal(desec.provider, 'desec');
  assert.equal(desec.hostname, 'home.dedyn.io');
  assert.equal(duck.provider, 'duckdns');
  assert.equal(duck.duckSubdomain, 'myhome');
  assert.equal(duck.hostname, 'myhome.duckdns.org');
  assert.equal(dynu.provider, 'dynu');
  assert.equal(dynu.username, 'alice');
  assert.equal(cf.provider, 'cloudflare');
  assert.equal(cf.cfZone, 'example.com');
  assert.equal(cf.cfSubdomain, 'home');
  assert.equal(cf.ipVersion, 'ipv6');
  assert.equal(cf.cfAuthEmail, '');
  assert.equal(customUrl.provider, 'custom');
  assert.equal(customUrl.customMode, 'url');
  assert.equal(customUrl.ipSource, 'web');
  assert.equal(providerLabel(customUrl), 'Custom URL');
  assert.equal(otherSvc.provider, 'custom');
  assert.equal(otherSvc.customMode, 'service');
  assert.equal(providerLabel(otherSvc), 'dynv6.com');
});

test('toSaveChanges writes exact ddns-scripts UCI options for each provider', () => {
  const desec = { ...emptyForm('desec'), hostname: 'home.dedyn.io', password: 'secret-token' };
  const desecAdd = toSaveChanges(desec, undefined, []);
  assert.equal(desecAdd.length, 1);
  assert.deepEqual(desecAdd[0], {
    op: 'add',
    config: 'ddns',
    type: 'service',
    name: 'desec_home',
    values: {
      enabled: '1',
      service_name: 'desec.io',
      lookup_host: 'home.dedyn.io',
      domain: 'home.dedyn.io',
      username: 'home.dedyn.io',
      password: 'secret-token',
      use_ipv6: '0',
      interface: 'wan',
      ip_source: 'network',
      ip_network: 'wan',
      check_interval: '10',
      check_unit: 'minutes',
      force_interval: '72',
      force_unit: 'hours',
      use_https: '1',
    },
  });

  // DuckDNS: bare subdomain in domain, full FQDN in lookup_host, no username
  const duck = { ...emptyForm('duckdns'), duckSubdomain: 'MyHome.duckdns.org', password: 'duck-token' };
  const duckFirst = toSaveChanges(duck, undefined, [])[0];
  assert.ok(duckFirst?.op === 'add');
  assert.equal(duckFirst.name, 'duckdns_myhome');
  assert.equal(duckFirst.values['service_name'], 'duckdns.org');
  assert.equal(duckFirst.values['domain'], 'myhome');
  assert.equal(duckFirst.values['lookup_host'], 'myhome.duckdns.org');
  assert.equal(duckFirst.values['password'], 'duck-token');
  assert.equal(duckFirst.values['username'], undefined);

  // Cloudflare subdomain + Bearer token
  const cf = { ...emptyForm('cloudflare'), cfZone: 'example.com', cfSubdomain: 'vpn', password: 'cf-api-token' };
  const cfFirst = toSaveChanges(cf, undefined, [])[0];
  assert.ok(cfFirst?.op === 'add');
  assert.equal(cfFirst.values['service_name'], 'cloudflare.com-v4');
  assert.equal(cfFirst.values['domain'], 'vpn@example.com');
  assert.equal(cfFirst.values['lookup_host'], 'vpn.example.com');
  assert.equal(cfFirst.values['username'], 'Bearer');
  assert.equal(cfFirst.values['password'], 'cf-api-token');

  // Cloudflare apex domain (empty subdomain)
  const cfApex = { ...emptyForm('cloudflare'), cfZone: 'example.com', cfSubdomain: '', password: 'cf-api-token' };
  const cfApexFirst = toSaveChanges(cfApex, undefined, [])[0];
  assert.ok(cfApexFirst?.op === 'add');
  assert.equal(cfApexFirst.values['domain'], '@example.com');
  assert.equal(cfApexFirst.values['lookup_host'], 'example.com');

  // Custom URL with web IP source omits ip_network
  const custom = {
    ...emptyForm('custom'),
    customMode: 'url' as const,
    hostname: 'home.example.org',
    updateUrl: 'https://example.org/nic/update?host=[DOMAIN]&ip=[IP]',
    ipSource: 'web' as const,
    useHttps: false,
  };
  const customFirst = toSaveChanges(custom, undefined, [])[0];
  assert.ok(customFirst?.op === 'add');
  assert.equal(customFirst.values['update_url'], 'https://example.org/nic/update?host=[DOMAIN]&ip=[IP]');
  assert.equal(customFirst.values['service_name'], undefined);
  assert.equal(customFirst.values['ip_source'], 'web');
  assert.equal(customFirst.values['ip_network'], undefined);
  assert.equal(customFirst.values['use_https'], '0');
});

test('editing preserves unknown LuCI options and unsets stale provider fields', () => {
  const existingSec = section('ddns_custom', {
    enabled: '1',
    update_url: 'https://old.example/update?ip=[IP]',
    lookup_host: 'old.example.com',
    domain: 'old.example.com',
    username: 'olduser',
    password: 'old',
    interface: 'wan',
    ip_source: 'network',
    ip_network: 'wan',
    use_ipv6: '0',
    check_interval: '10',
    check_unit: 'minutes',
    force_interval: '72',
    force_unit: 'hours',
    use_https: '1',
    dns_server: '1.1.1.1',
  });
  const entry = entriesFrom([existingSec])[0];
  assert.ok(entry !== undefined);
  assert.deepEqual(toSaveChanges(formOf(entry), entry, [existingSec]), []);

  const next = { ...formOf(entry), provider: 'duckdns' as const, duckSubdomain: 'homebox', password: 'new-token' };
  const changes = toSaveChanges(next, entry, [existingSec]);
  const set = changes.find((c) => c.op === 'set');
  const unset = changes.find((c) => c.op === 'unset');
  assert.ok(set !== undefined);
  assert.equal(set.values['service_name'], 'duckdns.org');
  assert.equal(set.values['domain'], 'homebox');
  assert.equal(set.values['lookup_host'], 'homebox.duckdns.org');
  assert.ok(unset !== undefined);
  assert.ok(unset.options.includes('update_url'));
  assert.ok(unset.options.includes('username'));
  assert.ok(!unset.options.includes('dns_server'));
});

test('multiple providers get unique section names', () => {
  const f = { ...emptyForm('duckdns'), duckSubdomain: 'home', password: 'tok' };
  const s1 = section('duckdns_home', {});
  const s2 = section('duckdns_home_2', {});
  assert.equal(newSectionName(f, []), 'duckdns_home');
  assert.equal(newSectionName(f, [s1]), 'duckdns_home_2');
  assert.equal(newSectionName(f, [s1, s2]), 'duckdns_home_3');
  assert.equal(newSectionName({ ...f, ipVersion: 'ipv6' }, [s1]), 'duckdns_home_v6');
});

test('schema validates each provider and intervals', () => {
  assert.deepEqual(formErrors(ddnsFormSchema, { ...emptyForm('desec'), hostname: 'home.dedyn.io', password: 'tok' }), {});
  assert.notEqual(
    formErrors(ddnsFormSchema, { ...emptyForm('desec'), hostname: 'not a host', password: '' })['hostname'],
    undefined,
  );
  assert.notEqual(
    formErrors(ddnsFormSchema, { ...emptyForm('duckdns'), duckSubdomain: 'bad_name!', password: 'x' })['duckSubdomain'],
    undefined,
  );
  assert.notEqual(
    formErrors(ddnsFormSchema, { ...emptyForm('dynu'), hostname: 'a.dynu.net', username: '', password: 'x' })['username'],
    undefined,
  );
  assert.notEqual(
    formErrors(ddnsFormSchema, { ...emptyForm('cloudflare'), cfZone: 'example.com', cfSubdomain: 'bad host', password: 't' })[
      'cfSubdomain'
    ],
    undefined,
  );
  assert.notEqual(
    formErrors(ddnsFormSchema, { ...emptyForm('custom'), customMode: 'url', hostname: 'a.example.com', updateUrl: 'ftp://bad' })[
      'updateUrl'
    ],
    undefined,
  );
  assert.notEqual(
    formErrors(ddnsFormSchema, { ...emptyForm('desec'), hostname: 'home.dedyn.io', password: 'tok', checkMinutes: '4' })[
      'checkMinutes'
    ],
    undefined,
  );
  assert.notEqual(
    formErrors(ddnsFormSchema, { ...emptyForm('desec'), hostname: 'home.dedyn.io', password: 'tok', forceHours: '0' })[
      'forceHours'
    ],
    undefined,
  );
  assert.equal(resolvedHostname({ ...emptyForm('cloudflare'), cfZone: 'example.com', cfSubdomain: 'vpn' }), 'vpn.example.com');
});

test('toggle, delete, runtime state, summary, and WAN classification', () => {
  const entry = entriesFrom([
    section('desec_home', { enabled: '1', service_name: 'desec.io', lookup_host: 'home.dedyn.io', password: 't' }),
  ])[0];
  assert.ok(entry !== undefined);
  assert.deepEqual(toToggleChanges(entry, false), [
    { op: 'set', config: 'ddns', section: 'desec_home', values: { enabled: '0' } },
  ]);
  assert.deepEqual(toDeleteChanges(entry), [{ op: 'delete', config: 'ddns', section: 'desec_home' }]);

  const status: DdnsStatus = {
    installed: true,
    now: 10_000,
    running: true,
    available_services: ['desec.io', 'duckdns.org'],
    services: {
      desec_home: { running: true, registered_ip: '203.0.113.10', last_update: 9_700, last_error: null },
    },
  };
  assert.deepEqual(entryState(entry, status), {
    tone: 'ok',
    label: 'Updated',
    ip: '203.0.113.10',
    ageSeconds: 300,
  });
  assert.equal(entryState({ section: 'desec_home', enabled: false }, status).tone, 'off');

  assert.equal(moreSettingsSummary(emptyForm('desec')), 'IPv4 · Internet port · every 10 min');
  assert.equal(
    moreSettingsSummary({ ...emptyForm('desec'), ipVersion: 'ipv6', ipSource: 'web', forceHours: '24' }),
    'IPv6 · Ask the internet · Force every 24 h',
  );

  const wan = (ip: string): NetworkInterface => ({
    interface: 'wan',
    up: true,
    proto: 'dhcp',
    'ipv4-address': [{ address: ip, mask: 24 }],
  });
  assert.equal(wanSummary([wan('203.0.113.5')], alone).reach, 'public');
  assert.equal(wanSummary([wan('100.64.10.2')], alone).reach, 'cgnat');
  assert.equal(wanSummary([wan('192.168.100.2')], alone).reach, 'private');
  assert.equal(wanSummary([], alone).reach, 'none');
});

const network = (proto: string): Section[] => [
  uciSection('interface', 'lan', { device: 'br-lan' }),
  uciSection('device', 'bridge', { type: 'bridge', name: 'br-lan', ports: ['lan1', 'lan2'] }),
  uciSection('interface', 'wan', { proto, ...(proto === 'qmi' ? { mf_usb: '1' } : { device: 'eth1' }) }),
  uciSection('interface', 'wan6', { proto: 'dhcpv6' }),
  uciSection('interface', 'wan_usb', { proto: 'qmi', mf_usb: '1' }),
];
/** The router with Multi-WAN as `plan` saves it; off without one. */
function router(plan?: Partial<Plan>, proto = 'dhcp'): Config {
  const off: Config = {
    network: network(proto),
    firewall: [uciSection('zone', 'outside', { name: 'wan', network: ['wan', 'wan6', 'wan_usb'] })],
    mwan3: [uciSection('globals', 'globals', { enabled: '0', mmx_mask: '0x3F00' })],
    ports: ['lan1', 'lan2'].map((device) => ({ role: 'lan', device })),
  };
  if (plan === undefined) return off;
  const { network: n, firewall, mwan3 } = off;
  const links = [newLine('wan', 'ipv4'), newLine('mfwan_lan2', 'ipv4', 'lan2'), newLine('wan_usb_4', 'ipv4')];
  const saved = applied(
    { network: n, firewall, mwan3 },
    changes({ enabled: true, strategy: 'backup', links, rules: [], ...plan }, off),
  );
  return { ...off, ...saved };
}

test('the connections a hostname can come from: Multi-WAN’s links while it’s on, else the main one', () => {
  const names = (c: Config): string[] => connectionsOf(c).links.map((l) => l.name);
  assert.deepEqual(names(router()), ['wan']);
  // a modem's address is on the interface netifd adds
  assert.deepEqual(names(router(undefined, 'qmi')), ['wan_4']);
  assert.deepEqual(names(router({})), ['wan', 'mfwan_lan2', 'wan_usb_4']);
  assert.deepEqual(connectionsOf(null), { links: [], shared: [] });

  // sharing: several links in front at once
  const tiers = ['1', '2', '2'].map((tier, i) => ({ ...newLine(['wan', 'mfwan_lan2', 'wan_usb_4'][i] ?? '', 'ipv4'), tier }));
  const links = tiers.map((l) => (l.name === 'mfwan_lan2' ? { ...l, port: 'lan2' } : l));
  assert.deepEqual(connectionsOf(router({})).shared, []);
  assert.deepEqual(connectionsOf(router({ strategy: 'balance' })).shared, ['ipv4']);
  assert.deepEqual(connectionsOf(router({ strategy: 'custom', links })).shared, []);
  assert.deepEqual(connectionsOf(router({ strategy: 'custom', links: links.map((l) => ({ ...l, tier: '1' })) })).shared, [
    'ipv4',
  ]);
});

test('a new hostname follows Multi-WAN’s failover, and otherwise has the main connection’s address', () => {
  const start = (c: Connections): string[] => {
    const f = emptyForm('desec', c);
    return [f.ipSource, f.interfaceName];
  };
  assert.deepEqual(start(failover), ['web', 'wan']);
  assert.deepEqual(start({ ...failover, shared: ['ipv4'] }), ['network', 'wan']);
  assert.deepEqual(start(alone), ['network', 'wan']);
  assert.deepEqual(start({ links: [{ name: 'wan_4', family: 'ipv4' }], shared: [] }), ['network', 'wan_4']);
  assert.deepEqual(start({ links: [], shared: [] }), ['network', 'wan']);
  assert.equal(followsLinks('ipv4', failover), true);
  assert.equal(followsLinks('ipv4', alone), false);
  assert.equal(followsLinks('ipv6', { ...failover, links: failover.links.map((l) => ({ ...l, family: 'ipv6' })) }), false);
});

test('the connections offered are the IP version’s, with the one a hostname has first', () => {
  const both: Connections = { ...failover, links: [...failover.links, { name: 'wan6', family: 'ipv6' }] };
  assert.deepEqual(linkOptions('ipv4', undefined, both), ['wan', 'mfwan_lan2']);
  assert.deepEqual(linkOptions('ipv6', undefined, both), ['wan6']);
  assert.deepEqual(linkOptions('ipv6', undefined, failover), ['wan6']);
  const entry = { ipVersion: 'ipv4', interfaceName: 'mfwan_lan2' } as const;
  assert.deepEqual(linkOptions('ipv4', entry, both), ['mfwan_lan2', 'wan']);
  // one set in LuCI, and none of it for the other IP version
  assert.deepEqual(linkOptions('ipv4', { ...entry, interfaceName: 'wan2' }, alone), ['wan2', 'wan']);
  assert.deepEqual(linkOptions('ipv6', entry, both), ['wan6']);
});

/** What a save of `over` leaves of a hostname's address options, stored as `options`. */
function readdressed(options: Record<string, string>, over: Partial<DdnsForm>): (string | undefined)[] {
  const before = section('home', { service_name: 'desec.io', lookup_host: 'home.dedyn.io', password: 't', ...options });
  const entry = entriesFrom([before])[0];
  assert.ok(entry !== undefined);
  const saved: Change[] = toSaveChanges({ ...formOf(entry), ...over }, entry, [before]);
  const after = applied({ ddns: [before] }, saved)['ddns']?.[0];
  return ['interface', 'ip_source', 'ip_network', 'bind_network'].map((o) => str(after, o));
}

test('a hostname kept to one connection reads its address, sends through it and stops with it', () => {
  const wan = { interface: 'wan', ip_source: 'network', ip_network: 'wan' };
  const onLan2 = ['mfwan_lan2', 'network', 'mfwan_lan2', undefined];
  assert.deepEqual(readdressed(wan, { interfaceName: 'mfwan_lan2' }), onLan2);
  assert.deepEqual(
    readdressed({ interface: 'wan', ip_source: 'web' }, { ipSource: 'network', interfaceName: 'mfwan_lan2' }),
    onLan2,
  );
  // asking the internet goes out on whichever link is in use: bound to none
  assert.deepEqual(readdressed({ ...wan, bind_network: 'wan' }, { ipSource: 'web' }), ['wan', 'web', undefined, undefined]);
  assert.deepEqual(readdressed(wan, { ipVersion: 'ipv6', interfaceName: 'wan6' }), ['wan6', 'network', 'wan6', undefined]);
});

test('what LuCI set about the address stays until it’s changed on the page', () => {
  const luci: Record<string, string>[] = [
    { interface: 'wan2', ip_source: 'network', ip_network: 'wan_static' },
    { interface: 'wan', ip_source: 'web', bind_network: 'wan2' },
    { interface: 'loopback', ip_source: 'web', ip_network: 'wan' },
    { ip_source: 'network' },
  ];
  for (const options of luci)
    assert.deepEqual(
      readdressed(options, { checkMinutes: '30' }),
      ['interface', 'ip_source', 'ip_network', 'bind_network'].map((o) => options[o]),
      JSON.stringify(options),
    );
  // loopback only keeps the updater running: never an address to read
  assert.deepEqual(readdressed({ interface: 'loopback', ip_source: 'web' }, { ipSource: 'network' }), [
    'wan',
    'network',
    'wan',
    undefined,
  ]);
});

test('a hostname kept to the main connection still has it after a move to or from a modem', () => {
  const modem: Connections = { links: [{ name: 'wan_4', family: 'ipv4' }], shared: [] };
  for (const [stored, now, connections] of [
    ['wan', 'wan_4', modem],
    ['wan_4', 'wan', alone],
    ['wan2', 'wan2', alone],
  ] as const) {
    const entry = entriesFrom([section('home', { ip_source: 'network', ip_network: stored })])[0];
    assert.ok(entry !== undefined);
    assert.equal(formOf(entry, connections).interfaceName, now);
    assert.equal(linkOptions('ipv4', entry, connections)[0], now);
  }
  assert.deepEqual(linkOptions('ipv4', { ipVersion: 'ipv4', interfaceName: 'wan' }, modem), ['wan_4']);
  // the modem's IPv4 link has no address for an IPv6 hostname
  assert.equal(linkOptions('ipv6', { ipVersion: 'ipv6', interfaceName: 'wan' }, modem)[0], 'wan');
});

test('More settings’ summary names a connection other than the main one', () => {
  const form = emptyForm('desec');
  assert.equal(moreSettingsSummary({ ...form, interfaceName: 'mfwan_lan2' }), 'LAN 2');
  assert.equal(moreSettingsSummary({ ...form, interfaceName: 'wan_4' }), 'IPv4 · Internet port · every 10 min');
  assert.equal(moreSettingsSummary({ ...form, ipSource: 'web', interfaceName: 'mfwan_lan2' }), 'Ask the internet');
});

test('the internet address is a link’s that is up, the main one’s first, and never the LAN’s', () => {
  const iface = (name: string, up: boolean, ip?: string): NetworkInterface => ({
    interface: name,
    up,
    proto: 'dhcp',
    ...(ip === undefined ? {} : { [ip.includes(':') ? 'ipv6-address' : 'ipv4-address']: [{ address: ip, mask: 24 }] }),
  });
  const home = [iface('loopback', true, '127.0.0.1'), iface('lan', true, '192.168.1.1')];
  const backup = iface('mfwan_lan2', true, '198.51.100.2');
  assert.deepEqual(wanSummary([...home, backup, iface('wan', true, '203.0.113.5')], failover), {
    ipv4: '203.0.113.5',
    ipv6: undefined,
    reach: 'public',
  });
  assert.equal(wanSummary([...home, iface('wan', false, '203.0.113.5'), backup], failover).ipv4, '198.51.100.2');
  assert.deepEqual(wanSummary([...home, iface('wan', false), iface('mfwan_lan2', false)], failover), {
    ipv4: undefined,
    ipv6: undefined,
    reach: 'none',
  });
  assert.equal(wanSummary(home, alone).reach, 'none');
  assert.equal(wanSummary([iface('wan6', true, 'fe80::1'), iface('wan', true, '2001:db8::2')], alone).ipv6, '2001:db8::2');
});

test('connectionsOf sorts custom priority tiers and wanSummary honours inverted Dual-WAN, soft failover, and IPv6', () => {
  const custom = customPriorityDualWan();
  assert.deepEqual(
    connectionsOf(custom.config).links.map((l) => l.name),
    ['mfwan_lan1', 'wan_usb_4', 'wan'],
  );

  const inv = invertedDualWan();
  const invConn = connectionsOf(inv.config);
  assert.deepEqual(wanSummary(inv.interfaces, invConn), {
    ipv4: '203.0.113.10',
    ipv6: undefined,
    reach: 'public',
  });
  assert.deepEqual(wanSummary(inv.interfaces, invConn, inv.config, inv.health), {
    ipv4: '203.0.113.10',
    ipv6: undefined,
    reach: 'public',
  });

  const soft = softFailoverDualWan();
  assert.deepEqual(wanSummary(soft.interfaces, connectionsOf(soft.config), soft.config, soft.health), {
    ipv4: '198.51.100.20',
    ipv6: undefined,
    reach: 'public',
  });

  const down = allUplinksDown();
  assert.deepEqual(wanSummary(down.interfaces, connectionsOf(down.config), down.config, down.health), {
    ipv4: undefined,
    ipv6: undefined,
    reach: 'none',
  });

  const v6 = ipv6UnderIpv4OnlyMultiWan();
  assert.deepEqual(wanSummary(v6.interfaces, connectionsOf(v6.config), v6.config, v6.health), {
    ipv4: '203.0.113.10',
    ipv6: '2001:db8:1::1',
    reach: 'public',
  });
});

test('isMissingInterface detects deleted interfaces while allowing web mode and dynamic modem suffixes', () => {
  const known = ['wan', 'wan6', 'lan', 'wan_usb'];
  assert.equal(isMissingInterface({ ipSource: 'network', interfaceName: 'mfwan_lan1' }, known), true);
  assert.equal(isMissingInterface({ ipSource: 'network', interfaceName: 'wan' }, known), false);
  assert.equal(isMissingInterface({ ipSource: 'network', interfaceName: 'wan_usb_4' }, known), false);
  assert.equal(isMissingInterface({ ipSource: 'web', interfaceName: 'mfwan_lan1' }, known), false);
  assert.equal(isMissingInterface({ ipSource: 'network', interfaceName: 'mfwan_lan1' }, undefined), false);
});

test('connectionsOf supports custom LuCI mwan3 configs that omit globals.enabled', () => {
  const customLuci: Config = {
    network: network('dhcp'),
    firewall: [uciSection('zone', 'outside', { name: 'wan', network: ['wan', 'wan2'] })],
    mwan3: [
      uciSection('globals', 'globals', { mmx_mask: '0x3F00' }),
      uciSection('interface', 'wan', { enabled: '1', family: 'ipv4' }),
      uciSection('interface', 'wan2', { enabled: '1', family: 'ipv4' }),
      uciSection('member', 'wan_m1', { interface: 'wan', metric: '1' }),
      uciSection('member', 'wan2_m2', { interface: 'wan2', metric: '2' }),
      // Unused policy gives wan2 metric 1 — must NOT override the default policy
      uciSection('member', 'wan2_unused', { interface: 'wan2', metric: '1' }),
      uciSection('policy', 'failover', { use_member: ['wan_m1', 'wan2_m2'] }),
      uciSection('policy', 'unused_policy', { use_member: ['wan2_unused'] }),
      uciSection('rule', 'default_rule', { use_policy: 'failover' }),
    ],
    ports: ['lan1', 'lan2'].map((device) => ({ role: 'lan', device })),
  };
  const c = connectionsOf(customLuci);
  assert.deepEqual(
    c.links.map((l) => l.name),
    ['wan', 'wan2'],
  );
  assert.deepEqual(c.shared, []);
});
