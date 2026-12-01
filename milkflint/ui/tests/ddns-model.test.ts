import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  ddnsFormSchema,
  type DdnsStatus,
  emptyForm,
  entriesFrom,
  entryState,
  formOf,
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
import type { NetworkInterface } from '@/lib/api/network';
import type { Section } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';

const section = (name: string, opts: Record<string, string>, type = 'service'): Section => ({
  '.type': type,
  '.name': name,
  ...opts,
});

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
  assert.equal(wanSummary([wan('203.0.113.5')]).reach, 'public');
  assert.equal(wanSummary([wan('100.64.10.2')]).reach, 'cgnat');
  assert.equal(wanSummary([wan('192.168.100.2')]).reach, 'private');
  assert.equal(wanSummary([]).reach, 'none');
});
