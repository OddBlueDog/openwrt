// The DNS page's changes: what dnsmasq and dnsproxy forward to, and the redirects
// that catch devices with their own DNS, which must never catch the home
// network's own DNS server (a Pi-hole's lookups would come back to the router).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  blockDotOn,
  decodeServer,
  type DnsData,
  dnsErrors,
  isAddress,
  serverZerosError,
  type DnsForm,
  encodeServer,
  isEncryptedUrl,
  localServers,
  type OtherServer,
  plan,
  toChanges,
} from '../src/features/dns/model.ts';
import { moreSummary } from '../src/features/dns/answer.ts';
import { coversDotless, exceptionsText, otherExceptions, parseExceptions } from '../src/features/dns/rebind.ts';
import { isIpv6 } from '../src/lib/api/network.ts';

import type { Change } from '../src/lib/api/uci.ts';
import { section } from './uci-fixture.ts';

// the form's checks, as the page reads them
const validate = dnsErrors;

const form = (over: Partial<DnsForm> = {}): DnsForm => ({
  mode: 'auto',
  provider: 'cloudflare',
  server: '',
  proto: 'doh',
  custom: '',
  pair: 'one',
  others: [{ key: 's2', provider: 'quad9', server: '', custom: '' }],
  cacheOn: true,
  cacheSize: '1000',
  cacheHttps: true,
  quick: false,
  keepHours: '24',
  intercept: false,
  blockDot: false,
  rebind: true,
  rebindExceptions: '',
  domain: 'lan',
  records: [],
  devices: { own: false, ipv4: '', ipv6: '' },
  ...over,
});

const data = (f: DnsForm = form(), over: Partial<DnsData> = {}): DnsData => ({
  form: f,
  dnsmasq: 'cfg01',
  servers: [],
  cacheRr: ['HTTPS'],
  rebindDomains: [],
  rebindUnused: undefined,
  managed: [],
  hasMilkflintDns: true,
  hasProxyCache: true,
  hasStaleCache: false,
  intercepts: [],
  interceptZones: ['lan', 'guest', 'guest2', 'wg_in'],
  blockDotRule: undefined,
  wanZone: 'wan',
  proxyInstalled: true,
  proxyEnabled: false,
  lanDhcp: section('dhcp', 'lan', { interface: 'lan' }),
  routerIp: '192.168.1.1',
  prefix: 24,
  ...over,
});

const redirects = (changes: readonly Change[]): Change[] => changes.filter((c) => c.config === 'firewall');
const named = (zone: string): string => (zone === 'lan' ? 'milkflint_dns_intercept' : `milkflint_dns_intercept_${zone}`);
const on = (...zones: string[]): DnsData['intercepts'] => zones.map((z) => ({ section: named(z), enabled: true }));
const set = (changes: readonly Change[], config: string, s: string): Record<string, string | string[]> => {
  const c = changes.find((x) => x.op === 'set' && x.config === config && x.section === s);
  assert.ok(c?.op === 'set', `${config}.${s} is set`);
  return c.values;
};

test('the switch on: a redirect for each zone there is', () => {
  const changes = redirects(toChanges(form({ intercept: true }), data()));
  assert.deepEqual(
    changes.map((c) => (c.op === 'add' ? c.name : c.op)),
    [named('lan'), named('guest'), named('guest2'), named('wg_in')],
  );
  const lan = changes[0];
  assert.ok(lan?.op === 'add');
  assert.equal(lan.type, 'redirect');
  assert.equal(lan.values['src'], 'lan');
  assert.equal(lan.values['src_dport'], '53');
  assert.equal(lan.values['target'], 'DNAT');
});

test('already there: left alone; turned off in LuCI: on again', () => {
  const d = data(form(), { intercepts: [...on('lan', 'guest', 'wg_in'), { section: named('guest2'), enabled: false }] });
  assert.deepEqual(redirects(toChanges(form({ intercept: true }), d)), [
    { op: 'set', config: 'firewall', section: named('guest2'), values: { enabled: '1' } },
  ]);
});

test('the switch off: every one goes', () => {
  const d = data(form(), { intercepts: on('lan', 'guest', 'wg_in') });
  assert.deepEqual(
    redirects(toChanges(form(), d)).map((c) => c.op === 'delete' && c.section),
    [named('lan'), named('guest'), named('wg_in')],
  );
});

test('devices told to use a Pi-hole: every redirect goes, or its own lookups come back here', () => {
  const pihole = form({ intercept: true, devices: { own: true, ipv4: '192.168.1.53', ipv6: '' } });
  const d = data(form({ intercept: true }), { intercepts: on('lan', 'guest', 'guest2', 'wg_in') });
  const changes = toChanges(pihole, d);
  assert.deepEqual(
    redirects(changes).map((c) => c.op === 'delete' && c.section),
    [named('lan'), named('guest'), named('guest2'), named('wg_in')],
  );
  assert.deepEqual(set(changes, 'dhcp', 'lan')['dhcp_option'], ['6,192.168.1.53']);
  // and none are added, with nothing there yet
  assert.deepEqual(redirects(toChanges(pihole, data())), []);
});

test('back from the Pi-hole with the switch on: the redirects return', () => {
  const back = form({ intercept: true });
  const d = data(form({ intercept: true, devices: { own: true, ipv4: '192.168.1.53', ipv6: '' } }));
  assert.equal(redirects(toChanges(back, d)).length, 4);
});

