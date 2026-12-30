import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { Conn } from '../src/features/lan/connections-api.ts';
import { indexDevices } from '../src/features/priorities/priority-candidates.ts';
import type { PriorityContext } from '../src/features/priorities/priority-context.ts';
import { classShare, shareIssues, type Lines } from '../src/features/sqm/priority-diagnostics.ts';
import { newRule, type PriorityRule } from '../src/features/priorities/priority-presets.ts';
import type { QueueHistory } from '../src/features/sqm/priority-queues.ts';
import { coveringRule, silentReason } from '../src/features/priorities/priority-reasons.ts';

const mac = '02:00:00:00:00:50';
const console_ = { mac, name: 'Console', ips: ['192.168.1.50', 'fd00::50'] };
const tablet = { mac: '02:00:00:00:00:60', name: 'Tablet', ips: ['192.168.2.60'] };
const context: PriorityContext = {
  routerAddresses: ['192.168.1.1'],
  localPrefixes: ['192.168.1.0/24', '192.168.2.0/24', 'fd00::/64'],
  remoteAccessPrefixes: [],
  sourceNetworks: [
    { prefix: '192.168.1.0/24', network: 'lan', main: true },
    { prefix: 'fd00::/64', network: 'lan', main: true },
    { prefix: '192.168.2.0/24', network: 'guest', main: false },
  ],
  routeSkips: [],
  zones: { lan: ['lan'], guest: ['guest'] },
  hasDscpRules: false,
};
const game: PriorityRule = { ...newRule(mac), name: 'Game', protocol: 'udp', ports: '3074', priority: 'gaming', matchDscp: 0 };

test('a silent rule names the first cause the settings establish, and none when there is none', () => {
  // nothing wrong that the page can see: the app may not be running
  assert.equal(silentReason(game, console_, true, context), undefined);
  assert.equal(silentReason({ ...game, device: 'any' }, undefined, true, context), undefined);
  assert.equal(silentReason({ ...game, device: '192.168.1.0/24' }, undefined, true, context), undefined);

  // Send through a VPN names the device: by its MAC, whatever the rule names it by
  const vpn = { ...context, routeSkips: [{ zone: 'lan', only: [mac], except: [] }] };
  const markedRoute = silentReason(game, console_, true, vpn);
  assert.equal(markedRoute?.kind, 'route');
  assert.equal(markedRoute.policy, 'vpn-client');
  const exit = silentReason(game, console_, true, { ...context, routeSkips: [{ exit: 'lan' }] });
  assert.equal(exit?.kind, 'route');
  assert.equal(exit.policy, 'tailscale');
  assert.equal(silentReason({ ...game, device: '192.168.1.50' }, console_, true, vpn)?.kind, 'route');
  assert.equal(silentReason({ ...game, device: tablet.mac }, tablet, true, vpn), undefined);
  // a subnet or Any device still reaches the other devices
  assert.equal(silentReason({ ...game, device: 'any' }, undefined, true, vpn), undefined);
  // a rule for every zone reaches a device whose address isn't known
  const everyone = { ...context, routeSkips: [{ zone: undefined, only: [], except: [] }] };
  assert.equal(silentReason(game, undefined, true, everyone)?.kind, 'route');

  // a main-network gaming preset for a device on the guest network
  const preset = { ...newRule(tablet.mac, true), ports: '3074' };
  assert.equal(silentReason(preset, tablet, true, context)?.kind, 'guest');
  assert.equal(silentReason({ ...preset, device: mac }, console_, true, context), undefined);
  assert.equal(silentReason({ ...game, device: tablet.mac }, tablet, true, context), undefined, 'explicit rules run there');

  // Existing DSCP waits for a mark the device has to set itself
  const marked = silentReason({ ...game, matchDscp: 46 }, console_, true, context);
  assert.equal(marked?.kind, 'mark');
  assert.match(marked.text, /EF/);
  assert.equal(silentReason({ ...game, matchDscp: undefined }, console_, true, context), undefined);

  // a device the router doesn't see: only once the list has been read, and only for one device
  assert.equal(silentReason(game, undefined, true, context)?.kind, 'absent');
  assert.equal(silentReason(game, undefined, false, context), undefined);
  assert.equal(silentReason({ ...game, device: '192.168.1.77' }, undefined, true, context)?.kind, 'absent');

  // the surest cause first
  assert.equal(silentReason({ ...game, matchDscp: 46 }, console_, true, vpn)?.kind, 'route');
});

const udp: Conn = {
  l3: 'ipv4',
  l4: 'udp',
  owner: '192.168.1.50',
  remote: '203.0.113.8',
  rport: 3074,
  lport: 45000,
  inbound: false,
  offloaded: false,
  state: null,
  in_bytes: 1,
  out_bytes: 1,
};

