// The DNS page's opening answer and its More settings summary: who devices
// ask, where the router sends lookups and whether that's encrypted, and what
// the cache and protection do, all from the saved settings.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { dnsAnswer, moreSummary, outsideNote } from '../src/features/dns/answer.ts';
import type { DnsForm } from '../src/features/dns/model.ts';

const form = (over: Partial<DnsForm> = {}): DnsForm => ({
  mode: 'auto',
  provider: 'cloudflare',
  server: 'Standard',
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

test('dns answer: devices ask the router, AdGuard Home, or their own server', () => {
  const router = dnsAnswer(form(), '192.168.1.1', false).devices;
  assert.equal(router.who, 'router');
  assert.match(router.text, /192\.168\.1\.1/);
  assert.match(router.text, /name\.lan/);
  assert.equal(dnsAnswer(form(), '192.168.1.1', true).devices.who, 'adguard');
  // their own server wins over AdGuard Home: the home network's devices skip it
  const own = dnsAnswer(form({ devices: { own: true, ipv4: '192.168.1.53', ipv6: 'fd00::53' } }), '192.168.1.1', true).devices;
  assert.equal(own.who, 'own');
  assert.match(own.text, /192\.168\.1\.53, fd00::53/);
});

test('dns answer: where lookups go, and whether encrypted', () => {
  const auto = dnsAnswer(form(), '192.168.1.1', false).upstream;
  assert.deepEqual([auto.value, auto.encrypted], ['Your provider', false]);
  const plain = dnsAnswer(form({ mode: 'static' }), '192.168.1.1', false).upstream;
  assert.deepEqual([plain.value, plain.encrypted], ['Cloudflare', false]);
  assert.match(plain.text, /unencrypted/);
  const two = dnsAnswer(
    form({ mode: 'encrypted', pair: 'parallel', others: [{ key: 's2', provider: 'quad9', server: 'Unsecured', custom: '' }] }),
    '192.168.1.1',
    false,
  ).upstream;
  assert.equal(two.encrypted, true);
  assert.match(two.value, /^Cloudflare and Quad9/);
  assert.equal(
    dnsAnswer(form({ mode: 'encrypted', proto: 'doh3' }), '192.168.1.1', false).upstream.text,
    'Lookups go encrypted over HTTP/3 to Cloudflare.',
  );
  assert.equal(
    dnsAnswer(form({ mode: 'static', provider: 'custom', custom: '192.0.2.53' }), '192.168.1.1', false).upstream.value,
    '192.0.2.53',
  );
  assert.equal(
    dnsAnswer(form({ mode: 'static', provider: 'custom', custom: '' }), '192.168.1.1', false).upstream.value,
    'Your custom server',
  );
  // three or more: the first and how many more, every one in the sentence
  const four = dnsAnswer(
    form({
      mode: 'encrypted',
      pair: 'parallel',
      others: [
        { key: 's2', provider: 'quad9', server: 'Unsecured', custom: '' },
        { key: 's3', provider: 'google', server: 'Default', custom: '' },
        { key: 's4', provider: 'custom', server: '', custom: 'https://dns.example/dns-query' },
      ],
    }),
    '192.168.1.1',
    false,
  ).upstream;
  assert.equal(four.value, 'Cloudflare and 3 more');
  assert.equal(
    four.text,
    'Each lookup goes encrypted over HTTPS to Cloudflare, Quad9 Unsecured, Google and dns.example at once; the first answer is used.',
  );
});

test('dns answer: blocking devices’ own DNS over TLS is said, and in More settings’ summary', () => {
  assert.match(
    dnsAnswer(form({ blockDot: true }), '192.168.1.1', false).protection.text,
    /Blocks their own DNS over TLS and QUIC\./,
  );
  assert.doesNotMatch(dnsAnswer(form(), '192.168.1.1', false).protection.text, /Blocks/);
  assert.equal(
    moreSummary(form({ blockDot: true }), { uncovered: false, invalid: false, otherExceptions: 0 }),
    'blocks their DNS over TLS',
  );
  // off while devices use their own server
  const own = form({ blockDot: true, devices: { own: true, ipv4: '192.168.1.53', ipv6: '' } });
  assert.doesNotMatch(dnsAnswer(own, '192.168.1.1', false).protection.text, /Blocks/);
  assert.equal(moreSummary(own, { uncovered: false, invalid: false, otherExceptions: 0 }), undefined);
  // nor while the router asks a server on your network
  const local = form({ blockDot: true, mode: 'static', provider: 'custom', custom: '192.168.1.53' });
  assert.doesNotMatch(dnsAnswer(local, '192.168.1.1', false).protection.text, /Blocks/);
});

test('dns answer: the cache and protection in a line', () => {
  const on = dnsAnswer(form({ quick: true, keepHours: '12', intercept: true }), '192.168.1.1', false).protection;
  assert.equal(on.value, 'Cache on');
  assert.match(on.text, /1,000 answers, and reuses expired ones for up to 12 hours\./);
  assert.match(on.text, /Catches devices with their own DNS\./);
  assert.match(on.text, /Rebinding protection on\./);
  const off = dnsAnswer(
    form({ cacheOn: false, rebind: false, devices: { own: true, ipv4: '192.168.1.53', ipv6: '' } }),
    '192.168.1.1',
    false,
  ).protection;
  assert.equal(off.value, 'Cache off');
  // catching is off while devices use their own server: nothing said about it
  assert.doesNotMatch(off.text, /catch/i);
  assert.match(off.text, /Rebinding protection off\./);
  // an empty size is the default
  assert.match(dnsAnswer(form({ cacheSize: '' }), '192.168.1.1', false).protection.text, /1,000 answers/);
});

test('dns more settings summary: only what isn’t usual', () => {
  assert.equal(moreSummary(form(), { uncovered: false, invalid: false, otherExceptions: 0 }), undefined);
  assert.equal(
    moreSummary(
      form({ rebind: false, domain: 'home', records: [{ key: 'a', section: 'cfg1', name: 'nas', ip: '192.168.1.20' }] }),
      { uncovered: false, invalid: true, otherExceptions: 0 },
    ),
    'needs a fix · rebinding protection off · domain home · 1 custom name',
  );
  assert.equal(
    moreSummary(form({ intercept: true }), { uncovered: true, invalid: false, otherExceptions: 0 }),
    'not on every guest network yet · catches devices’ own DNS',
  );
  const exceptions = { rebindExceptions: 'plex.direct, nas.example.com' };
  assert.equal(moreSummary(form(exceptions), { uncovered: false, invalid: false, otherExceptions: 0 }), '2 rebinding exceptions');
  // those in force that the page can't show count too
  assert.equal(moreSummary(form(exceptions), { uncovered: false, invalid: false, otherExceptions: 1 }), '3 rebinding exceptions');
  assert.equal(moreSummary(form(), { uncovered: false, invalid: false, otherExceptions: 1 }), '1 rebinding exception');
  assert.equal(
    moreSummary(form({ ...exceptions, rebind: false }), { uncovered: false, invalid: false, otherExceptions: 2 }),
    'rebinding protection off',
  );
});

const ctrld = {
  how: 'forward',
  program: 'ctrld',
  addr: '127.0.0.1',
  port: 5354,
  file: '/tmp/dnsmasq.cfg01411c.d/ctrld.conf',
} as const;
const aghFront = { how: 'front', program: 'AdGuardHome', addr: '127.0.0.1', port: 53, file: null } as const;

test('dns answer: a DNS program set up outside MilkFlint', () => {
  // dnsmasq sends lookups to it: where they go, and the file that says so
  const a = dnsAnswer(form(), '192.168.1.1', false, ctrld);
  assert.equal(a.devices.who, 'router');
  assert.equal(a.upstream.value, 'ctrld');
  assert.equal(a.upstream.outside, true);
  assert.match(a.upstream.text, /127\.0\.0\.1#5354/);
  assert.match(a.upstream.text, /ctrld\.conf/);
  assert.doesNotMatch(a.upstream.text, /also/);
  // the DNS page's own servers as well: dnsmasq uses both
  assert.match(dnsAnswer(form({ mode: 'encrypted' }), '192.168.1.1', false, ctrld).upstream.text, /also/);
  // in place of dnsmasq on port 53: devices ask it
  const b = dnsAnswer(form(), '192.168.1.1', false, aghFront);
  assert.equal(b.devices.who, 'outside');
  assert.equal(b.devices.value, 'AdGuard Home');
  assert.match(b.devices.text, /port 53/);
  assert.equal(b.upstream.outside, undefined);
  // none: as before
  assert.equal(dnsAnswer(form(), '192.168.1.1', false, undefined).upstream.value, 'Your provider');
});

test('outside note: who handles DNS, and what choosing servers here does', () => {
  const n = outsideNote(ctrld, 'auto');
  assert.equal(n.title, 'ctrld handles DNS on this router');
  assert.match(n.text, /outside MilkFlint/);
  assert.match(n.text, /both/);
  // the card's status line says where lookups go, not the Automatic choice's provider
  assert.equal(n.status, 'Lookups go to ctrld, set up outside MilkFlint.');
  assert.equal(
    outsideNote(ctrld, 'encrypted').status,
    'Lookups go to ctrld, set up outside MilkFlint, and to the servers below.',
  );
  const f = outsideNote(aghFront, 'encrypted');
  assert.equal(f.title, 'AdGuard Home answers your devices’ lookups');
  assert.match(f.text, /port 53/);
  // what it passes on still goes where these settings say
  assert.equal(f.status, undefined);
  const u = outsideNote({ how: 'forward', program: null, addr: '127.0.0.1', port: 5300, file: '/etc/dnsmasq.conf' }, 'static');
  assert.equal(u.title, 'A DNS program on port 5300 handles DNS on this router');
});