test('a redirect whose guest network is gone is taken out', () => {
  const d = data(form(), { intercepts: on('lan', 'guest3'), interceptZones: ['lan'] });
  assert.deepEqual(redirects(toChanges(form({ intercept: true }), d)), [
    { op: 'delete', config: 'firewall', section: named('guest3') },
  ]);
});

test('automatic: dnsmasq is left to the provider’s servers', () => {
  assert.deepEqual(plan(form()), { dnsmasq: [], proxy: undefined });
  const changes = toChanges(form(), data());
  assert.ok(changes.some((c) => c.op === 'unset' && c.config === 'milkflint' && c.options.includes('managed')));
  assert.equal(set(changes, 'dhcp', 'cfg01')['noresolv'], undefined);
});

test('leaving a set server: noresolv comes off, and only what the page added goes', () => {
  const was = form({ mode: 'static' });
  const d = data(was, { servers: ['1.1.1.1', '/corp.example/10.0.0.53'], managed: ['1.1.1.1'] });
  const changes = toChanges(form(), d);
  assert.deepEqual(set(changes, 'dhcp', 'cfg01')['server'], ['/corp.example/10.0.0.53'], 'one added in LuCI stays');
  assert.ok(changes.some((c) => c.op === 'unset' && c.config === 'dhcp' && c.options.includes('noresolv')));
});

test('plain DNS, two servers: how dnsmasq uses them, and the other way’s option comes off', () => {
  const parallel = form({ mode: 'static', pair: 'parallel' });
  const changes = toChanges(parallel, data());
  assert.equal(set(changes, 'dhcp', 'cfg01')['allservers'], '1');
  assert.equal(set(changes, 'dhcp', 'cfg01')['noresolv'], '1');
  assert.ok(changes.some((c) => c.op === 'unset' && c.config === 'dhcp' && c.options.includes('strictorder')));
  const fallback = toChanges(form({ mode: 'static', pair: 'fallback' }), data());
  assert.equal(set(fallback, 'dhcp', 'cfg01')['strictorder'], '1');
  assert.ok(fallback.some((c) => c.op === 'unset' && c.config === 'dhcp' && c.options.includes('allservers')));
  // back to one server
  const one = toChanges(form({ mode: 'static' }), data(parallel));
  assert.ok(
    one.some(
      (c) => c.op === 'unset' && c.config === 'dhcp' && c.options.includes('allservers') && c.options.includes('strictorder'),
    ),
  );
});

test('encrypted: dnsmasq asks dnsproxy, which is switched on; off again when it’s left', () => {
  const f = form({ mode: 'encrypted' });
  const changes = toChanges(f, data());
  assert.deepEqual(set(changes, 'dhcp', 'cfg01')['server'], ['127.0.0.1#5453']);
  assert.deepEqual(set(changes, 'dhcp', 'cfg01')['noresolv'], '1');
  assert.equal(set(changes, 'dnsproxy', 'global')['enabled'], '1');
  assert.deepEqual(set(changes, 'dnsproxy', 'global')['listen_port'], ['5453']);
  assert.ok((set(changes, 'dnsproxy', 'servers')['upstream']?.length ?? 0) > 0);
  assert.ok(
    changes.some((c) => c.op === 'unset' && c.config === 'dnsproxy' && c.section === 'servers' && c.options.includes('fallback')),
  );
  const off = toChanges(form(), data(f, { proxyEnabled: true, servers: ['127.0.0.1#5453'], managed: ['127.0.0.1#5453'] }));
  assert.deepEqual(set(off, 'dnsproxy', 'global'), { enabled: '0' });
  assert.ok(off.some((c) => c.op === 'unset' && c.config === 'dhcp' && c.options.includes('server')));
});

test('DoH3: dnsproxy gets the h3:// address, and it’s kept as the encryption type', () => {
  const changes = toChanges(form({ mode: 'encrypted', proto: 'doh3' }), data());
  assert.deepEqual(set(changes, 'dnsproxy', 'servers')['upstream'], ['h3://cloudflare-dns.com/dns-query']);
  assert.equal(set(changes, 'milkflint', 'dns')['proto'], 'doh3');
  // OpenDNS has no DoH3: its DoH address
  const open = toChanges(form({ mode: 'encrypted', provider: 'opendns', proto: 'doh3' }), data());
  assert.deepEqual(set(open, 'dnsproxy', 'servers')['upstream'], ['https://dns.opendns.com/dns-query']);
});

test('dnsproxy isn’t installed: nothing written for it', () => {
  assert.ok(
    !toChanges(form({ mode: 'encrypted' }), data(form(), { proxyInstalled: false })).some((c) => c.config === 'dnsproxy'),
  );
});

test('instant answers: dnsproxy’s cache, made if it isn’t there', () => {
  const f = form({ mode: 'encrypted', quick: true, keepHours: '12' });
  const v = set(toChanges(f, data()), 'dnsproxy', 'cache');
  assert.equal(v['enabled'], '1');
  assert.equal(v['cache_optimistic'], '1');
  assert.equal(v['optimistic_max_age'], '12h');
  assert.equal(set(toChanges(form({ mode: 'encrypted' }), data()), 'dnsproxy', 'cache')['enabled'], '0');
  assert.ok(toChanges(f, data(form(), { hasProxyCache: false })).some((c) => c.op === 'add' && c.name === 'cache'));
});

