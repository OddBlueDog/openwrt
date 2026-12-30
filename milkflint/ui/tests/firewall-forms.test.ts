// The Firewall page's sheet forms as schemas: a traffic rule's, a NAT
// rule's, a zone's and the defaults', each message as the sheets showed it.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { FirewallData } from '../src/features/firewall/api.ts';
import { parseFirewall, scheduleText } from '../src/features/firewall/model.ts';
import { natChanges, natFormOf, natFormSchema } from '../src/features/firewall/nat-form.ts';
import { formOf, previewSchedule, ruleChanges, ruleFormSchema } from '../src/features/firewall/rule-form.ts';
import {
  defaultsFormOf,
  defaultsFormSchema,
  zoneChanges,
  type ZoneForm,
  zoneForm,
  zoneFormSchema,
} from '../src/features/firewall/zone-form.ts';
import { formErrors } from '../src/lib/form/errors.ts';
import { section } from './uci-fixture.ts';

const cfg = parseFirewall([
  section('defaults', 'cfg01', { input: 'REJECT', output: 'ACCEPT', forward: 'REJECT', synflood_protect: '1' }),
  section('zone', 'lan', { name: 'lan', network: ['lan'], input: 'ACCEPT', output: 'ACCEPT', forward: 'ACCEPT' }),
  section('zone', 'wan', {
    name: 'wan',
    network: ['wan', 'wan6'],
    input: 'REJECT',
    output: 'ACCEPT',
    forward: 'REJECT',
    masq: '1',
  }),
]);

test('a new rule from the internet to the router: a name, then ports or the tick', () => {
  const schema = ruleFormSchema(cfg);
  const f = formOf(undefined, undefined, undefined);
  assert.deepEqual(formErrors(schema, f), {
    name: 'A short name, e.g. Allow-WireGuard.',
    open: 'Add the ports it needs, or tick to open every port.',
  });
  const named = { ...f, name: 'Allow-WireGuard', proto: ['udp'] };
  assert.deepEqual(formErrors(schema, { ...named, openAll: true }), {});
  assert.deepEqual(
    formErrors(schema, { ...named, conds: { dest_port: { include: ['51820'], exclude: [], excluding: false } } }),
    {},
  );
});

test('editing a rule leaves the original times, VLAN, marking, exclusions and LuCI options alone', () => {
  const s = section('rule', 'video', {
    name: 'Video',
    src: 'vlan20',
    dest: 'wg0',
    proto: 'UDP',
    src_ip: '! 192.168.20.16',
    target: 'DSCP',
    set_dscp: 'AF41',
    ipset: 'media',
    enabled: '1',
    start_time: '09:00:15',
    stop_time: '17:59:59',
    weekdays: 'mon wed fri',
  });
  const rule = parseFirewall([s]).rules[0];
  assert.ok(rule);
  assert.equal(scheduleText(rule.schedule), '09:00:15–17:59:59, Mon, Wed, Fri');
  const saved = formOf(rule, s, undefined);
  assert.equal(scheduleText(previewSchedule(saved, saved, rule.schedule)), '09:00:15–17:59:59, Mon, Wed, Fri');
  const later = { ...saved, schedule: { ...saved.schedule, start: '10:00' } };
  assert.equal(scheduleText(previewSchedule(later, saved, rule.schedule)), '10:00–17:59:59, Mon, Wed, Fri');
  assert.deepEqual(ruleChanges(saved, { saved, section: s }), []);
  assert.deepEqual(ruleChanges({ ...saved, name: 'Class' }, { saved, section: s }), [
    { op: 'set', config: 'firewall', section: 'video', values: { name: 'Class' } },
  ]);
  assert.deepEqual(ruleChanges(later, { saved, section: s }), [
    { op: 'set', config: 'firewall', section: 'video', values: { start_time: '10:00:00' } },
  ]);
});

test('a weekday-only rule stays all day on edit and Always clears even an explicit seven-day schedule', () => {
  for (const weekdays of ['Sat Sun', 'Mon Tue Wed Thu Fri Sat Sun']) {
    const s = section('rule', 'bedtime', { name: 'Bedtime', src: 'lan', dest: '*', target: 'REJECT', weekdays });
    const saved = formOf(parseFirewall([s]).rules[0], s, undefined);
    assert.deepEqual(ruleChanges({ ...saved, target: 'DROP' }, { saved, section: s }), [
      { op: 'set', config: 'firewall', section: 'bedtime', values: { target: 'DROP' } },
    ]);
    assert.deepEqual(ruleChanges({ ...saved, scheduled: false }, { saved, section: s }), [
      { op: 'unset', config: 'firewall', section: 'bedtime', options: ['weekdays'] },
    ]);
  }
});

