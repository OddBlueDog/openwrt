// A port forward and a device's fixed addresses, one per network: the
// address a forward takes for a device (its fixed one on the network it's
// on now), each of its fixed addresses offered as a target, and "Keep this
// address" fixing it on its own network without touching the others.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  type FirewallData,
  firewallDevices,
  forwardTargets,
  homeNetworksOf,
  reservedOther,
  unreservedDevice,
} from '../src/features/firewall/api.ts';
import { parseFirewall } from '../src/features/firewall/model.ts';
import { forwardChanges, formOf } from '../src/features/port-forwards/forward-form.ts';
import type { Section } from '../src/lib/api/uci.ts';
import { applied, section } from './uci-fixture.ts';

const NAS = '02:00:00:00:00:41';
const PHONE = '02:00:00:00:00:42';
const NEW = '02:00:00:00:00:43';

const firewall = [
  section('zone', 'lan', { name: 'lan', network: ['lan'], input: 'ACCEPT', output: 'ACCEPT', forward: 'ACCEPT' }),
  section('zone', 'guest', { name: 'guest', network: ['guest'], input: 'REJECT', output: 'ACCEPT', forward: 'REJECT' }),
  section('zone', 'wan', { name: 'wan', network: ['wan'], input: 'REJECT', output: 'ACCEPT', forward: 'REJECT', masq: '1' }),
];

function data(dhcp: Section[], leases: { mac: string; ip: string }[]): FirewallData {
  const cfg = parseFirewall(firewall, []);
  const networks = [
    { name: 'lan', up: true, device: 'br-lan', ipv4: { address: '192.168.1.1', prefix: 24 } },
    { name: 'guest', up: true, device: 'br-guest', ipv4: { address: '192.168.9.1', prefix: 24 } },
    { name: 'wan', up: true, device: 'eth1', ipv4: { address: '203.0.113.5', prefix: 24 } },
  ];
  const devices = firewallDevices(
    {},
    leases.map((l) => ({ macaddr: l.mac, ipaddr: l.ip, expires: 3600 })),
    dhcp,
    homeNetworksOf({ networks, cfg }),
  );
  return {
    sections: firewall,
    milkflint: [],
    cfg,
    networks,
    devices,
    names: { byMac: new Map(), byIp: new Map() },
    routerIp: '192.168.1.1',
    wanAddress: '203.0.113.5',
    upnp: undefined,
    hosts: dhcp.filter((s) => s['.type'] === 'host'),
  };
}

const TWO = [
  section('host', 'h1', { mac: NAS, name: 'nas', dns: '1', ip: '192.168.1.20' }),
  section('host', 'h2', { mac: NAS, name: 'nas', dns: '1', ip: '192.168.9.20' }),
];

test('a device with a fixed address on two networks: the one on the network it’s on now, both offered for a forward', () => {
  const onGuest = data(TWO, [{ mac: NAS, ip: '192.168.9.130' }]);
  const nas = onGuest.devices.find((d) => d.mac === NAS);
  assert.equal(nas?.ip, '192.168.9.20');
  assert.deepEqual(nas.reserved, ['192.168.1.20', '192.168.9.20']);
  assert.deepEqual(
    forwardTargets(onGuest).map((d) => [d.name, d.ip]),
    [
      ['nas', '192.168.1.20'],
      ['nas', '192.168.9.20'],
    ],
  );
  // neither is "not reserved"; the address it has now on the guest network is
  assert.equal(unreservedDevice(onGuest, '192.168.1.20'), undefined);
  assert.equal(unreservedDevice(onGuest, '192.168.9.20'), undefined);
  assert.equal(unreservedDevice(onGuest, '192.168.9.130')?.mac, NAS);
  // offline: its main network's
  assert.equal(data(TWO, []).devices.find((d) => d.mac === NAS)?.ip, '192.168.1.20');
});

test('a device with one fixed address on the main network, on the guest network now: both its addresses offered', () => {
  const one = [section('host', 'h1', { mac: NAS, name: 'nas', ip: '192.168.1.20' })];
  const d = data(one, [{ mac: NAS, ip: '192.168.9.130' }]);
  assert.deepEqual(
    forwardTargets(d).map((t) => t.ip),
    ['192.168.1.20', '192.168.9.130'],
  );
});

