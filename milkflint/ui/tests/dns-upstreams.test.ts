// The DNS page's encrypted servers: what dnsproxy is given for a main server
// and a backup, and when the page warns that the two filter differently.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { providers } from '../src/features/dns/providers.ts';
import {
  backupDnssecWarning,
  backupProto,
  carrierOf,
  describe,
  dnssecWarning,
  filterWarning,
  joinNames,
  keepHoursOf,
  staleHoursOf,
  matchingServer,
  plainServers,
  protoNote,
  proxyServers,
  type ServerPick,
  serverHint,
  shortName,
  suggestBackup,
} from '../src/features/dns/upstreams.ts';

const pick = (provider: ServerPick['provider'], server = '', custom = ''): ServerPick => ({ provider, server, custom });
const cloudflare = pick('cloudflare', 'Standard');
const quad9 = pick('quad9', 'Recommended');

test('no backup: one upstream, dnsproxy’s default mode', () => {
  assert.deepEqual(proxyServers([cloudflare], 'dot', 'parallel'), {
    upstream: ['tls://one.one.one.one'],
    fallback: [],
    bootstrap: ['1.1.1.1:53', '1.0.0.1:53'],
    mode: undefined,
  });
});

test('both at once: two upstreams in parallel, each provider bootstrapped', () => {
  assert.deepEqual(proxyServers([cloudflare, quad9], 'dot', 'parallel'), {
    upstream: ['tls://one.one.one.one', 'tls://dns.quad9.net'],
    fallback: [],
    bootstrap: ['1.1.1.1:53', '1.0.0.1:53', '9.9.9.9:53', '149.112.112.112:53'],
    mode: 'parallel',
  });
});

test('backup only when needed: the backup is dnsproxy’s fallback', () => {
  const s = proxyServers([cloudflare, quad9], 'doh', 'fallback');
  assert.deepEqual(s.upstream, ['https://cloudflare-dns.com/dns-query']);
  assert.deepEqual(s.fallback, ['https://dns.quad9.net/dns-query']);
  assert.equal(s.mode, undefined);
});

test('a backup without the main server’s encryption type uses DoH', () => {
  const s = proxyServers([pick('adguard', 'Default'), quad9], 'doq', 'parallel');
  assert.deepEqual(s.upstream, ['quic://dns.adguard-dns.com', 'https://dns.quad9.net/dns-query']);
});

test('DoH3: the provider’s DoH address on h3://, so dnsproxy uses HTTP/3 alone', () => {
  assert.deepEqual(proxyServers([cloudflare], 'doh3', 'parallel').upstream, ['h3://cloudflare-dns.com/dns-query']);
  const s = proxyServers([pick('controld', 'Malware'), quad9], 'doh3', 'fallback');
  assert.deepEqual(s.upstream, ['h3://freedns.controld.com/p1']);
  assert.deepEqual(s.fallback, ['h3://dns.quad9.net/dns-query']);
});

test('DoH3: a backup that doesn’t answer on HTTP/3 uses DoH', () => {
  const s = proxyServers([cloudflare, pick('opendns', 'Standard')], 'doh3', 'parallel');
  assert.deepEqual(s.upstream, ['h3://cloudflare-dns.com/dns-query', 'https://dns.opendns.com/dns-query']);
});

test('the providers that offer DoH3 have it on every server, as their DoH address on h3://', () => {
  for (const p of Object.values(providers)) {
    const offers = (p.protos as readonly string[]).includes('doh3');
    for (const s of p.servers) {
      const doh3 = 'doh3' in s ? s.doh3 : undefined;
      assert.equal(doh3, offers ? s.doh.replace(/^https:/, 'h3:') : undefined, `${p.label} ${s.name}`);
    }
  }
  // OpenDNS and CleanBrowsing don't answer DoH on HTTP/3
  assert.deepEqual(
    Object.values(providers)
      .filter((p) => !(p.protos as readonly string[]).includes('doh3'))
      .map((p) => p.label),
    ['OpenDNS', 'CleanBrowsing'],
  );
});