test('a leading ! excludes the entire list of days in the summary and editor, without rewriting the original rule', () => {
  for (const weekdays of ['!Sat Sun', '! Saturday Sunday', '!sun sat sun']) {
    const s = section('rule', 'work', { name: 'Work', src: 'lan', dest: 'wan', target: 'REJECT', weekdays });
    const [rule] = parseFirewall([s]).rules;
    assert.ok(rule);
    assert.equal(scheduleText(rule.schedule), 'all day, Mon–Fri');
    const saved = formOf(rule, s, undefined);
    assert.deepEqual(saved.schedule.days, ['Mon', 'Tue', 'Wed', 'Thu', 'Fri']);
    assert.equal(scheduleText(previewSchedule(saved, saved, rule.schedule)), 'all day, Mon–Fri');
    assert.equal(previewSchedule({ ...saved, scheduled: false }, saved, rule.schedule), undefined);
    assert.deepEqual(ruleChanges({ ...saved, name: 'Focus' }, { saved, section: s }), [
      { op: 'set', config: 'firewall', section: 'work', values: { name: 'Focus' } },
    ]);
    assert.deepEqual(ruleChanges({ ...saved, schedule: { ...saved.schedule, days: ['Wed'] } }, { saved, section: s }), [
      { op: 'set', config: 'firewall', section: 'work', values: { weekdays: 'Wed' } },
    ]);
  }
});

test('a rule with the short times fw4 takes can be edited, and keeps them until they change', () => {
  for (const [start_time, stop_time, start, stop] of [
    ['7:00:00', '9:30', '07:00', '09:30'],
    ['8:5', '17', '08:05', '17:00'],
  ] as const) {
    const s = section('rule', 'homework', { name: 'Homework', src: 'lan', dest: 'wan', target: 'REJECT', start_time, stop_time });
    const rule = parseFirewall([s]).rules[0];
    assert.ok(rule);
    const saved = formOf(rule, s, undefined);
    assert.deepEqual([saved.schedule.start, saved.schedule.stop], [start, stop]);
    assert.deepEqual(formErrors(ruleFormSchema(cfg), saved), {});
    assert.deepEqual(ruleChanges({ ...saved, name: 'Study' }, { saved, section: s }), [
      { op: 'set', config: 'firewall', section: 'homework', values: { name: 'Study' } },
    ]);
    assert.deepEqual(ruleChanges({ ...saved, schedule: { ...saved.schedule, stop: '10:00' } }, { saved, section: s }), [
      { op: 'set', config: 'firewall', section: 'homework', values: { stop_time: '10:00:00' } },
    ]);
  }
});

test('fw4’s other names for TCP and UDP: a rule with ports can be edited, and stays as stored', () => {
  for (const proto of ['tcpudp', 'TCPUDP', '6 17', ['tcpudp']]) {
    const s = section('rule', 'game', { name: 'Game', src: 'wan', target: 'ACCEPT', dest_port: '3074', proto });
    const rule = parseFirewall([s]).rules[0];
    assert.deepEqual(rule?.proto, ['tcp', 'udp']);
    const saved = formOf(rule, s, undefined);
    assert.deepEqual(formErrors(ruleFormSchema(cfg), saved), {});
    assert.deepEqual(ruleChanges({ ...saved, name: 'Console' }, { saved, section: s }), [
      { op: 'set', config: 'firewall', section: 'game', values: { name: 'Console' } },
    ]);
  }
});

test('a rule that opens every port says so whichever way its protocol is written', () => {
  for (const proto of ['tcpudp', 'any', '6', '17', 'all', 'tcp']) {
    const f = { ...formOf(undefined, undefined, undefined), name: 'Open', proto: [proto] };
    assert.deepEqual(Object.keys(formErrors(ruleFormSchema(cfg), f)), ['open'], proto);
  }
  assert.deepEqual(
    formErrors(ruleFormSchema(cfg), { ...formOf(undefined, undefined, undefined), name: 'Ping', proto: ['icmp'] }),
    {},
  );
});

test('a rule’s conditions: values that don’t fit, ports without a protocol that has them, the family', () => {
  const schema = ruleFormSchema(cfg);
  const f = { ...formOf(undefined, undefined, undefined), name: 'x', openAll: true };
  assert.equal(
    formErrors(schema, { ...f, conds: { dest_port: { include: ['http'], exclude: [], excluding: false } } })['dest_port'],
    '“http” doesn’t fit here.',
  );
  assert.equal(
    formErrors(schema, { ...f, proto: ['icmp'], conds: { dest_port: { include: ['80'], exclude: [], excluding: false } } })[
      'dest_port'
    ],
    'Ports need TCP or UDP (or SCTP) as the protocol.',
  );
  assert.equal(
    formErrors(schema, { ...f, family: 'ipv4', conds: { src_ip: { include: ['2001:db8::1'], exclude: [], excluding: false } } })[
      'src_ip'
    ],
    'Only IPv4 addresses: the rule is for that only.',
  );
  assert.equal(formErrors(schema, { ...f, limit: 'fast' })['limit'], 'A rate like 10/second or 100/minute.');
  assert.equal(
    formErrors(schema, { ...f, src: '@router', dest: '@router' })['path'],
    'From the router to the router isn’t something a rule can match.',
  );
});