/** What saving a forward to `ip` with "Keep this address" on writes to dhcp, as uci leaves it. */
function kept(d: FirewallData, ip: string, dhcp: Section[]): Section[] {
  const f = { ...formOf(undefined, d), name: 'game', extPort: '25565', ip, reserve: true };
  const changes = forwardChanges(f, undefined, d).filter((c) => c.config === 'dhcp');
  return applied({ dhcp }, changes)['dhcp'] ?? [];
}

test('"Keep this address" on another network adds a section there, copying its name; the main network’s stays', () => {
  const one = [section('host', 'h1', { mac: NAS, name: 'nas', dns: '1', ip: '192.168.1.20' })];
  const d = data(one, [{ mac: NAS, ip: '192.168.9.130' }]);
  // with one DHCPv6 host ID on both, the main network's, as odhcpd folds them into one
  assert.deepEqual(kept(d, '192.168.9.130', one), [
    section('host', 'h1', { mac: NAS, name: 'nas', dns: '1', ip: '192.168.1.20', hostid: '20' }),
    section('host', 'cfg1', { mac: NAS, name: 'nas', dns: '1', ip: '192.168.9.130', hostid: '20' }),
  ]);
});

test('"Keep this address" where it has a fixed one on that network replaces only that one', () => {
  const d = data(TWO, [{ mac: NAS, ip: '192.168.9.130' }]);
  assert.deepEqual(kept(d, '192.168.9.130', TWO), [
    section('host', 'h1', { mac: NAS, name: 'nas', dns: '1', ip: '192.168.1.20', hostid: '20' }),
    section('host', 'h2', { mac: NAS, name: 'nas', dns: '1', ip: '192.168.9.130', hostid: '20' }),
  ]);
});

test('"Keep this address" for a device with a name only, or none: as before, names left alone', () => {
  const named = [section('host', 'h1', { mac: PHONE, name: 'phone' })];
  assert.deepEqual(kept(data(named, [{ mac: PHONE, ip: '192.168.1.140' }]), '192.168.1.140', named), [
    section('host', 'h1', { mac: PHONE, name: 'phone', ip: '192.168.1.140' }),
  ]);
  const d = data([], [{ mac: NEW, ip: '192.168.1.150' }]);
  assert.deepEqual(kept(d, '192.168.1.150', []), [section('host', 'cfg0', { mac: NEW, dns: '1', ip: '192.168.1.150' })]);
});

test('an address another device has reserved is never kept for the one using it now: dnsmasq won’t start with one address twice', () => {
  // the phone has 1.50 reserved; the new device still holds its lease
  const phone = [section('host', 'p1', { mac: PHONE, name: 'phone', ip: '192.168.1.50' })];
  const d = data(phone, [{ mac: NEW, ip: '192.168.1.50' }]);
  assert.equal(unreservedDevice(d, '192.168.1.50'), undefined, 'no "Keep" offered');
  assert.equal(reservedOther(d, '192.168.1.50', NEW), 'phone', 'whose it is');
  assert.deepEqual(kept(d, '192.168.1.50', phone), phone, 'nothing written to dhcp');
  // reserved by name only (a LuCI section with no MAC), or in a section shared with another MAC: the same
  for (const other of [
    section('host', 'p2', { name: 'printer', ip: '192.168.1.50' }),
    section('host', 'p3', { mac: [PHONE, NAS], ip: '192.168.1.50' }),
  ]) {
    const e = data([other], [{ mac: NEW, ip: '192.168.1.50' }]);
    assert.equal(unreservedDevice(e, '192.168.1.50'), undefined);
    assert.deepEqual(kept(e, '192.168.1.50', [other]), [other]);
  }
  // free: kept
  assert.equal(reservedOther(data([], []), '192.168.1.50', NEW), undefined);
});

