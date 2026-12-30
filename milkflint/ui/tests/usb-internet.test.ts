// A modem or tethered phone on the USB port: the netifd settings the Internet
// and Multi-WAN pages save for it, what going back to a cable leaves, and the
// Multi-WAN link it makes. The PIN is in none of them.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { type InternetForm, internetFormSchema, sqmQueueStops, sqmQueueTo, toChanges } from '../src/features/internet/model.ts';
import { wanZone } from '../src/features/multi-wan/sections.ts';
import { mainLink } from '../src/features/multi-wan/link-name.ts';
import { candidates, changes, type Config, label, newLine, planError, readPlan } from '../src/features/multi-wan/model.ts';
import { loadInternet } from '../src/features/internet/api.ts';
import { fakeRouter } from './fake-router.ts';
import { getCarrying, loadUsbConfig, type UsbStatus } from '../src/features/usb-internet/api.ts';
import { backupChanges, canManageBackup, changesLink, removeChanges } from '../src/features/usb-internet/backup.ts';
import {
  simProblem,
  strength,
  type UsbForm,
  usbForm,
  usbFormSchema,
  usbValues,
  withPlugged,
} from '../src/features/usb-internet/model.ts';
import { withModemAddresses } from '../src/lib/api/network.ts';
import { type Change, list, type Section, str } from '../src/lib/api/uci.ts';
import { formErrors } from '../src/lib/form/errors.ts';
import { applied, section } from './uci-fixture.ts';

const usb = (over: Partial<UsbForm> = {}): UsbForm => ({
  ...usbForm(undefined, null),
  usbKind: 'qmi',
  usbDevice: '/dev/cdc-wdm0',
  apn: 'everywhere',
  ...over,
});

const internet = (over: Partial<InternetForm> = {}): InternetForm => ({
  ...usb(),
  proto: 'usb',
  username: '',
  password: '',
  ipaddr: '',
  netmask: '255.255.255.0',
  gateway: '',
  staticDns: '',
  ipv6: true,
  wan6Exists: true,
  wan6Device: 'eth1',
  port: 'eth1',
  vlan: '',
  vlanSection: undefined,
  clientIdMode: 'text',
  clientId: '',
  sqmQueue: undefined,
  usbBackup: false,
  multiWanKind: '',
  ...over,
});

/** The network sections after `changes`. */
const network = (before: Record<string, Section[]>, ops: Change[]): Section[] => applied(before, ops)['network'] ?? [];

const cable = () => [
  section('interface', 'wan', { device: 'eth1', proto: 'pppoe', username: 'me', password: 'secret' }),
  section('interface', 'wan6', { device: '@wan', proto: 'dhcpv6' }),
];

test('a modem is saved as netifd’s own qmi, its PIN nowhere and roaming off', () => {
  const before = internet({ proto: 'pppoe', usbKind: '' });
  const after = network({ network: cable() }, toChanges(internet({ pin: '1234' }), before));
  const [wan, wan6] = after;
  assert.deepEqual(
    { ...wan },
    {
      ...section('interface', 'wan', {
        device: '/dev/cdc-wdm0',
        proto: 'qmi',
        apn: 'everywhere',
        pdptype: 'ipv4v6',
        mf_usb: '1',
        mf_port: 'eth1',
      }),
    },
  );
  assert.equal(str(wan6, 'disabled'), '1');
  assert.ok(!JSON.stringify(toChanges(internet({ pin: '1234' }), before)).includes('1234'));
});

test('each kind calls IPv4 alone by its own name, and only a sign-in saves one', () => {
  assert.equal(usbValues(usb({ ipType: 'ipv4' }))['pdptype'], 'ip');
  assert.equal(usbValues(usb({ usbKind: 'mbim', ipType: 'ipv4' }))['pdptype'], 'ipv4');
  assert.equal(usbValues(usb({ apnPassword: 'left over' }))['password'], undefined);
  const signed = usbValues(usb({ apnUser: 'web', apnPassword: 'web', roaming: true }));
  assert.equal(signed['auth'], 'pap');
  assert.equal(signed['username'], 'web');
  assert.equal(signed['allow_roaming'], '1');
});

