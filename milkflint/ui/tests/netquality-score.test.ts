// Network Quality's score when a DNS server's address isn't known: it wasn't
// asked, which is neither a slow answer nor a lost one.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { Sample } from '../src/features/network-quality/api.ts';
import { summarize, summarizeDnsServer } from '../src/features/network-quality/score.ts';

const round = (i: number, over: Partial<Sample>): Sample => ({ t: i * 5, gateway: 1, internet: 10, dns: 5, ...over });
const rounds = (n: number, over: Partial<Sample>): Sample[] => Array.from({ length: n }, (_, i) => round(i, over));

test('a main DNS server that couldn’t be asked is left out of the score; one that didn’t answer counts against it', () => {
  const unasked = summarize(rounds(12, { dns: null, dns_asked: false, dns_servers: { b: 6 } }));
  assert.equal(unasked.score, 100);
  assert.deepEqual([unasked.probes.dns.asked, unasked.probes.dns.loss], [0, 0]);

  // no server's address is known: names can't be looked up, which is no healthy line
  const none = summarize(rounds(12, { dns: null, dns_asked: false, dns_servers: {} }));
  assert.equal(none.score, 85);
  assert.deepEqual([unasked.dnsLeftOut, none.dnsLeftOut], [true, false]);

  const silent = summarize(rounds(12, { dns: null, dns_servers: { a: null, b: 6 } }));
  assert.equal(silent.score, 85);
  assert.deepEqual([silent.probes.dns.asked, silent.probes.dns.loss], [12, 1]);
});

test('once its address is found, only the rounds that asked it count', () => {
  const found = [...rounds(6, { dns: null, dns_asked: false }), round(6, { dns: 5 }), round(7, { dns: null })];
  const { dns } = summarize(found).probes;
  assert.deepEqual([dns.asked, dns.answered, dns.loss, dns.typical], [2, 1, 0.5, 5]);
});

test('the score uses the main server alone, however the others do', () => {
  const of = (b: number | null): number | undefined => summarize(rounds(12, { dns_servers: { a: 5, b } })).score;
  assert.equal(of(6), of(null));
  assert.equal(of(6), 100);
});

test('a server is summed up over the rounds that asked it', () => {
  const samples = [round(0, { dns_servers: {} }), round(1, { dns_servers: { a: 7 } }), round(2, {})];
  const { asked, answered, typical } = summarizeDnsServer(samples, 'a');
  assert.deepEqual([asked, answered, typical], [1, 1, 7]);
  assert.equal(summarizeDnsServer(samples, 'b').asked, 0);
});