test('no milkflint.dns yet: added rather than set', () => {
  assert.ok(
    toChanges(form(), data(form(), { hasMilkflintDns: false })).some(
      (c) => c.op === 'add' && c.config === 'milkflint' && c.name === 'dns',
    ),
  );
});

test('host records: added, changed and removed', () => {
  const kept = { key: 'a', section: 'cfg1', name: 'nas', ip: '192.168.1.5' };
  const gone = { key: 'b', section: 'cfg2', name: 'old', ip: '192.168.1.6' };
  const fresh = { key: 'c', section: undefined, name: 'printer', ip: '192.168.1.7' };
  const changes = toChanges(form({ records: [kept, fresh] }), data(form({ records: [kept, gone] }))).filter(
    (c) => c.config === 'dhcp' && (c.op === 'delete' || c.op === 'add' || (c.op === 'set' && c.section === 'cfg1')),
  );
  assert.deepEqual(changes, [
    { op: 'delete', config: 'dhcp', section: 'cfg2' },
    { op: 'set', config: 'dhcp', section: 'cfg1', values: { name: 'nas', ip: '192.168.1.5' } },
    { op: 'add', config: 'dhcp', type: 'domain', values: { name: 'printer', ip: '192.168.1.7' } },
  ]);
});

test('local domain accepts home.arpa and keeps the whole suffix local in dnsmasq', () => {
  const f = form({ domain: 'home.arpa' });
  const saved = data();
  assert.equal(validate(f, saved).form.domain, undefined);
  const values = set(toChanges(f, saved), 'dhcp', 'cfg01');
  assert.equal(values['domain'], 'home.arpa');
  assert.equal(values['local'], '/home.arpa/');
});

test('local domain checks each label and the length of the whole name', () => {
  const label = 'a'.repeat(63);
  const longest = [label, label, label, 'b'.repeat(61)].join('.');
  const error = (domain: string): string | undefined => validate(form({ domain }), data()).form.domain;
  for (const domain of ['lan', 'Lab-2.home.arpa', longest]) {
    assert.equal(error(domain), undefined, domain);
  }
  for (const domain of [
    '',
    '.home',
    'home.',
    'home..arpa',
    '-lab.home',
    'lab-.home',
    'two words',
    'a_b',
    'a/b',
    `${label}x.lan`,
    `${longest}x`,
  ]) {
    assert.notEqual(error(domain), undefined, domain);
  }
});

test('its checks', () => {
  const errors = (f: DnsForm): ReturnType<typeof validate> => validate(f, data(f));
  assert.deepEqual(errors(form()), { form: {}, others: {}, records: {} });
  assert.notEqual(errors(form({ mode: 'static', provider: 'custom', custom: 'not an ip' })).form.custom, undefined);
  assert.equal(errors(form({ mode: 'static', provider: 'custom', custom: '1.1.1.1, fd00::1' })).form.custom, undefined);
  assert.notEqual(errors(form({ mode: 'encrypted', provider: 'custom', custom: 'http://x' })).form.custom, undefined);
  assert.equal(
    errors(form({ mode: 'encrypted', provider: 'custom', custom: 'https://dns.example/dns-query' })).form.custom,
    undefined,
  );
  assert.equal(
    errors(form({ mode: 'encrypted', provider: 'custom', custom: 'h3://dns.example/dns-query' })).form.custom,
    undefined,
  );
  assert.notEqual(errors(form({ mode: 'static', pair: 'parallel', provider: 'quad9' })).others['s2'], undefined);
  assert.notEqual(errors(form({ devices: { own: true, ipv4: '192.168.1.1', ipv6: '' } })).form.ownIpv4, undefined);
  assert.notEqual(
    errors(form({ records: [{ key: 'k', section: undefined, name: 'bad name', ip: '1.2.3.4' }] })).records['k'],
    undefined,
  );
  assert.notEqual(errors(form({ records: [{ key: 'k', section: undefined, name: 'nas', ip: 'x' }] })).records['k'], undefined);
});

test('the cache: its size, empty for the default, and HTTPS records beside others from LuCI', () => {
  const values = (f: Partial<DnsForm>, over: Partial<DnsData> = {}): Record<string, string | string[]> =>
    set(toChanges(form(f), data(form(), over)), 'dhcp', 'cfg01');
  assert.equal(values({ cacheSize: '5000' })['cachesize'], '5000');
  assert.equal(values({ cacheSize: '' })['cachesize'], '1000');
  assert.equal(values({ cacheSize: '007' })['cachesize'], '7');
  assert.equal(values({ cacheOn: false, cacheSize: '5000' })['cachesize'], '0');
  assert.deepEqual(values({})['cache_rr'], ['HTTPS']);
  assert.deepEqual(values({}, { cacheRr: ['TXT', 'https'] })['cache_rr'], ['TXT', 'HTTPS']);
  assert.deepEqual(values({ cacheHttps: false }, { cacheRr: ['TXT', '65'] })['cache_rr'], ['TXT']);
});