test('a PIN set in LuCI stays until a new one is typed', () => {
  assert.ok(!('pincode' in usbValues(usb())));
  assert.ok('pincode' in usbValues(usb({ pin: '4321' })));
  assert.equal(usbValues(usb({ pin: '4321' }))['pincode'], undefined);
});

test('a phone is plain DHCP with IPv6 following it', () => {
  const before = internet({ proto: 'pppoe', usbKind: '' });
  const after = network({ network: cable() }, toChanges(internet({ usbKind: 'phone', usbDevice: 'usb0' }), before));
  assert.equal(str(after[0], 'proto'), 'dhcp');
  assert.equal(str(after[0], 'device'), 'usb0');
  assert.equal(str(after[0], 'apn'), undefined);
  assert.equal(str(after[1], 'device'), '@wan');
  assert.equal(str(after[1], 'disabled'), '0');
});

test('going back to the cable takes everything the USB port added', () => {
  const onUsb = applied(
    { network: cable() },
    toChanges(internet({ vlan: '911' }), internet({ proto: 'pppoe', usbKind: '', vlan: '911' })),
  );
  const back = network(onUsb, toChanges(internet({ proto: 'dhcp', vlan: '911' }), internet({ vlan: '911' })));
  assert.deepEqual({ ...back[0] }, { ...section('interface', 'wan', { device: 'eth1.911', proto: 'dhcp' }) });
  assert.equal(str(back[1], 'disabled'), '0');
});

test('saving needs something on the port, an APN for a modem and a PIN of digits', () => {
  assert.notEqual(formErrors(internetFormSchema, internet({ usbKind: '' }))['usbKind'], undefined);
  assert.notEqual(formErrors(internetFormSchema, internet({ apn: '' }))['apn'], undefined);
  assert.notEqual(formErrors(usbFormSchema, usb({ apn: 'two words' }))['apn'], undefined);
  assert.notEqual(formErrors(usbFormSchema, usb({ pin: '12' }))['pin'], undefined);
  assert.deepEqual(formErrors(usbFormSchema, usb({ usbKind: 'phone', apn: '' })), {});
});

const status = (over: Partial<UsbStatus> = {}): UsbStatus => ({
  kind: 'iphone',
  name: 'iPhone',
  device: 'eth2',
  shared: false,
  modem: null,
  ...over,
});

test('the USB port can’t be the connection while Multi-WAN has it as a second one', () => {
  assert.notEqual(formErrors(internetFormSchema, internet({ usbBackup: true }))['proto'], undefined);
  assert.deepEqual(formErrors(internetFormSchema, internet({ proto: 'dhcp', usbBackup: true })), {});
});

test('a VLAN typed before choosing USB neither blocks the save nor is kept as the cable’s', () => {
  const typed = internet({ vlan: '99999' });
  assert.deepEqual(formErrors(internetFormSchema, typed), {});
  assert.notEqual(formErrors(internetFormSchema, { ...typed, proto: 'dhcp' })['vlan'], undefined);
  const after = network({ network: cable() }, toChanges(typed, internet({ proto: 'pppoe', usbKind: '' })));
  assert.equal(str(after[0], 'mf_port'), 'eth1');
});

test('IPv6 that was off is still off after a modem', () => {
  const off = { ipv6: false };
  const onUsb = applied({ network: cable() }, toChanges(internet(off), internet({ proto: 'pppoe', usbKind: '', ...off })));
  assert.equal(str(onUsb['network']?.[0], 'mf_ipv6'), '0');
  const back = network(onUsb, toChanges(internet({ proto: 'dhcp', ...off }), internet(off)));
  assert.equal(str(back[0], 'mf_ipv6'), undefined);
  assert.equal(str(back[1], 'disabled'), '1');
});