test('a custom main server: the backup follows its address’s type', () => {
  assert.equal(backupProto(pick('custom', '', 'tls://dns.example'), 'doh'), 'dot');
  assert.equal(backupProto(pick('custom', '', 'h3://dns.example/dns-query'), 'doh'), 'doh3');
  assert.equal(backupProto(pick('custom', '', 'sdns://AQcAAAAAAAAA'), 'dot'), 'doh');
  const s = proxyServers([pick('custom', '', ' tls://dns.example '), quad9], 'doh', 'parallel');
  assert.deepEqual(s.upstream, ['tls://dns.example', 'tls://dns.quad9.net']);
  assert.deepEqual(s.bootstrap, ['1.1.1.1:53', '9.9.9.9:53', '149.112.112.112:53']);
});

test('a backup that comes out the same as the main server is left out', () => {
  assert.deepEqual(proxyServers([cloudflare, pick('custom', '', 'tls://one.one.one.one')], 'dot', 'parallel').upstream, [
    'tls://one.one.one.one',
  ]);
});

test('a backup provider starts on the server that filters like the main one', () => {
  assert.equal(matchingServer('quad9', []), 'Unsecured');
  assert.equal(matchingServer('cloudflare', ['adult', 'malware']), 'Family');
  assert.equal(matchingServer('google', ['malware']), 'Default');
  assert.equal(matchingServer('controld', undefined), 'Unfiltered');
});

test('both at once warns on any difference in filtering', () => {
  assert.equal(filterWarning([cloudflare, pick('quad9', 'Unsecured')], 'parallel'), undefined);
  assert.equal(
    filterWarning([cloudflare, quad9], 'parallel'),
    'Cloudflare Standard blocks nothing, Quad9 Recommended blocks malware. With both asked at once, whether those sites load depends on which answers first.',
  );
});

test('backup only when needed warns only about what the backup lets through', () => {
  assert.equal(filterWarning([cloudflare, quad9], 'fallback'), undefined);
  assert.equal(
    filterWarning([pick('cloudflare', 'Family'), quad9], 'fallback'),
    "While Cloudflare Family isn't answering, adult content can get through Quad9 Recommended, which doesn't block it.",
  );
  assert.equal(
    filterWarning([pick('adguard', 'Family'), pick('google', 'Default')], 'fallback'),
    "While AdGuard Family isn't answering, ads and adult content can get through Google Default, which doesn't block them.",
  );
});

test('a custom server can’t be checked, so the page says to', () => {
  assert.match(filterWarning([pick('custom', '', 'tls://dns.example'), quad9], 'parallel') ?? '', /^Check that both servers/);
  assert.equal(filterWarning([cloudflare, pick('custom', '', 'tls://dns.example')], 'fallback'), undefined);
  assert.match(
    filterWarning([pick('cloudflare', 'Family'), pick('custom', '', 'tls://dns.example')], 'fallback') ?? '',
    /^Check that dns\.example blocks/,
  );
});

test('instant answers’ keep time reads dnsproxy’s duration as hours, else its default', () => {
  assert.equal(keepHoursOf(undefined), '12');
  assert.equal(keepHoursOf('24h'), '24');
  assert.equal(keepHoursOf('720m'), '12');
  assert.equal(keepHoursOf('90m'), '12');
  assert.equal(keepHoursOf('0h'), '12');
  assert.equal(keepHoursOf('1d'), '12');
  assert.equal(staleHoursOf('86400'), '24');
  assert.equal(staleHoursOf('3600'), '1');
  for (const other of [undefined, '0', '100', 'x']) assert.equal(staleHoursOf(other), '12', other);
});

test('only CleanBrowsing’s servers don’t check DNSSEC', () => {
  const unchecked = Object.values(providers).flatMap((p) =>
    p.servers.filter((x) => !x.dnssec).map((x) => `${p.label} ${x.name}`),
  );
  assert.deepEqual(unchecked, ['CleanBrowsing Security Filter', 'CleanBrowsing Adult Filter', 'CleanBrowsing Family Filter']);
  assert.equal(serverHint(providers.quad9.servers[2]), 'No malware blocking. Checks DNSSEC.');
  assert.equal(
    serverHint(providers.cleanbrowsing.servers[0]),
    'Blocks phishing, spam and malware domains. Doesn’t check DNSSEC.',
  );
});