test('the cache: HTTPS records off, the list goes, if there was one', () => {
  const unset = (over: Partial<DnsData>): Change | undefined =>
    toChanges(form({ cacheHttps: false }), data(form(), over)).find(
      (c) => c.op === 'unset' && c.config === 'dhcp' && c.options.includes('cache_rr'),
    );
  assert.ok(unset({ cacheRr: ['HTTPS'] }) !== undefined);
  assert.equal(unset({ cacheRr: [] }), undefined);
});

test('the cache: its size is a whole number within reason', () => {
  const error = (cacheSize: string): string | undefined => validate(form({ cacheSize }), data()).form.cacheSize;
  for (const ok of ['', '1', '1000', '100000']) assert.equal(error(ok), undefined, ok);
  for (const bad of ['x', '-1', '0', '1.5', '100001']) assert.ok(error(bad) !== undefined, bad);
  // off, what's in the box doesn't matter
  assert.equal(validate(form({ cacheOn: false, cacheSize: 'x' }), data()).form.cacheSize, undefined);
});

const chosen = { provider: 'cloudflare', server: 'Standard' } as const;

test('reusing expired answers: dnsmasq does it for automatic and plain DNS, in seconds', () => {
  const stale = (f: Partial<DnsForm>): unknown => set(toChanges(form(f), data()), 'dhcp', 'cfg01')['use_stale_cache'];
  assert.equal(stale({ quick: true }), '86400');
  assert.equal(stale({ ...chosen, mode: 'static', quick: true, keepHours: '1' }), '3600');
  assert.equal(stale({ quick: false }), undefined);
  assert.equal(stale({ quick: true, cacheOn: false }), undefined);
  // dnsproxy does it for encrypted DNS: never both
  assert.equal(stale({ ...chosen, mode: 'encrypted', quick: true }), undefined);
  const proxy = set(
    toChanges(form({ ...chosen, mode: 'encrypted', quick: true }), data(form(), { proxyInstalled: true })),
    'dnsproxy',
    'cache',
  );
  assert.equal(proxy['cache_optimistic'], '1');
});

test("reusing expired answers: dnsmasq's option goes when it no longer applies, if it was there", () => {
  const unsets = (f: Partial<DnsForm>, hasStaleCache: boolean): boolean =>
    toChanges(form(f), data(form(), { hasStaleCache })).some(
      (c) => c.op === 'unset' && c.config === 'dhcp' && c.options.includes('use_stale_cache'),
    );
  assert.equal(unsets({ quick: false }, true), true);
  assert.equal(unsets({ quick: true, cacheOn: false }, true), true);
  assert.equal(unsets({ ...chosen, mode: 'encrypted', quick: true }, true), true);
  assert.equal(unsets({ quick: true }, true), false);
  assert.equal(unsets({ quick: false }, false), false);
});

test("caching off stops the encrypted server's cache too, whatever its switch says", () => {
  const encrypted = { mode: 'encrypted', provider: 'cloudflare', server: 'Standard', quick: true } as const;
  const on = set(toChanges(form(encrypted), data(form(), { proxyInstalled: true })), 'dnsproxy', 'cache');
  assert.equal(on['enabled'], '1');
  const off = set(toChanges(form({ ...encrypted, cacheOn: false }), data(form(), { proxyInstalled: true })), 'dnsproxy', 'cache');
  assert.equal(off['enabled'], '0');
  assert.equal(off['cache_optimistic'], '0');
});

// ---- three to five servers, and the block on devices' own DNS over TLS ----

const other = (key: string, provider: OtherServer['provider'], server = '', custom = ''): OtherServer => ({
  key,
  provider,
  server,
  custom,
});
const three = [
  other('s2', 'quad9', 'Unsecured'),
  other('s3', 'google', 'Default'),
  other('s4', 'custom', '', 'tls://dns.example'),
];

test('several servers: the second where it always was, the rest in milkflint.dns.more', () => {
  const f = form({ mode: 'encrypted', proto: 'dot', pair: 'parallel', others: three });
  const changes = toChanges(f, data());
  const rf = set(changes, 'milkflint', 'dns');
  assert.equal(rf['backup'], 'quad9');
  assert.equal(rf['backup_server'], 'Unsecured');
  assert.equal(rf['backup_custom'], '');
  assert.deepEqual(rf['more'], ['google|Default', 'custom|tls://dns.example']);
  assert.deepEqual(set(changes, 'dnsproxy', 'servers')['upstream'], [
    'tls://one.one.one.one',
    'tls://dns10.quad9.net',
    'tls://dns.google',
    'tls://dns.example',
  ]);
  assert.equal(set(changes, 'dnsproxy', 'global')['upstream_mode'], 'parallel');
  // main + backups: the rest are dnsproxy's fallbacks
  const fb = toChanges(form({ mode: 'encrypted', proto: 'dot', pair: 'fallback', others: three }), data());
  assert.deepEqual(set(fb, 'dnsproxy', 'servers')['upstream'], ['tls://one.one.one.one']);
  assert.deepEqual(set(fb, 'dnsproxy', 'servers')['fallback'], [
    'tls://dns10.quad9.net',
    'tls://dns.google',
    'tls://dns.example',
  ]);
});