test('the rule that takes a connection follows the worker’s order, for the unmarked traffic most devices send', () => {
  const index = indexDevices([console_, tablet], context);
  const wide = {
    ...newRule('any'),
    name: 'All UDP 3000s',
    protocol: 'udp' as const,
    ports: '3000-3100',
    priority: 'video' as const,
  };
  const preset = { ...newRule(mac, true), name: 'Preset', ports: '3074' };
  // first match wins among explicit rules
  assert.equal(coveringRule(udp, [game, wide], index, context)?.index, 0);
  assert.equal(coveringRule(udp, [wide, game], index, context)?.index, 0);
  assert.equal(coveringRule(udp, [wide, game], index, context)?.rule.priority, 'video');
  // explicit rules run before the main network's presets, wherever the preset sits in the list
  assert.equal(coveringRule(udp, [preset, wide], index, context)?.index, 1);
  assert.equal(coveringRule(udp, [preset], index, context)?.index, 0);
  // passed over: disabled, another port, another device, and a rule waiting for a mark
  assert.equal(coveringRule(udp, [{ ...game, enabled: false }], index, context), undefined);
  assert.equal(coveringRule({ ...udp, rport: 5000 }, [game], index, context), undefined);
  assert.equal(coveringRule({ ...udp, owner: '192.168.2.60' }, [game], index, context), undefined);
  assert.equal(coveringRule(udp, [{ ...game, matchDscp: 46 }, wide], index, context)?.index, 1);
  // a guest device: no preset reaches it, an explicit rule does
  const guest = { ...udp, owner: '192.168.2.60' };
  assert.equal(coveringRule(guest, [{ ...preset, device: 'any' }], index, context), undefined);
  assert.equal(coveringRule(guest, [{ ...preset, device: 'any' }, wide], index, context)?.index, 1);
  // a policy-routed device meets no rule; nor does traffic that can't be a rule at all
  const vpn = { ...context, routeSkips: [{ zone: 'lan', only: [mac], except: [] }] };
  assert.equal(coveringRule(udp, [game, wide], index, vpn), undefined);
  assert.equal(coveringRule({ ...udp, inbound: true }, [wide], index, context), undefined);
  assert.equal(coveringRule({ ...udp, remote: '192.168.1.9' }, [wide], index, context), undefined);
});

function line(limit: number | undefined, rates: (number | undefined)[], mode: QueueHistory['mode'] = 'diffserv4'): QueueHistory {
  return {
    mode,
    limit,
    latest: { classes: rates.map((rate) => ({ rate })) },
  } as unknown as QueueHistory;
}

test('a class is flagged only when it arrives faster than the share it keeps its priority for', () => {
  assert.equal(classShare[3]?.fraction, 0.25);
  assert.equal(classShare[2]?.fraction, 0.5);
  assert.equal(classShare[1], undefined);
  assert.equal(classShare[0], undefined);
  const lines = (down: QueueHistory | undefined, up?: QueueHistory): Lines => ({ Download: down, Upload: up });
  // a 100 Mbit/s line: a quarter is 25, half is 50
  assert.deepEqual(shareIssues(lines(line(100e6, [1e6, 80e6, 50e6, 25e6]))), []);
  const voice = shareIssues(lines(line(100e6, [0, 0, 0, 26e6])));
  assert.equal(voice.length, 1);
  const first = voice[0];
  assert.ok(first);
  assert.equal(first.tin, 3);
  assert.equal(first.side, 'Download');
  assert.equal(first.action, 'activity');
  assert.equal(first.evidence, 'Download · Voice & games is above a quarter of the line. The extra loses its priority.');
  const both = shareIssues(lines(line(100e6, [0, 0, 51e6, 30e6]), line(10e6, [0, 0, 0, 3e6])));
  assert.deepEqual(
    both.map((i) => [i.side, i.tin]),
    [
      ['Download', 3],
      ['Download', 2],
      ['Upload', 3],
    ],
  );
  // the text doesn't change from reading to reading, so it can be timed before it is shown
  assert.equal(shareIssues(lines(line(100e6, [0, 0, 0, 40e6])))[0]?.evidence, first.evidence);
  // Normal and Background have no share to exceed, and nothing is said without a limit, a reading or Diffserv4
  assert.deepEqual(shareIssues(lines(line(100e6, [99e6, 99e6, 0, 0]))), []);
  assert.deepEqual(shareIssues(lines(line(undefined, [0, 0, 0, 80e6]))), []);
  assert.deepEqual(shareIssues(lines(line(100e6, [0, 0, 0, undefined]))), []);
  assert.deepEqual(shareIssues(lines(line(100e6, [80e6], 'besteffort'))), []);
  assert.deepEqual(shareIssues(lines(undefined)), []);
});