test('a section gone since its editor opened is never added again, nor its forwardings changed', () => {
  const at = (name: string) => [
    section('zone', `${name}z`, { name: 'iot', network: ['iot'], input: 'REJECT', output: 'ACCEPT', forward: 'REJECT' }),
    section('rule', `${name}r`, {
      name: 'TV',
      src: 'lan',
      dest: 'wan',
      proto: 'all',
      src_mac: '02:00:00:00:00:77',
      target: 'REJECT',
    }),
    section('nat', `${name}n`, { name: 'Office', src: 'wan', src_ip: '192.168.8.0/24', target: 'MASQUERADE' }),
  ];
  const before = parseFirewall(at('cfg0a'));
  const sections = at('cfg09');
  const data = { sections, cfg: parseFirewall(sections) } as FirewallData;
  const [zone] = before.zones;
  assert.ok(zone);
  assert.deepEqual(zoneChanges({ ...zoneForm(zone, data), input: 'DROP', to: ['wan'] }, zone, data), []);
  const rule = formOf(before.rules[0], undefined, undefined);
  assert.deepEqual(ruleChanges({ ...rule, name: 'Renamed' }, { saved: rule, section: undefined }), []);
  const nat = natFormOf(before.nats[0], before);
  assert.deepEqual(natChanges({ ...nat, name: 'Renamed' }, { saved: nat, section: undefined }), []);
});

test('an edit of a NAT rule writes only what changed, not what its form can’t hold', () => {
  for (const proto of ['tcpudp', 'icmp', 'udp tcp', undefined]) {
    const s = section('nat', 'out', { name: 'Office', src: 'wan', src_ip: '192.168.8.0/24', target: 'MASQUERADE' });
    if (proto !== undefined) s['proto'] = proto;
    const [nat] = parseFirewall([s]).nats;
    const opened = { saved: natFormOf(nat, cfg), section: s };
    assert.deepEqual(natChanges(opened.saved, opened), []);
    assert.deepEqual(natChanges({ ...opened.saved, name: 'Lab' }, opened), [
      { op: 'set', config: 'firewall', section: 'out', values: { name: 'Lab' } },
    ]);
  }
});

test('a NAT rule: a name, single addresses, a source address for SNAT', () => {
  const f = natFormOf(undefined, cfg);
  assert.deepEqual(formErrors(natFormSchema, f), {
    name: 'A short name.',
    snatIp: 'The address to send from, e.g. 203.0.113.9.',
  });
  assert.deepEqual(formErrors(natFormSchema, { ...f, name: 'Office', snatIp: '203.0.113.9', srcIp: '10.0.0.1 10.0.0.2' }), {
    srcIp: 'One address or network.',
  });
  assert.deepEqual(formErrors(natFormSchema, { ...f, name: 'Office', target: 'MASQUERADE', proto: 'tcp', destPort: '0' }), {
    destPort: 'A port (1–65535) or a range like 8000-8010.',
  });
  // IPv6 SNAT accepts an IPv6 snatIp and enforces address family consistency
  assert.deepEqual(
    formErrors(natFormSchema, {
      ...f,
      name: 'V6Out',
      family: 'ipv6',
      srcIp: 'fd00:1::/64',
      snatIp: '2001:db8::9',
    }),
    {},
  );
  assert.equal(
    formErrors(natFormSchema, { ...f, name: 'V6Out', family: 'ipv6', srcIp: '192.168.1.0/24', snatIp: '203.0.113.9' })['snatIp'],
    'Only IPv6 addresses: the rule is for that only.',
  );
  assert.equal(
    formErrors(natFormSchema, { ...f, name: 'V6Out', family: 'ipv6', srcIp: '192.168.1.0/24', snatIp: '2001:db8::9' })['srcIp'],
    'Only IPv6 addresses: the rule is for that only.',
  );
});

test('a new zone needs a name fw4 takes that no zone has; an existing zone keeps its own', () => {
  const form: ZoneForm = {
    name: '',
    networks: [],
    input: 'REJECT',
    output: 'ACCEPT',
    forward: 'REJECT',
    masq: false,
    mtuFix: false,
    to: [],
    from: [],
  };
  assert.equal(
    formErrors(zoneFormSchema(undefined, cfg), form)['name'],
    'Up to 11 letters, digits and _, starting with a letter.',
  );
  assert.equal(
    formErrors(zoneFormSchema(undefined, cfg), { ...form, name: 'lan' })['name'],
    'There’s a zone with that name already.',
  );
  assert.deepEqual(formErrors(zoneFormSchema(undefined, cfg), { ...form, name: 'iot' }), {});
  assert.deepEqual(formErrors(zoneFormSchema(cfg.zones[0], cfg), { ...form, name: 'lan' }), {});
});

test('the defaults: the SYN rate is checked once it’s changed', () => {
  const was = defaultsFormOf(cfg.defaults);
  const schema = defaultsFormSchema(was);
  assert.deepEqual(formErrors(schema, was), {});
  assert.equal(formErrors(schema, { ...was, synRate: 'lots' })['synRate'], 'A whole number of new connections a second.');
});