test('one server or two: milkflint.dns.more goes, and one server keeps no second', () => {
  const unsetMore = (changes: readonly Change[]): boolean =>
    changes.some((c) => c.op === 'unset' && c.config === 'milkflint' && c.options.includes('more'));
  const two = toChanges(form({ mode: 'encrypted', pair: 'parallel' }), data());
  assert.ok(unsetMore(two));
  assert.equal(set(two, 'milkflint', 'dns')['backup'], 'quad9');
  const one = toChanges(form({ mode: 'encrypted', others: three }), data());
  assert.ok(unsetMore(one));
  assert.equal(set(one, 'milkflint', 'dns')['backup'], 'none');
  assert.deepEqual(set(one, 'dnsproxy', 'servers')['upstream'], ['https://cloudflare-dns.com/dns-query']);
});

test('plain DNS with several servers: each one’s first addresses, all asked at once', () => {
  const changes = toChanges(form({ mode: 'static', pair: 'parallel', others: three.slice(0, 2) }), data());
  assert.deepEqual(set(changes, 'dhcp', 'cfg01')['server'], [
    '1.1.1.1',
    '2606:4700:4700::1111',
    '9.9.9.10',
    '2620:fe::10',
    '8.8.8.8',
    '2001:4860:4860::8888',
  ]);
  assert.equal(set(changes, 'dhcp', 'cfg01')['allservers'], '1');
});

test('milkflint.dns.more reads back as it was written', () => {
  for (const o of three)
    assert.deepEqual(decodeServer(encodeServer(o)), { provider: o.provider, server: o.server, custom: o.custom });
  assert.equal(decodeServer('nosuch|Default'), undefined);
  assert.equal(decodeServer('quad9'), undefined);
  assert.deepEqual(decodeServer('custom|sdns://AQ|x'), { provider: 'custom', server: '', custom: 'sdns://AQ|x' });
});

test('several servers’ checks: each provider once, each custom address once, at most five', () => {
  const errors = (f: DnsForm): ReturnType<typeof validate> => validate(f, data(f));
  const enc = (others: OtherServer[]): DnsForm => form({ mode: 'encrypted', pair: 'parallel', others });
  assert.deepEqual(errors(enc(three)), { form: {}, others: {}, records: {} });
  // the main one's provider again, then another server's
  assert.match(errors(enc([other('a', 'cloudflare', 'Family')])).others['a'] ?? '', /^Pick another provider/);
  assert.deepEqual(Object.keys(errors(enc([other('a', 'quad9'), other('b', 'quad9')])).others), ['b']);
  // custom: an address, and not one already there
  assert.notEqual(errors(enc([other('a', 'custom', '', 'dns.example')])).others['a'], undefined);
  assert.equal(
    errors(enc([other('a', 'custom', '', 'tls://dns.example'), other('b', 'custom', '', ' tls://dns.example ')])).others['b'],
    'This server is in the list already.',
  );
  // a custom main server counts too
  assert.equal(
    errors(
      form({
        mode: 'encrypted',
        pair: 'fallback',
        provider: 'custom',
        custom: 'tls://x.example',
        others: [other('a', 'custom', '', 'tls://x.example')],
      }),
    ).others['a'],
    'This server is in the list already.',
  );
  const six = ['quad9', 'google', 'adguard', 'opendns', 'controld'].map((p, i) => other(String(i), p as OtherServer['provider']));
  assert.match(errors(enc(six)).form.others ?? '', /^Up to 5 servers/);
  assert.equal(errors(enc(six.slice(0, 4))).form.others, undefined);
  // one server: the others aren't checked (they aren't used)
  assert.deepEqual(errors(form({ mode: 'encrypted', others: [other('a', 'cloudflare')] })).others, {});
});

test('blocking devices’ own DNS over TLS: one rule, added, turned back on, or taken out', () => {
  const rule = (changes: readonly Change[]): Change | undefined =>
    changes.find(
      (c) =>
        c.config === 'firewall' &&
        (c.op === 'add' ? c.name : 'section' in c ? c.section : undefined) === 'milkflint_dns_block_dot',
    );
  const added = rule(toChanges(form({ blockDot: true }), data()));
  assert.deepEqual(added, {
    op: 'add',
    config: 'firewall',
    type: 'rule',
    name: 'milkflint_dns_block_dot',
    values: {
      name: 'Block outside encrypted DNS (MilkFlint)',
      src: '*',
      dest: 'wan',
      dest_port: '853',
      proto: 'tcp udp',
      target: 'REJECT',
      family: 'any',
    },
  });
  // there already: left alone; turned off in LuCI: on again
  assert.equal(
    rule(toChanges(form({ blockDot: true }), data(form(), { blockDotRule: { enabled: true, dest: 'wan' } }))),
    undefined,
  );
  assert.deepEqual(rule(toChanges(form({ blockDot: true }), data(form(), { blockDotRule: { enabled: false, dest: 'wan' } }))), {
    op: 'set',
    config: 'firewall',
    section: 'milkflint_dns_block_dot',
    values: { enabled: '1', dest: 'wan' },
  });
  // switched off, or devices use their own server (whose encrypted lookups it would block): it goes
  const gone = { op: 'delete', config: 'firewall', section: 'milkflint_dns_block_dot' };
  assert.deepEqual(rule(toChanges(form(), data(form(), { blockDotRule: { enabled: true, dest: 'wan' } }))), gone);
  assert.deepEqual(
    rule(
      toChanges(
        form({ blockDot: true, devices: { own: true, ipv4: '192.168.1.53', ipv6: '' } }),
        data(form(), { blockDotRule: { enabled: true, dest: 'wan' } }),
      ),
    ),
    gone,
  );
  assert.equal(rule(toChanges(form(), data())), undefined);
});