test('Smart Queue goes with the connection to a modem and back, off, as its speeds are another line’s', () => {
  const queue = (on: string, enabled = '1'): Section => section('queue', 'eth1', { enabled, interface: on });
  const cabled = (on: string): InternetForm => internet({ proto: 'dhcp', vlan: '911', usbKind: '', sqmQueue: queue(on) });
  const moved = (f: InternetForm, before: InternetForm): Section[] =>
    applied({ network: cable(), sqm: [before.sqmQueue ?? queue('eth1')] }, toChanges(f, before))['sqm'] ?? [];
  for (const on of ['eth1', 'eth1.911']) {
    const [q] = moved(internet({ vlan: '911' }), cabled(on));
    assert.deepEqual([str(q, 'interface'), str(q, 'enabled')], ['wwan0', '0'], on);
  }
  const session = internet({ proto: 'pppoe', usbKind: '', sqmQueue: queue('pppoe-wan') });
  assert.equal(sqmQueueTo(internet({ usbKind: 'phone', usbDevice: 'eth2' }), session), 'eth2');
  const back = internet({ sqmQueue: queue('wwan0') });
  assert.equal(sqmQueueTo(internet({ proto: 'pppoe' }), back), 'pppoe-wan');
  assert.equal(str(moved(internet({ proto: 'dhcp' }), back)[0], 'interface'), 'eth1');
  // one on another device stays, on; one that’s off already doesn’t turn off
  const elsewhere = internet({ proto: 'dhcp', usbKind: '', sqmQueue: queue('lan4') });
  assert.equal(sqmQueueTo(internet(), elsewhere), undefined);
  assert.equal(sqmQueueStops(internet(), elsewhere), false);
  assert.equal(sqmQueueStops(internet(), { ...elsewhere, sqmQueue: queue('eth1', '0') }), false);
  assert.equal(sqmQueueStops(internet(), { ...elsewhere, sqmQueue: queue('eth1') }), true);
});

test('what’s plugged in fills only a form with nothing saved', () => {
  const empty = usbForm(undefined, null);
  assert.equal(withPlugged(empty, status()).usbKind, 'phone');
  assert.equal(withPlugged(empty, status()).usbDevice, 'eth2');
  assert.equal(withPlugged(usb(), status()).usbKind, 'qmi');
});

test('the SIM’s problem is said, and only the last try asks', () => {
  const modem = {
    sim: 'pin' as const,
    tries: 1,
    pin: 'lasttry' as const,
    busy: false,
    carrier: null,
    network: null,
    band: null,
    roaming: false,
    rsrp: null,
    rsrq: null,
    sinr: null,
  };
  assert.equal(simProblem(modem)?.ask, true);
  assert.equal(simProblem({ ...modem, pin: 'refused' })?.ask, false);
  assert.equal(simProblem({ ...modem, sim: 'ready' }), undefined);
  assert.deepEqual([strength(-80), strength(-100), strength(-115)], ['good', 'fair', 'weak']);
});

test('a modem’s address is read under its own name', () => {
  const [wan] = withModemAddresses([
    { interface: 'wan', up: true, proto: 'qmi' },
    { interface: 'wan_4', up: true, proto: 'dhcp', 'ipv4-address': [{ address: '100.64.1.2', mask: 30 }] },
  ]);
  assert.equal(wan?.['ipv4-address']?.[0]?.address, '100.64.1.2');
});

const multiWan = (): Config => ({
  network: [section('interface', 'lan', { device: 'br-lan' }), section('interface', 'wan', { device: 'eth1', proto: 'dhcp' })],
  firewall: [section('zone', 'outside', { name: 'wan', network: ['wan'] })],
  ports: [],
  mwan3: [section('globals', 'globals', { enabled: '0', mmx_mask: '0x3F00' })],
});