test('a server that doesn’t check DNSSEC is warned about, as the main server or the backup', () => {
  assert.equal(dnssecWarning(cloudflare), undefined);
  assert.equal(dnssecWarning(pick('custom', '', 'tls://dns.example')), undefined);
  assert.match(dnssecWarning(pick('cleanbrowsing', 'Family Filter')) ?? '', /^CleanBrowsing Family Filter doesn’t check DNSSEC/);
  const cb = pick('cleanbrowsing', 'Security Filter');
  assert.equal(backupDnssecWarning([quad9], 'parallel'), undefined);
  assert.match(backupDnssecWarning([cb], 'parallel') ?? '', /with both asked at once/);
  assert.match(backupDnssecWarning([cb], 'fallback') ?? '', /while the main server isn’t answering/);
});

test('plain DNS: one server is all its addresses, two the first of each, the main one’s first', () => {
  assert.deepEqual(plainServers([cloudflare]), ['1.1.1.1', '1.0.0.1', '2606:4700:4700::1111', '2606:4700:4700::1001']);
  assert.deepEqual(plainServers([cloudflare, pick('google', 'Default')]), [
    '1.1.1.1',
    '2606:4700:4700::1111',
    '8.8.8.8',
    '2001:4860:4860::8888',
  ]);
  assert.deepEqual(plainServers([pick('custom', '', '192.0.2.1, 192.0.2.2'), quad9]), [
    '192.0.2.1',
    '192.0.2.2',
    '9.9.9.9',
    '2620:fe::fe',
  ]);
});

test('a suggested backup filters like the main server and checks DNSSEC', () => {
  assert.deepEqual(suggestBackup(cloudflare), { provider: 'google', server: 'Default' });
  assert.deepEqual(suggestBackup(quad9), { provider: 'cloudflare', server: 'Security' });
  // nothing else blocks just what these do and checks DNSSEC (CleanBrowsing's Adult Filter doesn't check
  // it): the first other provider's closest, and the page warns that they filter differently
  assert.deepEqual(suggestBackup(pick('cloudflare', 'Family')), { provider: 'google', server: 'Default' });
  assert.deepEqual(suggestBackup(pick('adguard', 'Default')), { provider: 'cloudflare', server: 'Standard' });
});

test('short names, and the page’s sentence for each setup', () => {
  assert.equal(shortName(cloudflare), 'Cloudflare');
  assert.equal(shortName(pick('cloudflare', 'Family')), 'Cloudflare Family');
  const google = pick('google', 'Default');
  assert.equal(describe('auto', [cloudflare, google], 'parallel', 'doh'), 'Lookups go to your internet provider’s DNS servers.');
  assert.equal(describe('encrypted', [cloudflare], 'one', 'doh'), 'Lookups go encrypted over HTTPS to Cloudflare.');
  assert.equal(describe('encrypted', [cloudflare], 'one', 'doh3'), 'Lookups go encrypted over HTTP/3 to Cloudflare.');
  assert.equal(
    describe('encrypted', [cloudflare, google], 'parallel', 'dot'),
    'Each lookup goes encrypted over TLS to Cloudflare and Google at once; the first answer is used.',
  );
  assert.equal(
    describe('encrypted', [cloudflare, google], 'fallback', 'doh3'),
    'Lookups go encrypted over HTTP/3 to Cloudflare, and to Google only when Cloudflare fails or is slow.',
  );
  assert.equal(
    describe('static', [cloudflare, google], 'fallback', 'doh3'),
    'Lookups go unencrypted to Cloudflare, and to Google only when Cloudflare doesn’t answer.',
  );
});

test('what lookups are carried over: said only when both servers use it', () => {
  assert.equal(carrierOf([pick('adguard', 'Default')], 'doq'), 'QUIC');
  assert.equal(carrierOf([cloudflare, quad9], 'doh3'), 'HTTP/3');
  // OpenDNS falls back to DoH
  assert.equal(carrierOf([cloudflare, pick('opendns', 'Standard')], 'doh3'), undefined);
  assert.equal(carrierOf([pick('custom', '', 'h3://dns.example/dns-query'), quad9], 'doh'), 'HTTP/3');
  assert.equal(carrierOf([pick('custom', '', 'sdns://AQcAAAAAAAAA')], 'doh'), undefined);
  assert.equal(carrierOf([pick('custom', '', '')], 'doh'), undefined);
});