test('the 853 block goes into the internet zone by its name, and follows a rename', () => {
  const rule = (changes: readonly Change[]): Change | undefined =>
    changes.find(
      (c) => c.config === 'firewall' && (c.op === 'add' ? c.name : 'section' in c ? c.section : '') === 'milkflint_dns_block_dot',
    );
  const added = rule(toChanges(form({ blockDot: true }), data(form(), { wanZone: 'internet' })));
  assert.equal(added?.op === 'add' ? added.values['dest'] : undefined, 'internet');
  assert.deepEqual(
    rule(
      toChanges(form({ blockDot: true }), data(form(), { wanZone: 'internet', blockDotRule: { enabled: true, dest: 'wan' } })),
    ),
    {
      op: 'set',
      config: 'firewall',
      section: 'milkflint_dns_block_dot',
      values: { enabled: '1', dest: 'internet' },
    },
  );
});

test('the 853 block steps aside while the router asks a DNS server on your network', () => {
  const pihole = form({ blockDot: true, mode: 'static', provider: 'custom', custom: '192.168.1.53' });
  assert.deepEqual(localServers(pihole), ['192.168.1.53']);
  assert.equal(blockDotOn(pihole), false);
  // one among several, IPv6 unique-local, a local encrypted server by address
  assert.deepEqual(
    localServers(
      form({
        mode: 'static',
        pair: 'parallel',
        provider: 'custom',
        custom: '1.1.1.1, fd00::53',
        others: [{ key: 'a', provider: 'quad9', server: '', custom: '' }],
      }),
    ),
    ['fd00::53'],
  );
  assert.deepEqual(localServers(form({ mode: 'encrypted', provider: 'custom', custom: 'tls://10.0.0.53:853' })), ['10.0.0.53']);
  assert.deepEqual(localServers(form({ mode: 'encrypted', provider: 'custom', custom: 'https://[fe80::1]/dns-query' })), [
    'fe80::1',
  ]);
  // public servers, names, and automatic: nothing local
  assert.deepEqual(localServers(form({ mode: 'static', provider: 'custom', custom: '172.32.0.1, 9.9.9.9' })), []);
  assert.deepEqual(localServers(form({ mode: 'encrypted', provider: 'custom', custom: 'https://dns.example/dns-query' })), []);
  assert.deepEqual(localServers(form({ mode: 'auto' })), []);
  assert.equal(blockDotOn(form({ blockDot: true, mode: 'encrypted' })), true);
  // the rule goes, as it does while devices use their own server
  assert.ok(
    toChanges(pihole, data(form(), { blockDotRule: { enabled: true, dest: 'wan' } })).some(
      (c) => c.op === 'delete' && c.config === 'firewall' && c.section === 'milkflint_dns_block_dot',
    ),
  );
});

test('addresses that would stop dnsmasq or dnsproxy are refused', () => {
  for (const ok of ['::1', '2001:db8::53', 'fd00::53', '2606:4700:4700::1111', '::ffff:192.0.2.1', '1:2:3:4:5:6:7:8', 'fe80::'])
    assert.equal(isIpv6(ok), true, ok);
  for (const bad of [
    ':',
    '1:2',
    'dead::beef::1',
    '1:2:3:4:5:6:7:8:9',
    '12345::1',
    ':1:2:3:4:5:6:7',
    '1::2:3:4:5:6:7:8',
    '::ffff:999.0.0.1',
    'g::1',
  ])
    assert.equal(isIpv6(bad), false, bad);
  for (const ok of [
    'https://dns.example/dns-query',
    'tls://[2001:db8::53]:853',
    'quic://dns.example',
    'h3://dns.example/q',
    'sdns://AQcAAAAAAAAA',
  ])
    assert.equal(isEncryptedUrl(ok), true, ok);
  for (const bad of ['https://', 'tls://', 'sdns://', 'https:///dns-query', 'http://dns.example', 'tls://a b'])
    assert.equal(isEncryptedUrl(bad), false, bad);
  const errors = (f: DnsForm): ReturnType<typeof validate> => validate(f, data(f));
  assert.notEqual(errors(form({ mode: 'static', provider: 'custom', custom: '1:2' })).form.custom, undefined);
  assert.notEqual(
    errors(
      form({ mode: 'encrypted', pair: 'parallel', others: [{ key: 'a', provider: 'custom', server: '', custom: 'https://' }] }),
    ).others['a'],
    undefined,
  );
});

