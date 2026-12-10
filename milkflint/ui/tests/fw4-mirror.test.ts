// tests/fw4-mirror.ts, what the household test takes fw4 to say: the cases
// it mirrors, worded as fw4 words them, and what the Firewall page makes of
// them (fw4Warnings). A router test checks it against the real fw4.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { fw4Warnings } from '../src/features/firewall/model.ts';
import { fw4Check, fw4Skipped } from './fw4-mirror.ts';
import { section } from './uci-fixture.ts';

const LAN = section('zone', 'lan', { name: 'lan', network: ['lan'] });
const WAN = section('zone', 'wan', { name: 'wan', network: ['wan'] });

test('a config with nothing wrong: fw4 says nothing but that nft takes it', () => {
  const fw = [LAN, WAN, section('forwarding', 'lan_wan', { src: 'lan', dest: 'wan' })];
  assert.equal(fw4Check(fw), 'Ruleset passes nftables check.');
});

test('a VPN tunnel that is off: its forwarding is skipped for its zone, though off itself, and the page leaves both out', () => {
  const fw = [
    LAN,
    WAN,
    section('zone', 'wg_out', { name: 'wg_out', network: ['wg_out'], enabled: '0' }),
    section('forwarding', 'wg_out_lan', { src: 'lan', dest: 'wg_out', enabled: '0' }),
    section('rule', 'wg_out_mark_lan', {
      name: 'Mark-VPN',
      src: 'lan',
      dest: '*',
      target: 'MARK',
      set_xmark: '0x10000000/0xf0000000',
      enabled: '0',
    }),
  ];
  const out = fw4Check(fw);
  assert.deepEqual(out.split('\n').slice(0, 4), [
    '[!] Section wg_out (wg_out) is disabled, ignoring section',
    '[!] Section wg_out_mark_lan (Mark-VPN) is disabled, ignoring section',
    "[!] Section wg_out_lan option 'dest' specifies invalid value 'wg_out'",
    '[!] Section wg_out_lan skipped due to invalid options',
  ]);
  assert.deepEqual(fw4Skipped(out), ['wg_out_lan']);
  assert.deepEqual(fw4Warnings(out, 0, fw), []);
});

test('sections that are on and that fw4 skips: the page shows each', () => {
  const fw = [
    section('ipset', 'off_set', { name: 'off_set', match: ['dest_ip'], enabled: '0' }),
    LAN,
    WAN,
    section('zone', 'guest', { name: 'guest', enabled: '0' }),
    section('rule', 'to_off', { src: 'lan', dest: 'guest', target: 'ACCEPT' }),
    section('rule', 'no_mark', { src: 'lan', dest: '*', target: 'MARK' }),
    section('rule', 'off_set_rule', { src: 'lan', dest: 'wan', ipset: '!off_set dest', target: 'DROP' }),
    section('forwarding', 'half', { src: 'lan' }),
    section('redirect', 'nowhere_from', { target: 'DNAT', dest: 'lan', dest_ip: '192.168.1.5', src_dport: '80' }),
  ];
  const out = fw4Check(fw);
  assert.deepEqual(fw4Skipped(out), ['half', 'no_mark', 'nowhere_from', 'off_set_rule', 'to_off']);
  const shown = fw4Warnings(out, 0, fw);
  assert.ok(shown.includes("Section to_off option 'dest' specifies invalid value 'guest'"), shown.join('\n'));
  assert.ok(shown.includes("Section no_mark must specify option 'set_mark' or 'set_xmark' for target 'mark'"));
  assert.ok(shown.includes("Section off_set_rule references unknown set 'off_set'"));
  assert.ok(shown.includes("Section half option 'dest' is mandatory but not set"));
  assert.ok(shown.includes('Section nowhere_from has no source specified'));
});

test('the page: an anonymous section that is off is known by @type[n]; nft’s error is shown', () => {
  const fw = [
    LAN,
    Object.assign(section('rule', 'cfg01', { name: 'Old', dest: 'gone' }), { '.anonymous': true }),
    Object.assign(section('rule', 'cfg02', { name: 'Older', dest: 'gone', enabled: '0' }), { '.anonymous': true }),
  ];
  const out = fw4Check(fw);
  assert.match(out, /Section @rule\[1\] \(Older\) option 'dest'/);
  assert.deepEqual(fw4Warnings(`${out}\nError: syntax error`, 1, fw), [
    "Section @rule[0] (Old) option 'dest' specifies invalid value 'gone'",
    'Section @rule[0] (Old) skipped due to invalid options',
    'The ruleset fails nftables’ check: Error: syntax error',
  ]);
});
