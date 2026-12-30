// Discovery between subnets, as Subnets & VLANs reads and writes it: a
// subnet's switch makes its pair with the main network and the rule that lets
// its mDNS in, only that switch turns discovery on, turning it off takes both
// away, a pair written by hand is listed and left alone, and the map and card
// say what is paired.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  discoveryWanted,
  mainLinks,
  pairRows,
  readDiscovery,
  serviceList,
  serviceListError,
} from '../src/features/vlans/discovery.ts';
import {
  blankVnet,
  newVnet,
  readVnet,
  type VnetContext,
  type VnetData,
  type VnetForm,
  vnetErrors,
  vnetRemoval,
  vnetWanted,
} from '../src/features/vlans/vnet.ts';
import type { Section } from '../src/lib/api/uci.ts';
import { section } from './uci-fixture.ts';

const ctx: VnetContext = {
  radios: [],
  mainSsid: 'Home',
  wanZone: 'wan',
  lanZone: 'lan',
  zones: [],
  forwardAll: false,
  dnsIntercept: false,
  sqm: false,
  dtim: undefined,
};

const fresh = (patch: Partial<VnetForm> = {}): VnetForm => ({
  ...newVnet('net1', 'devices', '192.168.20.1', ctx, { labels: [], ssids: [] }),
  ...patch,
});

function save(form: VnetForm, net: VnetData = blankVnet(fresh())) {
  const { wanted, owned, deleted } = vnetWanted(form, net, '20', ctx);
  const find = (config: string, name: string) => wanted.find((w) => w.config === config && w.name === name);
  return { wanted, owned, deleted, find };
}

/** The network as `form` would leave it on the router, read back. */
function saved(form: VnetForm, extra: Section[] = []): VnetData {
  const { wanted } = save(form);
  const of = (config: string): Section[] =>
    wanted
      .filter((w) => w.config === config)
      .map((w) =>
        section(w.type, w.name, Object.fromEntries(Object.entries(w.values).filter((e) => e[1] !== undefined)) as never),
      );
  const net = readVnet(
    'net1',
    {
      network: of('network'),
      dhcp: of('dhcp'),
      firewall: of('firewall'),
      wireless: of('wireless'),
      milkflint: [...of('milkflint'), ...extra],
    },
    ctx,
  );
  assert.ok(net);
  return net;
}

test('a new subnet isn’t paired, and saving it writes nothing about discovery', () => {
  const { wanted } = save(fresh());
  assert.equal(
    wanted.some((w) => w.type === 'mdns' || w.type === 'mdns_link' || w.name === 'net1_mdns'),
    false,
  );
});

test('pairing it writes the pair by logical names, the rule that lets its mDNS in, and turns discovery on', () => {
  const { find } = save(fresh({ mdns: true }));
  assert.deepEqual(find('milkflint', 'mdns_net1')?.values, {
    network: ['lan', 'net1'],
    services: 'common',
    service: undefined,
  });
  assert.deepEqual(find('firewall', 'net1_mdns')?.values, {
    name: 'Allow-mDNS-Net1',
    src: 'net1',
    proto: ['udp'],
    dest_port: '5353',
    dest_ip: ['224.0.0.251', 'ff02::fb'],
    target: 'ACCEPT',
  });
  assert.deepEqual(find('milkflint', 'mdns')?.values, { enabled: '1' });
});

test('a subnet already paired leaves the switch for all pairs as it is', () => {
  const net = saved(fresh({ mdns: true }));
  assert.equal(net.form.mdns, true);
  const { find } = save({ ...net.form, mdnsServices: 'all' }, net);
  assert.equal(find('milkflint', 'mdns'), undefined);
  assert.equal(find('milkflint', 'mdns_net1')?.values['services'], 'all');
});

test('a custom list is kept, checked, and read back', () => {
  const form = fresh({ mdns: true, mdnsServices: 'custom', mdnsCustom: ' _ipp._tcp, _x-y._udp ' });
  assert.deepEqual(save(form).find('milkflint', 'mdns_net1')?.values['service'], ['_ipp._tcp', '_x-y._udp']);
  assert.equal(saved(form).form.mdnsCustom, '_ipp._tcp _x-y._udp');
  assert.equal(vnetErrors(form, { addressFixed: false }, [])['mdnsCustom'], undefined);
  for (const mdnsCustom of ['', 'ipp', '_ipp._sctp', '_ipp._tcp.local', '_a b._tcp']) {
    assert.notEqual(vnetErrors({ ...form, mdnsCustom }, { addressFixed: false }, [])['mdnsCustom'], undefined, mdnsCustom);
    // not used while the switch is off
    assert.equal(vnetErrors({ ...form, mdns: false, mdnsCustom }, { addressFixed: false }, [])['mdnsCustom'], undefined);
  }
  assert.deepEqual(serviceList('a, b  c'), ['a', 'b', 'c']);
  assert.equal(serviceListError('_IPP._TCP'), undefined);
});