test('a server or a host record written with leading zeros says how to write it', () => {
  const errors = (f: DnsForm): ReturnType<typeof validate> => validate(f, data(f));
  const plain = (custom: string): string | undefined => errors(form({ mode: 'static', provider: 'custom', custom })).form.custom;
  assert.equal(plain('9.9.9.9, 149.112.112.112'), undefined);
  assert.equal(plain('9.9.9.9, 149.112.112.012'), 'Write it without leading zeros: 149.112.112.12.');
  const encrypted = (custom: string): string | undefined =>
    errors(form({ mode: 'encrypted', provider: 'custom', custom })).form.custom;
  assert.equal(encrypted('tls://192.0.2.53'), undefined);
  assert.equal(encrypted('tls://192.0.2.053'), 'Write it without leading zeros: tls://192.0.2.53.');
  assert.equal(encrypted('https://dns.example/dns-query'), undefined);
  assert.equal(serverZerosError('static', '192.0.2.053'), 'Write it without leading zeros: 192.0.2.53.');
  assert.equal(serverZerosError('encrypted', 'tls://dns.example'), undefined);
  assert.ok(!isAddress('192.0.2.053') && isAddress('192.0.2.53') && isAddress('2620:fe::fe'));
  const record = errors(form({ records: [{ key: 'r1', section: undefined, name: 'nas', ip: '192.168.1.020' }] })).records;
  assert.deepEqual(Object.values(record), ['Write it without leading zeros: 192.168.1.20.']);
});

const TAILNET = '/tail1234.ts.net/';
const withTailnet = ['9.9.9.9', '/tail1234.ts.net/100.100.100.100'];

/** dnsmasq's rebind_domain after a save with `text` in the field; undefined when the save leaves it alone. */
function savedExceptions(
  rebindDomains: string[],
  text: string,
  { rebind = true, servers = withTailnet }: { rebind?: boolean; servers?: string[] } = {},
): string[] | 'unset' | undefined {
  const d = data(form({ rebindExceptions: exceptionsText({ entries: rebindDomains, servers }) }), { rebindDomains, servers });
  const changes = toChanges(form({ rebind, rebindExceptions: text }), d);
  if (changes.some((c) => c.op === 'unset' && c.config === 'dhcp' && c.options.includes('rebind_domain'))) return 'unset';
  const v = set(changes, 'dhcp', 'cfg01')['rebind_domain'];
  return v === undefined ? undefined : [v].flat();
}

test('rebinding exceptions: added, changed and taken out, others’ entries kept', () => {
  assert.deepEqual(savedExceptions([], 'Plex.direct, https://nas.example.com:5001/ *.example.org'), [
    '/plex.direct/',
    '/nas.example.com/',
    '/example.org/',
  ]);
  assert.deepEqual(savedExceptions([], '/plex.direct/,/a.example/b.example/'), ['/plex.direct/', '/a.example/', '/b.example/']);
  // a Chinese keyboard's commas
  assert.deepEqual(savedExceptions([], 'plex.direct，a.example、b.example'), ['/plex.direct/', '/a.example/', '/b.example/']);
  assert.equal(savedExceptions([], ''), undefined);
  assert.equal(savedExceptions(['/plex.direct/'], ''), 'unset');

  // Tailscale's own is neither shown nor taken out
  assert.equal(exceptionsText({ entries: [TAILNET, '/plex.direct/'], servers: withTailnet }), 'plex.direct');
  assert.deepEqual(savedExceptions([TAILNET, '/plex.direct/'], ''), [TAILNET]);
  assert.equal(savedExceptions([TAILNET], ''), undefined);

  // made by hand: without slashes, two in one, and ones the page wouldn't take
  const byHand = ['Plex.direct', '/a.example/b.example/', '/home/', '/bad_name.example/'];
  assert.equal(exceptionsText({ entries: byHand, servers: withTailnet }), 'plex.direct, a.example, b.example');
  assert.deepEqual(otherExceptions([...byHand, TAILNET]), ['/home/', '/bad_name.example/']);
  assert.equal(savedExceptions(byHand, exceptionsText({ entries: byHand, servers: withTailnet })), undefined);
  assert.deepEqual(savedExceptions(byHand, 'b.example, c.example'), [
    '/home/',
    '/bad_name.example/',
    '/b.example/',
    '/c.example/',
  ]);

  // with the protection off they stay for when it's on again
  assert.equal(savedExceptions(['/plex.direct/'], '', { rebind: false }), undefined);
});

test('the exceptions field: what’s typed is a domain, a list of them as dnsmasq has it, or an error', () => {
  const good: [string, string[]][] = [
    ['', []],
    [' , ，\n', []],
    ['plex.direct', ['plex.direct']],
    // each once, however it's written
    ['plex.direct Plex.Direct. *.plex.direct /plex.direct/ https://plex.direct', ['plex.direct']],
    // a whole address is one host, whatever its path looks like
    ['https://a.example/b.example', ['a.example']],
    ['HTTPS://nas.example.com:5001/photos/?a=1#top', ['nas.example.com']],
    ['nas.example.com:5001', ['nas.example.com']],
    ['nas.example.com/', ['nas.example.com']],
    ['nas.example.com:5001/', ['nas.example.com']],
    // as dnsmasq's list has it
    ['/a.example/b.example/', ['a.example', 'b.example']],
    ['/a.example/b.example', ['a.example', 'b.example']],
    // separators pasted with it, and left over
    ['a.example,,b.example,', ['a.example', 'b.example']],
    ['a.example\n\tb.example\r\n', ['a.example', 'b.example']],
  ];
  for (const [text, sites] of good) assert.deepEqual(parseExceptions(text), { sites, bad: [] }, JSON.stringify(text));

  const wrong = [
    // nothing left once cleaned
    ...['/', '//', '///', '.', '..', '*.', 'https://', 'https:///a.example', ':8080', '/?a', '#', '-', '*'],
    // names without a dot, which the field doesn't set
    ...['//a.example/', '/a.example//', '/a.example//b.example/', '/a.example/home/'],
    // a path, or a second domain
    ...['a.example/b.example', 'a.example/home', 'nas.example.com/index.html', 'a.example//'],
  ];
  for (const typed of wrong) {
    assert.deepEqual(parseExceptions(typed), { sites: [], bad: [typed] }, typed);
    assert.deepEqual(parseExceptions(`plex.direct ${typed}`), { sites: ['plex.direct'], bad: [typed] }, typed);
  }
});