test('the encryption note names a second server that falls back to DNS over HTTPS, only then', () => {
  const adguard = pick('adguard', 'Default');
  const google = pick('google', 'Default');
  assert.equal(protoNote([adguard, google], 'doq'), 'Google doesn’t offer DNS over QUIC, so it uses DNS over HTTPS.');
  assert.equal(
    protoNote([cloudflare, pick('opendns', 'Standard')], 'doh3'),
    'OpenDNS doesn’t offer DNS over HTTP/3, so it uses DNS over HTTPS.',
  );
  assert.equal(protoNote([cloudflare, google], 'doh3'), undefined);
  assert.equal(protoNote([adguard, pick('controld', 'Malware')], 'doq'), undefined);
  assert.equal(protoNote([cloudflare, google], 'dot'), undefined);
  assert.equal(protoNote([adguard], 'doq'), undefined);
  assert.equal(protoNote([adguard, pick('custom', '', 'tls://dns.example')], 'doq'), undefined);
});

// ---- three to five servers ----

const google = pick('google', 'Default');
const adguardUnfiltered = pick('adguard', 'Unfiltered');

test('fastest of several: every server an upstream, asked at once, each provider bootstrapped', () => {
  assert.deepEqual(proxyServers([cloudflare, quad9, google], 'dot', 'parallel'), {
    upstream: ['tls://one.one.one.one', 'tls://dns.quad9.net', 'tls://dns.google'],
    fallback: [],
    bootstrap: ['1.1.1.1:53', '1.0.0.1:53', '9.9.9.9:53', '149.112.112.112:53', '8.8.8.8:53', '8.8.4.4:53'],
    mode: 'parallel',
  });
});

test('main + backups: the rest are dnsproxy’s fallbacks, in order, duplicates left out', () => {
  const s = proxyServers(
    [cloudflare, quad9, pick('custom', '', 'tls://dns.example'), pick('custom', '', 'tls://dns.quad9.net')],
    'dot',
    'fallback',
  );
  assert.deepEqual(s.upstream, ['tls://one.one.one.one']);
  assert.deepEqual(s.fallback, ['tls://dns.quad9.net', 'tls://dns.example']);
  assert.equal(s.mode, undefined);
});

test('a pasted list of custom servers: all asked at once', () => {
  const s = proxyServers(
    [
      pick('custom', '', 'https://a.example/dns-query'),
      pick('custom', '', 'tls://b.example'),
      pick('custom', '', 'quic://c.example'),
    ],
    'doh',
    'parallel',
  );
  assert.deepEqual(s.upstream, ['https://a.example/dns-query', 'tls://b.example', 'quic://c.example']);
  assert.deepEqual(s.bootstrap, ['1.1.1.1:53', '9.9.9.9:53']);
  assert.equal(s.mode, 'parallel');
});

test('plain DNS with several servers: the first IPv4 and IPv6 address of each, in order', () => {
  assert.deepEqual(plainServers([cloudflare, google, quad9]), [
    '1.1.1.1',
    '2606:4700:4700::1111',
    '8.8.8.8',
    '2001:4860:4860::8888',
    '9.9.9.9',
    '2620:fe::fe',
  ]);
});

test('names in a list', () => {
  assert.equal(joinNames([]), '');
  assert.equal(joinNames(['A']), 'A');
  assert.equal(joinNames(['A', 'B']), 'A and B');
  assert.equal(joinNames(['A', 'B', 'C']), 'A, B and C');
});

test('custom servers go by their host, or their addresses for plain DNS', () => {
  assert.equal(shortName(pick('custom', '', 'https://dns.example/dns-query')), 'dns.example');
  assert.equal(shortName(pick('custom', '', 'tls://[2001:db8::53]:853')), '[2001:db8::53]');
  assert.equal(shortName(pick('custom', '', '192.0.2.1,192.0.2.2')), '192.0.2.1, 192.0.2.2');
  assert.equal(shortName(pick('custom', '', 'sdns://AQcAAAAAAAAA')), 'your custom server');
  assert.equal(shortName(pick('custom', '', '')), 'your custom server');
});