test('a modem as the backup: its own interface in wan’s zone, linked by the address it brings', () => {
  const c = multiWan();
  const zone = c.firewall[0];
  const added = applied({ network: c.network, firewall: c.firewall }, backupChanges(usb(), { network: c.network, zone }));
  const next: Config = { ...c, network: added['network'] ?? [], firewall: added['firewall'] ?? [] };
  assert.equal(
    str(
      next.network.find((s) => s['.name'] === 'wan_usb'),
      'metric',
    ),
    '20',
  );
  assert.deepEqual(list(next.firewall[0], 'network'), ['wan', 'wan_usb']);
  const link = candidates(next).find((l) => l.name === 'wan_usb_4');
  assert.ok(link);
  assert.equal(label(link), 'USB');
  const plan = {
    enabled: true,
    strategy: 'backup' as const,
    rules: [],
    links: [newLine('wan', 'ipv4'), { ...link, metered: true, interval: '60' }],
  };
  assert.equal(planError(plan, next), undefined);
  const after = applied({ network: next.network, firewall: next.firewall, mwan3: next.mwan3 }, changes(plan, next));
  const saved: Config = {
    ...next,
    network: after['network'] ?? [],
    firewall: after['firewall'] ?? [],
    mwan3: after['mwan3'] ?? [],
  };
  // the metric goes on the modem's interface, whose `_4` takes it on
  assert.equal(
    str(
      saved.network.find((s) => s['.name'] === 'wan_usb'),
      'metric',
    ),
    '20',
  );
  assert.ok(!saved.network.some((s) => s['.name'] === 'wan_usb_4'));
  const health = saved.mwan3.find((s) => s['.name'] === 'wan_usb_4');
  assert.equal(str(health, 'mf_metered'), '1');
  assert.equal(str(health, 'failure_interval'), '5');
  assert.equal(
    str(
      saved.mwan3.find((s) => s['.name'] === 'wan'),
      'failure_interval',
    ),
    undefined,
  );
  assert.equal(readPlan(saved).links[1]?.metered, true);
  const gone = applied(
    { network: next.network, firewall: next.firewall },
    removeChanges({ network: next.network, zone: next.firewall[0] }),
  );
  assert.equal(
    gone['network']?.some((s) => s['.name'] === 'wan_usb'),
    false,
  );
  assert.deepEqual(list(gone['firewall']?.[0], 'network'), ['wan']);
});

test('Multi-WAN’s link follows a connection that went to a modem while it was off, and holds it while it’s on', () => {
  const c = multiWan();
  c.network.push(section('interface', 'wan2', { device: 'lan4', proto: 'dhcp' }));
  c.firewall = [section('zone', 'outside', { name: 'wan', network: ['wan', 'wan2'] })];
  const plan = {
    enabled: true,
    strategy: 'backup' as const,
    links: [newLine('wan', 'ipv4'), newLine('wan2', 'ipv4')],
    rules: [
      {
        family: 'ipv4' as const,
        link: 'wan',
        proto: 'tcp' as const,
        source: '',
        destination: '',
        port: '443',
        sticky: false,
        fallback: true,
      },
    ],
  };
  const on = applied({ network: c.network, mwan3: c.mwan3 }, changes(plan, c));
  const link = mainLink(on['mwan3'] ?? []);
  assert.equal(link, 'wan');
  assert.notEqual(formErrors(internetFormSchema, internet({ multiWanKind: 'plain' }))['proto'], undefined);
  // a phone’s address is on wan itself, as a cable’s is
  assert.deepEqual(formErrors(internetFormSchema, internet({ multiWanKind: 'plain', usbKind: 'phone' })), {});
  assert.equal(mainLink([section('globals', 'globals', { enabled: '0' }), section('interface', 'wan', { mf_managed: '1' })]), '');

  const cabled = { wan6Exists: false, ipv6: false };
  const modem = network(on, toChanges(internet(cabled), internet({ proto: 'dhcp', usbKind: '', ...cabled })));
  const now: Config = { ...c, network: modem, mwan3: on['mwan3'] ?? [] };
  const read = readPlan(now);
  assert.deepEqual(
    read.links.map((l) => l.name),
    ['wan_4', 'wan2'],
  );
  assert.equal(read.rules[0]?.link, 'wan_4');
  assert.equal(planError(read, now), undefined);
  const saved = applied({ network: now.network, mwan3: now.mwan3 }, changes(read, now));
  assert.equal(mainLink(saved['mwan3'] ?? []), 'wan_4');
});