test('a wrong exception is never saved, nor the rest of the edit it’s in', () => {
  const saved = ['/plex.direct/', '/home/', TAILNET];
  for (const typed of ['/', 'https://', '*.', 'a.example/b.example', 'a.example, /', '/a.example/home/']) {
    const error = validate(form({ rebindExceptions: typed }), data()).form.rebindExceptions;
    assert.match(error ?? '', /^Not a domain: /, typed);
    // the page won't save it; and if it did, nothing would go or come
    assert.equal(savedExceptions(saved, typed), undefined, typed);
    // with the protection off the field isn't there to be put right, so it's no reason not to save the rest
    assert.equal(validate(form({ rebind: false, rebindExceptions: typed }), data()).form.rebindExceptions, undefined);
    assert.equal(savedExceptions(saved, typed, { rebind: false }), undefined);
  }
});

test('exceptions the field can’t hold are listed as written, and outlive every edit', () => {
  // names without a dot, alone and beside a domain; a domain beside a name the field doesn't take
  const others = ['/', '//', '//a.example/', '/a.example//b.example/', '/A.example/home/', 'home'];
  assert.deepEqual(otherExceptions(['/plex.direct/', ...others, TAILNET]), others);
  assert.deepEqual(others.filter(coversDotless), ['/', '//', '//a.example/', '/a.example//b.example/']);
  assert.equal(exceptionsText({ entries: ['/plex.direct/', ...others], servers: [] }), 'plex.direct');
  assert.equal(savedExceptions(['/plex.direct/', ...others], 'plex.direct'), undefined);
  assert.deepEqual(savedExceptions(['/plex.direct/', ...others], ''), others);
  // a domain one of them has too can still be typed, and is there the next time
  const after = savedExceptions(others, 'a.example');
  assert.deepEqual(after, [...others, '/a.example/']);
  assert.equal(exceptionsText({ entries: [...others, '/a.example/'], servers: [] }), 'a.example');
  // counted under More settings
  const summary = moreSummary(form({ rebindExceptions: 'plex.direct' }), {
    uncovered: false,
    invalid: false,
    otherExceptions: otherExceptions(others).length,
  });
  assert.match(summary ?? '', /\b7 rebinding exceptions\b/);
});

test('Tailscale’s own exception stays when the entry it shares with another is changed', () => {
  const shared = '/tail1234.ts.net/plex.direct/';
  assert.equal(exceptionsText({ entries: [shared], servers: withTailnet }), 'plex.direct');
  assert.equal(savedExceptions([shared], 'plex.direct'), undefined);
  assert.deepEqual(savedExceptions([shared], ''), [TAILNET]);
  assert.deepEqual(savedExceptions([shared], 'a.example'), [TAILNET, '/a.example/']);
  assert.deepEqual(savedExceptions(['/tail1234.ts.net/plex.direct/a.example/'], 'a.example'), [TAILNET, '/a.example/']);
  // once, beside a line of its own
  assert.deepEqual(savedExceptions([shared, TAILNET], ''), [TAILNET]);
  assert.deepEqual(savedExceptions([shared, TAILNET], 'a.example'), [TAILNET, '/a.example/']);
  // not there before (taken out by hand): not put there now
  assert.equal(savedExceptions(['/plex.direct/'], ''), 'unset');
  assert.deepEqual(savedExceptions(['/plex.direct/'], 'a.example'), ['/a.example/']);
  // the tailnet renamed, or its names turned off: the old one is an exception like any other, shown and gone with the rest
  const renamed = ['/tail9.ts.net/100.100.100.100'];
  assert.equal(exceptionsText({ entries: [shared], servers: renamed }), 'tail1234.ts.net, plex.direct');
  assert.equal(savedExceptions([shared], '', { servers: renamed }), 'unset');
  assert.deepEqual(savedExceptions([shared], 'plex.direct', { servers: [] }), ['/plex.direct/']);
});

test('a rebinding exception that isn’t a domain is an error, while the protection is on', () => {
  const error = (over: Partial<DnsForm>): string | undefined => validate(form(over), data()).form.rebindExceptions;
  assert.equal(error({ rebindExceptions: '' }), undefined);
  assert.equal(error({ rebindExceptions: 'plex.direct,nas.example.com' }), undefined);
  for (const bad of ['com', '192.168.1.5', 'fd00::5', 'my_nas.example', '/home/', '/a.example/home/'])
    assert.match(error({ rebindExceptions: `plex.direct, ${bad}` }) ?? '', /^Not a domain: /, bad);
  assert.equal(error({ rebind: false, rebindExceptions: 'com' }), undefined);
});