test('the sentence for three or more servers', () => {
  assert.equal(
    describe('encrypted', [cloudflare, quad9, google], 'parallel', 'dot'),
    'Each lookup goes encrypted over TLS to Cloudflare, Quad9 and Google at once; the first answer is used.',
  );
  assert.equal(
    describe('encrypted', [cloudflare, quad9, google], 'fallback', 'doh'),
    'Lookups go encrypted over HTTPS to Cloudflare, and to Quad9 and Google at once only when Cloudflare fails or is slow.',
  );
  assert.equal(
    describe('static', [cloudflare, quad9, google], 'fallback', 'doh'),
    'Lookups go unencrypted to Cloudflare; when it doesn’t answer, to Quad9, then Google.',
  );
  // one server: the rest (kept for later) aren't said
  assert.equal(describe('encrypted', [cloudflare, quad9], 'one', 'doh'), 'Lookups go encrypted over HTTPS to Cloudflare.');
});

test('filtering warnings over three or more servers', () => {
  // all alike: nothing to say
  assert.equal(filterWarning([cloudflare, pick('quad9', 'Unsecured'), adguardUnfiltered], 'parallel'), undefined);
  assert.equal(
    filterWarning([cloudflare, pick('quad9', 'Unsecured'), quad9], 'parallel'),
    'Cloudflare Standard blocks nothing, Quad9 Unsecured blocks nothing, Quad9 Recommended blocks malware. With them all asked at once, whether those sites load depends on which answers first.',
  );
  assert.match(
    filterWarning([cloudflare, quad9, pick('custom', '', 'tls://dns.example')], 'parallel') ?? '',
    /^Check that all 3 servers block the same sites: with them all asked at once/,
  );
  // backups: each one that lets something through, and the ones that can't be checked
  assert.equal(
    filterWarning(
      [
        pick('cloudflare', 'Family'),
        quad9,
        google,
        pick('custom', '', 'tls://dns.example'),
        pick('custom', '', 'tls://dns2.example'),
      ],
      'fallback',
    ),
    "Check that dns.example and dns2.example block what Cloudflare Family blocks: their answers are used while the main server isn't answering. " +
      "While Cloudflare Family isn't answering, adult content can get through Quad9 Recommended, which doesn't block it. " +
      "While Cloudflare Family isn't answering, malware and adult content can get through Google Default, which doesn't block them.",
  );
  assert.equal(filterWarning([cloudflare, quad9, pick('custom', '', 'tls://dns.example')], 'fallback'), undefined);
});

test('DNSSEC and encryption notes name every server they’re about', () => {
  const cb1 = pick('cleanbrowsing', 'Security Filter');
  assert.equal(
    backupDnssecWarning([quad9, cb1], 'parallel'),
    'CleanBrowsing Security Filter doesn’t check DNSSEC: with them all asked at once, a forged answer it passes on could be the one used.',
  );
  assert.equal(
    backupDnssecWarning([pick('cleanbrowsing', 'Family Filter'), cb1], 'fallback'),
    'CleanBrowsing Family Filter and CleanBrowsing Security Filter don’t check DNSSEC: while the main server isn’t answering, a forged answer wouldn’t be caught.',
  );
  assert.equal(
    protoNote([pick('adguard', 'Default'), google, quad9, pick('controld', 'Malware')], 'doq'),
    'Google and Quad9 don’t offer DNS over QUIC, so they use DNS over HTTPS.',
  );
  assert.equal(carrierOf([cloudflare, quad9, google], 'dot'), 'TLS');
  assert.equal(carrierOf([cloudflare, quad9, pick('opendns', 'Standard')], 'doh3'), undefined);
});

test('the next suggestion skips providers already in use', () => {
  assert.deepEqual(suggestBackup(cloudflare, ['google']), { provider: 'quad9', server: 'Unsecured' });
  assert.deepEqual(suggestBackup(cloudflare, ['google', 'quad9']), { provider: 'adguard', server: 'Unfiltered' });
});