test('Multi-WAN tracks the interface that has the modem address and restores its parent metric', () => {
  for (const [options, name, family] of [
    [{ pdptype: 'ipv6' }, 'wan_usb', 'ipv6'],
    [{ pdptype: 'ipv6', dhcpv6: '1' }, 'wan_usb_6', 'ipv6'],
    [{ pdptype: 'ipv4v6' }, 'wan_usb_4', 'ipv4'],
    [{ pdptype: 'ip', dhcp: '0' }, 'wan_usb', 'ipv4'],
    [{ pdptype: 'ip' }, 'wan_usb_4', 'ipv4'],
  ] as const) {
    const c = multiWan();
    c.network.push(
      section('interface', 'wan6', { proto: 'dhcpv6' }),
      section('interface', 'wan_usb', { proto: 'qmi', mf_usb: '1', metric: '41', ...options }),
    );
    c.firewall = [section('zone', 'outside', { name: 'wan', network: ['wan', 'wan6', 'wan_usb'] })];
    const modem = candidates(c).find((l) => l.name === name);
    assert.ok(modem);
    assert.equal(modem.family, family);
    assert.equal(label(modem), 'USB');
    const makePlan = (v: 'ipv4' | 'ipv6') => ({
      enabled: true,
      strategy: 'backup' as const,
      rules: [],
      links: [newLine(v === 'ipv6' ? 'wan6' : 'wan', v), newLine(name, v)],
    });
    assert.match(planError(makePlan(family === 'ipv4' ? 'ipv6' : 'ipv4'), c) ?? '', /IPv[46]/i);
    const plan = makePlan(family);
    const on = { ...c, ...applied({ network: c.network, mwan3: c.mwan3 }, changes(plan, c)) };
    assert.deepEqual(readPlan(on), plan);
    assert.deepEqual(changes(plan, on), []);
    assert.equal(
      str(
        on.network.find((s) => s['.name'] === 'wan_usb'),
        'metric',
      ),
      '20',
    );
    assert.deepEqual(network({ network: on.network, mwan3: on.mwan3 }, changes({ ...plan, enabled: false }, on)), c.network);
  }
});

test('an active Multi-WAN link can change APN but cannot lose the address family it tracks', () => {
  const active = internet({ multiWanKind: 'ipv4' });
  assert.ok(internetFormSchema.safeParse({ ...active, apn: 'new', ipType: 'ipv4' }).success);
  assert.ok(!internetFormSchema.safeParse({ ...active, ipType: 'ipv6' }).success);
  const config = {
    network: [section('interface', 'wan_usb', { proto: 'qmi', mf_usb: '1', pdptype: 'ipv4v6' })],
    zone: undefined,
  };
  assert.ok(!changesLink(usb({ apn: 'new', ipType: 'ipv4' }), config));
  assert.ok(changesLink(usb({ ipType: 'ipv6' }), config));
  assert.ok(changesLink(usb({ usbKind: 'phone' }), config));
});

test('the modem keeps its own IPv6 route and combines active DHCP addresses and resolvers', () => {
  const v4 = { target: '0.0.0.0', mask: 0, nexthop: '100.64.1.1' };
  const v6 = { target: '::', mask: 0, nexthop: 'fe80::1' };
  const addr = { address: '2001:db8:1::1', mask: 64 };
  const [dual, , ipv6, , stale] = withModemAddresses([
    { interface: 'wan', up: true, proto: 'qmi', 'ipv6-address': [addr], route: [v6], 'dns-server': ['::1'] },
    { interface: 'wan_4', up: true, proto: 'dhcp', route: [v4], 'dns-server': ['::1', '192.0.2.1'] },
    { interface: 'wan_usb', up: true, proto: 'mbim' },
    { interface: 'wan_usb_6', up: true, proto: 'dhcpv6', 'ipv6-address': [addr], route: [v6], 'dns-server': ['::1'] },
    { interface: 'other', up: true, proto: 'qmi', route: [v6] },
    { interface: 'other_4', up: false, proto: 'dhcp', route: [v4] },
  ]);
  assert.deepEqual(dual?.route, [v6, v4]);
  assert.deepEqual(dual['ipv6-address'], [addr]);
  assert.deepEqual(dual['dns-server'], ['::1', '192.0.2.1']);
  assert.deepEqual(ipv6?.route, [v6]);
  assert.deepEqual(ipv6['ipv6-address'], [addr]);
  assert.deepEqual(ipv6['dns-server'], ['::1']);
  assert.deepEqual(stale?.route, [v6]);
});