test('turned off, its pair and rule are owned but not wanted, so the save removes them', () => {
  const net = saved(fresh({ mdns: true }));
  const { owned, wanted } = save({ ...net.form, mdns: false }, net);
  for (const [config, name] of [
    ['milkflint', 'mdns_net1'],
    ['firewall', 'net1_mdns'],
  ]) {
    assert.ok(owned.some((o) => o.config === config && o.name === name));
    assert.equal(
      wanted.some((w) => w.config === config && w.name === name),
      false,
    );
  }
});

test('a second pair with the main network, written by hand, outlives a save and goes with discovery', () => {
  const net = saved(fresh({ mdns: true }), [section('mdns_link', 'cfg1', { network: ['net1', 'lan'], services: 'all' })]);
  const owns = (form: VnetForm, name: string): boolean => save(form, net).owned.some((o) => o.name === name);
  assert.ok(owns(net.form, 'mdns_net1'));
  assert.equal(owns({ ...net.form, label: 'Things' }, 'cfg1'), false);
  assert.ok(owns({ ...net.form, mdns: false }, 'cfg1'));
});

test('removing a subnet takes every pair naming it, those written by hand too', () => {
  const byHand = [
    section('mdns_link', 'cfg1', { network: ['net1', 'lan'], services: 'all' }),
    section('mdns_link', 'cfg2', { network: ['guest', 'net1'] }),
    section('mdns_link', 'cfg3', { network: ['guest', 'lan'] }),
  ];
  const net = saved(fresh({ mdns: true }), byHand);
  const { owned, deleted } = vnetRemoval(net, [], { network: [], wireless: [], milkflint: byHand });
  const goes = (name: string): boolean => owned.some((o) => o.name === name) || deleted.some((d) => d.section === name);
  for (const name of ['mdns_net1', 'net1_mdns', 'cfg1', 'cfg2']) assert.ok(goes(name), name);
  assert.equal(goes('cfg3'), false);
});

test('a zone renamed in LuCI is named in the rule as it is', () => {
  const zone = section('zone', 'net1', { name: 'iot', network: ['net1'], input: 'REJECT' });
  const net: VnetData = { ...blankVnet(fresh()), zone, zoneFixed: true };
  const { find, wanted } = save(fresh({ mdns: true }), net);
  assert.equal(find('firewall', 'net1_mdns')?.values['src'], 'iot');
  assert.deepEqual(
    wanted.filter((w) => w.config === 'firewall').map((w) => w.name),
    ['net1_mdns'],
  );
});

test('what the router has: pairs of two networks, the switch, and the pair’s own filter', () => {
  const d = readDiscovery([
    section('mdns', 'mdns', { enabled: '1' }),
    section('mdns_link', 'mdns_net1', { network: ['lan', 'net1'], services: 'custom', service: ['_ipp._tcp'] }),
    section('mdns_link', 'odd', { network: ['net1', 'guest'], services: 'nonsense' }),
    section('mdns_link', 'short', { network: ['lan'] }),
  ]);
  assert.equal(d.on, true);
  assert.deepEqual(
    d.links.map((l) => [l.section, l.services]),
    [
      ['mdns_net1', 'custom'],
      ['odd', 'common'],
    ],
  );
  assert.deepEqual(
    mainLinks(d.links, 'net1').map((l) => l.section),
    ['mdns_net1'],
  );
  assert.equal(readDiscovery([]).on, false);

  const names = new Map([
    ['lan', 'Main network'],
    ['net1', 'Smart home'],
    ['guest', 'Guests'],
  ]);
  const rows = pairRows(d.links, names, [{ id: 'net1', fromLan: false }], false);
  assert.deepEqual(
    rows.map((r) => [r.title, r.services, r.edit, r.blocked]),
    [
      ['Main network ↔ Smart home', '_ipp._tcp', 'net1', true],
      // written by hand: listed, not edited here
      ['Smart home ↔ Guests', 'Smart home and media', undefined, false],
    ],
  );
  // a network that's gone has no row; a firewall that forwards all blocks nothing
  assert.equal(pairRows(d.links, new Map([['lan', 'Main']]), [], false).length, 0);
  assert.equal(pairRows(d.links, names, [{ id: 'net1', fromLan: false }], true)[0]?.blocked, false);
  // nor is anything said of a zone LuCI renamed, whose rules aren't read here
  assert.equal(pairRows(d.links, names, [{ id: 'net1', fromLan: undefined }], false)[0]?.blocked, false);
});

test('a new pair under its own name', () => {
  const [pair] = discoveryWanted({
    id: 'guest',
    section: undefined,
    services: 'all',
    custom: '_ignored._tcp',
    zone: 'guest',
    ruleName: 'x',
  });
  assert.equal(pair?.name, 'mdns_guest');
  assert.equal(pair.values['service'], undefined);
});