test('the home side’s networks come main first, whatever order the router lists them in: a device’s first fixed address is the main network’s', () => {
  const cfg = parseFirewall(firewall, []);
  const networks = [
    { name: 'guest', up: true, device: 'br-guest', ipv4: { address: '192.168.9.1', prefix: 24 } },
    { name: 'wan', up: true, device: 'eth1', ipv4: { address: '203.0.113.5', prefix: 24 } },
    { name: 'lan', up: true, device: 'br-lan', ipv4: { address: '192.168.1.1', prefix: 24 } },
  ];
  const nets = homeNetworksOf({ networks, cfg });
  assert.deepEqual(
    nets.map((n) => n.name),
    ['lan', 'guest'],
  );
  const [nas] = firewallDevices({}, [], [...TWO].reverse(), nets);
  assert.deepEqual(nas?.reserved, ['192.168.1.20', '192.168.9.20']);
});

test('A port forward cannot create a local reservation on a relayed network', () => {
  const d = data([], [{ mac: NEW, ip: '192.168.1.50' }]);
  d.networks = d.networks.map((n) => ({ ...n, localDhcp: n.name !== 'lan' }));
  assert.equal(unreservedDevice(d, '192.168.1.50'), undefined);
  assert.deepEqual(kept(d, '192.168.1.50', []), []);
});

test('port forward reflection includes lan only when forwarding to a subnet that lan may reach', () => {
  // guest is isolated (no lan -> guest forwarding): reflection_zone stays unset
  const isolated = data([], []);
  const fGuest = { ...formOf(undefined, isolated), name: 'cam', extPort: '8443', ip: '192.168.9.50', reserve: false };
  const isoRedirect = applied({ firewall: isolated.sections }, forwardChanges(fGuest, undefined, isolated))['firewall']?.at(-1);
  assert.equal(isoRedirect?.['dest'], 'guest');
  assert.equal(isoRedirect['reflection_zone'], undefined);

  // with lan -> guest forwarding enabled, reflection_zone covers both guest and lan
  const allowedSections = [...firewall, section('forwarding', 'lan_to_guest', { src: 'lan', dest: 'guest' })];
  const allowed: FirewallData = { ...isolated, sections: allowedSections, cfg: parseFirewall(allowedSections, []) };
  const allowRedirect = applied({ firewall: allowed.sections }, forwardChanges(fGuest, undefined, allowed))['firewall']?.at(-1);
  assert.deepEqual(allowRedirect?.['reflection_zone'], ['guest', 'lan']);

  // turning reflection off unsets reflection_zone; forwarding to lan keeps it unset
  const offRedirect = applied(
    { firewall: allowed.sections },
    forwardChanges({ ...fGuest, reflection: false }, undefined, allowed),
  )['firewall']?.at(-1);
  assert.equal(offRedirect?.['reflection_zone'], undefined);
  const lanRedirect = applied(
    { firewall: allowed.sections },
    forwardChanges({ ...fGuest, ip: '192.168.1.50' }, undefined, allowed),
  )['firewall']?.at(-1);
  assert.equal(lanRedirect?.['reflection_zone'], undefined);

  // editing an existing forward without changing dest or reflection keeps LuCI's custom reflection_zone
  const luciSection = section('redirect', 'luci_fwd', {
    name: 'nas',
    src: 'wan',
    dest: 'lan',
    src_dport: '8080',
    dest_ip: '192.168.1.50',
    dest_port: '8080',
    proto: 'tcp',
    reflection_zone: ['lan', 'guest'],
  });
  const luciSections = [...firewall, luciSection];
  const luciCfg = parseFirewall(luciSections, []);
  const luciData: FirewallData = { ...isolated, sections: luciSections, cfg: luciCfg };
  const orig = luciCfg.redirects[0];
  assert.ok(orig !== undefined);
  const renamed = applied(
    { firewall: luciSections },
    forwardChanges({ ...formOf(orig, luciData), name: 'nas-web', reserve: false }, orig, luciData),
  )['firewall']?.find((s) => s['.name'] === 'luci_fwd');
  assert.deepEqual(renamed?.['reflection_zone'], ['lan', 'guest']);
});