test('an unrelated wan_usb section cannot be edited or removed by the backup card', () => {
  const zone = multiWan().firewall[0];
  for (const other of [
    section('interface', 'wan_usb', { proto: 'static', device: 'eth3' }),
    section('interface', 'wan_usb', { proto: 'mbim' }),
    section('device', 'wan_usb', { mf_usb: '1' }),
  ]) {
    const config = { network: [other], zone };
    assert.equal(canManageBackup(config), false);
    assert.deepEqual(backupChanges(usb(), config), []);
    assert.deepEqual(removeChanges(config), []);
  }
});

test('a backup can only join the single enabled zone that contains WAN and excludes LAN', () => {
  const outside = section('zone', 'outside', { network: ['wan', 'wan6'], name: 'outside' });
  const ignored = section('zone', 'old', { name: 'old', network: ['wan'], enabled: '0' });
  assert.equal(wanZone([ignored, outside]), outside);
  assert.equal(wanZone([section('zone', 'missing_name', { network: ['wan'] }), outside]), outside);
  for (const zones of [
    [ignored],
    [outside, section('zone', 'other', { name: 'other', network: ['wan'] })],
    [section('zone', 'inside', { name: 'inside', network: ['wan', 'lan'] })],
  ]) {
    const zone = wanZone(zones);
    assert.equal(zone, undefined);
    assert.deepEqual(backupChanges(usb(), { network: [], zone }), []);
  }
});

test('the Internet page protects a live IPv6-only modem even when its link is named wan', async (t) => {
  const router = fakeRouter({
    network: [
      section('interface', 'wan', {
        proto: 'qmi',
        mf_usb: '1',
        mf_port: 'eth1',
        apn: 'internet',
        device: '/dev/cdc-wdm0',
        pdptype: 'ipv6',
      }),
    ],
    mwan3: [section('globals', 'globals', { enabled: '1' }), section('interface', 'wan', { family: 'ipv6', mf_managed: '1' })],
  });
  t.after(router.restore);
  const form = await loadInternet();
  assert.equal(form.multiWanKind, 'ipv6');
  assert.equal(internetFormSchema.safeParse(form).success, true);
  for (const patch of [{ proto: 'dhcp' }, { usbKind: 'phone' }, { ipType: 'ipv4v6' }] as const) {
    assert.match(formErrors(internetFormSchema, { ...form, ...patch })['proto'] ?? '', /Multi-WAN/);
  }
  router.apply([{ op: 'set', config: 'mwan3', section: 'globals', values: { enabled: '0' } }]);
  const free = await loadInternet();
  assert.equal(internetFormSchema.safeParse({ ...free, ipType: 'ipv4' }).success, true);
});

test('the backup page skips disabled zones and Home follows active links of both address families', async (t) => {
  let dual = false;
  const router = fakeRouter(
    {
      network: cable(),
      firewall: [
        section('zone', 'old', { name: 'old', network: ['wan'], enabled: '0' }),
        section('zone', 'outside', { name: 'outside', network: ['wan'] }),
      ],
    },
    (method) => {
      if (method !== 'mwan3.status') return undefined;
      return [
        0,
        {
          policies: {
            ipv6: {
              mf_ipv6: [
                { interface: 'line6', percent: 0 },
                { interface: 'wan_usb_6', percent: 100 },
              ],
            },
            ...(dual ? { ipv4: { mf_ipv4: [{ interface: 'wan', percent: 100 }] } } : {}),
          },
        },
      ];
    },
  );
  t.after(router.restore);
  assert.equal((await loadUsbConfig()).zone?.['.name'], 'outside');
  assert.deepEqual(await getCarrying(), ['wan_usb_6']);
  dual = true;
  assert.deepEqual(await getCarrying(), ['wan', 'wan_usb_6']);
});
