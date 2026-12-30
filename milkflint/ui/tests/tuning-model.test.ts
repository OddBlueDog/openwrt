// Performance tuning's summary: which settings differ from MilkFlint's
// defaults, in the page's tiers, so the folded expert options can say what
// they hold.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { GroPort } from '../src/features/tuning/api.ts';
import {
  automaticGroHint,
  changedSettings,
  defaults,
  groNow,
  meaning,
  priorityLabel,
  queueSwitch,
  toChanges,
  type TuningData,
  tuningData,
  tuningFormSchema,
  type TuningForm,
} from '../src/features/tuning/model.ts';
import type { Section } from '../src/lib/api/uci.ts';
import { applied, section } from './uci-fixture.ts';

const firewall = { firewall: { section: 'cfg01', hardware: false } };

/** What a router's first start writes: without these the kernel's own is used, which is off. */
const STEERING = { defer_udp: '1', wifi_fdb: '1', cached_xmit: '1', upload_hash: '1' };
const WIFI = { tx_segments: '1' };
const first = (steering: Record<string, string> = {}, wifi: Record<string, string> = {}) => [
  section('steering', 'steering', { ...STEERING, ...steering }),
  section('wifi', 'wifi', { ...WIFI, ...wifi }),
];

test('the defaults change nothing', () => {
  assert.deepEqual(changedSettings(defaults, firewall), []);
});

test('each change is named in its tier', () => {
  const f = { ...defaults, steering: 'rps' as const, gro: 'plain' as const, retries: '7', priority: 'ethernet' as const };
  assert.deepEqual(changedSettings(f, firewall), [
    { tier: 'essentials', label: 'Packet steering' },
    { tier: 'essentials', label: 'Priority' },
    { tier: 'expert', label: 'GRO' },
    { tier: 'expert', label: 'Sends per frame' },
  ]);
});

test('what the port does now: the largest group is named for fraglist GRO too', () => {
  const port: GroPort = {
    dev: 'eth1',
    mode: 'fraglist',
    auto: 'fraglist',
    udp: false,
    max: 16384,
    whole: false,
    offload: true,
    now: { gro: true, list: true, udp: false, max: 16384 },
  };
  assert.equal(groNow(port), 'Fraglist GRO, UDP forwarding off, up to 16 KB');
  assert.equal(
    groNow({ ...port, now: { gro: true, list: false, udp: true, max: 65536 } }),
    'Plain GRO, UDP forwarding on, up to 64 KB',
  );
  // ethtool or ip didn't say
  assert.equal(groNow({ ...port, now: { gro: true, list: null, udp: null, max: null } }), 'GRO');
  assert.equal(groNow({ ...port, now: { gro: false, list: true, udp: false, max: 16384 } }), 'GRO off');
});

test('software offloading counts only where the firewall has a defaults section', () => {
  const f = { ...defaults, offload: false };
  assert.deepEqual(changedSettings(f, firewall), [{ tier: 'essentials', label: 'Software flow offloading' }]);
  assert.deepEqual(changedSettings(f, { firewall: undefined }), []);
});

test('a written AQL limit or total counts, even at the default figures', () => {
  assert.deepEqual(
    changedSettings({ ...defaults, aql: 'custom', aqlLow: '2500', aqlHigh: '5000', aqlTotal: 'own' }, firewall).map(
      (c) => c.label,
    ),
    ['Wi-Fi queue limit', 'Wi-Fi radio’s total'],
  );
});

/** Smart Queue's queue and the settings around it, as the page loads them */
function page(
  queue: Record<string, string>,
  milkflint: Section[] = first(),
  proto = 'dhcp',
): { configs: Record<string, Section[]>; data: TuningData } {
  const configs = {
    milkflint,
    network: [section('interface', 'wan', { proto, device: 'eth1' })],
    sqm: [section('queue', 'wan', { enabled: '1', interface: proto === 'pppoe' ? 'pppoe-wan' : 'eth1', ...queue })],
    firewall: [],
  };
  return { configs, data: tuningData(configs) };
}
/** the configs after a save, and the page as it loads again */
function saved(p: ReturnType<typeof page>, form: Partial<TuningForm>): ReturnType<typeof page> {
  const configs = { ...p.configs, ...applied(p.configs, toChanges({ ...p.data.form, ...form }, p.data)) };
  return { configs, data: tuningData({ milkflint: [], network: [], sqm: [], firewall: [], ...configs }) };
}
const wan = (p: ReturnType<typeof page>): Section | undefined => p.configs['sqm']?.[0];
const steeringOf = (p: ReturnType<typeof page>): Section | undefined =>
  p.configs['milkflint']?.find((s) => s['.name'] === 'steering');

test('Priority: unset is Wi-Fi, Ethernet is saved, and back to Wi-Fi unsets it', () => {
  const p = page({ download: '100000', use_mq: '0' });
  assert.equal(p.data.form.priority, 'wifi');
  assert.deepEqual(changedSettings(p.data.form, p.data), []);
  assert.deepEqual(toChanges({ ...p.data.form, priority: 'ethernet' }, p.data), [
    { op: 'set', config: 'milkflint', section: 'steering', values: { priority: 'ethernet' } },
  ]);
  const eth = saved(p, { priority: 'ethernet' });
  assert.equal(eth.data.form.priority, 'ethernet');
  assert.deepEqual(toChanges(eth.data.form, eth.data), []);
  assert.notEqual(meaning(eth.data.form, eth.data), meaning({ ...eth.data.form, priority: 'wifi' }, eth.data));
  assert.deepEqual(changedSettings(eth.data.form, eth.data), [{ tier: 'essentials', label: 'Priority' }]);
  // the other settings of that section stay, and Restore defaults leaves the router as it was
  assert.deepEqual(saved(eth, defaults).configs, p.configs);
  assert.equal(priorityLabel('ethernet'), 'Ethernet');
  assert.equal(priorityLabel('wifi'), 'Wi-Fi');
  // junk is Wi-Fi, and a save that doesn't touch it leaves it
  const junk = page({}, first({ priority: 'both' }));
  assert.equal(junk.data.form.priority, 'wifi');
  assert.equal(steeringOf(saved(junk, { rxDelay: '60' }))?.['priority'], 'both');
});

test('Priority moves what Smart Queue does by itself at this speed, both ways', () => {
  // 800 Mbit/s: multi-queue and split with Ethernet first, one CAKE and whole with Wi-Fi first
  const wifi = page({ download: '800000', use_mq: '0', iqdisc_opts: 'nat dual-dsthost no-split-gso' });
  assert.equal(wifi.data.sqm?.multiQueueAuto, true);
  const eth = saved(wifi, { priority: 'ethernet' });
  assert.equal(wan(eth)?.['use_mq'], '1');
  assert.equal(wan(eth)?.['iqdisc_opts'], 'nat dual-dsthost');
  assert.deepEqual([eth.data.form.whole, eth.data.sqm?.multiQueueAuto], ['auto', true]);
  const back = saved(eth, { priority: 'wifi' });
  assert.equal(wan(back)?.['use_mq'], '0');
  assert.equal(wan(back)?.['iqdisc_opts'], 'nat dual-dsthost no-split-gso');
  assert.deepEqual([back.data.form.whole, back.data.sqm?.multiQueueAuto], ['auto', true]);
  // the choices themselves stay Automatic: nothing of them is written to milkflint
  assert.deepEqual(back.configs['milkflint'], wifi.configs['milkflint']);
});

test('Priority changes nothing of Smart Queue’s where both give the same', () => {
  for (const [download, use_mq, iqdisc_opts] of [
    ['300000', '0', 'nat'],
    ['1200000', '1', 'nat no-split-gso'],
  ] as const) {
    const p = page({ download, use_mq, iqdisc_opts });
    for (const priority of ['wifi', 'ethernet'] as const)
      assert.ok(
        toChanges({ ...p.data.form, priority }, p.data).every((c) => c.config === 'milkflint'),
        `${download} ${priority}`,
      );
  }
  // and without a queue there's only the priority to save
  const none = tuningData({ milkflint: first(), network: [], sqm: [], firewall: [] });
  assert.deepEqual(toChanges({ ...none.form, priority: 'ethernet' }, none), [
    { op: 'set', config: 'milkflint', section: 'steering', values: { priority: 'ethernet' } },
  ]);
});

test('Priority leaves the choices made by hand: GRO Always or Never, and multi-queue on or off', () => {
  for (const [whole, opts] of [
    ['1', 'nat no-split-gso'],
    ['0', 'nat'],
  ] as const) {
    const p = page({ download: '800000', use_mq: '0', iqdisc_opts: opts }, [...first(), section('gro', 'gro', { whole })]);
    assert.equal(wan(saved(p, { priority: 'ethernet' }))?.['iqdisc_opts'], opts);
  }
  for (const use_mq of ['0', '1']) {
    const chosen = page({ download: '800000', use_mq }, [...first(), section('cake', 'cake', { multi_queue: use_mq })]);
    assert.equal(chosen.data.sqm?.multiQueueAuto, false);
    assert.equal(wan(saved(chosen, { priority: 'ethernet' }))?.['use_mq'], use_mq);
  }
  // LuCI's use_mq, against what Automatic gives: it's a choice too
  const luci = page({ download: '1200000', use_mq: '0' });
  assert.equal(luci.data.sqm?.multiQueueAuto, false);
  assert.equal(wan(saved(luci, { priority: 'ethernet' }))?.['use_mq'], '0');
});

test('a PPPoE line’s multi-queue doesn’t go with the priority; its GRO choice does', () => {
  const p = page({ download: '600000', use_mq: '1', iqdisc_opts: 'nat no-split-gso' }, first(), 'pppoe');
  const eth = saved(p, { priority: 'ethernet' });
  assert.equal(wan(eth)?.['use_mq'], '1');
  assert.equal(wan(eth)?.['iqdisc_opts'], 'nat');
});

test('Priority doesn’t turn multi-queue on where CAKE estimates the speed: downloads would go unshaped', () => {
  const opts = { download: '800000', use_mq: '0', iqdisc_opts: 'nat autorate-ingress no-split-gso' };
  const p = page(opts);
  assert.equal(p.data.sqm?.multiQueueAuto, true);
  const eth = saved(p, { priority: 'ethernet' });
  assert.equal(wan(eth)?.['use_mq'], '0');
  assert.equal(wan(eth)?.['iqdisc_opts'], 'nat autorate-ingress');
  // nor does a layout that spreads downloads
  const off = page(opts, first({ layout: 'openwrt' }));
  assert.equal(queueSwitch({ ...off.data.form, steering: 'rss' }, off.data), undefined);
});

test('the layout and the priority changed in one save: multi-queue ends as the new layout has it, written once', () => {
  // to OpenWrt's layout (one CPU at a time) with Wi-Fi first, from multi-queue at 800 Mbit/s
  const p = page({ download: '800000', use_mq: '1', iqdisc_opts: 'nat' }, first({ priority: 'ethernet' }));
  const form = { ...p.data.form, steering: 'openwrt' as const, priority: 'wifi' as const };
  assert.equal(queueSwitch(form, p.data), undefined, 'one CAKE with Wi-Fi first anyway: nothing to offer');
  const sets = toChanges(form, p.data).filter((c) => c.op === 'set' && 'use_mq' in c.values);
  assert.deepEqual(sets, [{ op: 'set', config: 'sqm', section: 'wan', values: { use_mq: '0' } }]);
  // 1.2 Gbit/s is multi-queue with either: the layout turns it off, unless that's declined
  const quick = page({ download: '1200000', use_mq: '1', iqdisc_opts: 'nat no-split-gso' }, first({ priority: 'ethernet' }));
  const both = { steering: 'openwrt', priority: 'wifi' } as const;
  assert.equal(queueSwitch({ ...quick.data.form, ...both }, quick.data), false);
  assert.equal(wan(saved(quick, both))?.['use_mq'], '0');
  assert.equal(wan(saved(quick, { ...both, followQueue: false }))?.['use_mq'], '1');
});

test('the GRO choice and the priority changed in one save: the choice wins', () => {
  const p = page({ download: '800000', use_mq: '1', iqdisc_opts: 'nat' }, first({ priority: 'ethernet' }));
  const never = saved(p, { priority: 'wifi', whole: 'off' });
  assert.equal(wan(never)?.['iqdisc_opts'], 'nat');
  assert.equal(never.data.form.whole, 'off');
  const always = saved(p, { whole: 'on' });
  assert.equal(wan(always)?.['iqdisc_opts'], 'nat no-split-gso');
});

test('the CPU settings are named in the expert tier, in the page’s order', () => {
  const f = { ...defaults, pdmaStag: true, rxDimPerRing: true, qdmaTxDim: true, rxDelay: '20' };
  assert.deepEqual(changedSettings(f, firewall), [
    { tier: 'expert', label: 'Let RSS spread what the LAN ports receive' },
    { tier: 'expert', label: 'Receive interrupt delay' },
    { tier: 'expert', label: 'Each receive ring picks its own interrupt delay' },
    { tier: 'expert', label: 'Send-complete interrupts follow sending’s own moderation' },
  ]);
});

test('older versions’ steering options stay hidden and untouched when saving or restoring', () => {
  const milkflint = first({ dsa_gro: '1', lan_rps: '0', wifi_all: '0', rings_rt: '0' });
  const base = { network: [], sqm: [], firewall: [] };
  const data = tuningData({ ...base, milkflint });
  assert.deepEqual(changedSettings(data.form, data), []);
  const changes = toChanges({ ...data.form, pdmaStag: true }, data);
  assert.deepEqual(changes, [{ op: 'set', config: 'milkflint', section: 'steering', values: { pdma_stag: '1' } }]);
  const after = applied({ milkflint }, changes);
  assert.ok(after['milkflint']);
  const on = tuningData({ ...base, milkflint: after['milkflint'] });
  assert.equal(on.form.pdmaStag, true);
  assert.deepEqual(toChanges(on.form, on), []);
  assert.deepEqual(applied(after, toChanges(defaults, on))['milkflint'], milkflint);
});

test('the forwarding settings a first boot turns on outlast a save and Restore defaults', () => {
  // uci-defaults.sh writes them once: a section dropped here would turn them off for good.
  // indexed_tokens=1 is what an earlier first boot wrote. The driver's default is on now,
  // so the page reads it as the default and leaves it alone.
  const milkflint = [
    section('steering', 'steering', { defer_udp: '1', wifi_fdb: '1', cached_xmit: '1', upload_hash: '1' }),
    section('wifi', 'wifi', { tx_segments: '1', indexed_tokens: '1' }),
    section('gro', 'gro', { udp_fraglist: '1' }),
  ];
  const base = { network: [], sqm: [], firewall: [] };
  const data = tuningData({ ...base, milkflint });
  assert.deepEqual(changedSettings(data.form, data), []);
  assert.deepEqual(toChanges(data.form, data), []);
  const changed = { ...data.form, priority: 'ethernet' as const, retries: '7', gro: 'plain' as const, groMax: '8192' };
  const saved = applied({ milkflint }, toChanges(changed, data))['milkflint'];
  assert.deepEqual(saved, [
    { ...milkflint[0], priority: 'ethernet' },
    { ...milkflint[1], retries: '7' },
    { ...milkflint[2], mode: 'plain', max_size: '8192' },
  ]);
  const on = tuningData({ ...base, milkflint: saved });
  assert.deepEqual(applied({ milkflint: saved }, toChanges(defaults, on))['milkflint'], milkflint);
});

test('automatic GRO explains the group limit and respects an explicit size', () => {
  const port: GroPort = {
    dev: 'eth1',
    mode: 'fraglist',
    auto: 'fraglist',
    whole: true,
    udp: false,
    max: 16384,
    offload: true,
    now: { gro: true, list: true, udp: false, max: 16384 },
  };
  assert.match(automaticGroHint(port, ''), /16 KB because Smart Queue keeps/);
  assert.match(automaticGroHint({ ...port, whole: false, max: 65536 }, ''), /64 KB/);
  assert.match(automaticGroHint(port, '8192'), /8 KB/);
  assert.match(automaticGroHint(undefined, ''), /16 KB.*64 KB/);
});

test('all five forwarding choices persist independently, restore explicit enables and preserve unrelated options', () => {
  const base = { network: [], sqm: [], firewall: [] };
  const settings = [
    ['steering', 'defer_udp', 'deferUdp'],
    ['steering', 'wifi_fdb', 'wifiFdb'],
    ['steering', 'cached_xmit', 'cachedXmit'],
    ['steering', 'upload_hash', 'uploadHash'],
    ['wifi', 'tx_segments', 'txSegments'],
  ] as const;
  const unset = tuningData({ ...base, milkflint: [] });
  for (const [name, option, field] of settings) {
    const initial = tuningData({ ...base, milkflint: first() });
    assert.equal(initial.form[field], true);
    const off = { ...initial.form, [field]: false };
    assert.notEqual(meaning(off, initial), meaning(initial.form, initial));
    const changes = toChanges(off, initial);
    assert.deepEqual(changes, [{ op: 'set', config: 'milkflint', section: name, values: { [option]: '0' } }]);
    // without the option the kernel's own is used, off: said so, and Restore defaults writes it
    assert.equal(unset.form[field], false);
    const put = applied({ milkflint: [] }, toChanges(defaults, unset))['milkflint']?.find((x) => x['.name'] === name);
    assert.equal(put?.[option], '1');
    const having = (own: Record<string, string>) => (name === 'steering' ? first(own) : first({}, own));
    const milkflint = having({ [option]: '0', other: '1' });
    const saved = tuningData({ ...base, milkflint });
    assert.deepEqual(saved.form, off);
    assert.equal(changedSettings(off, saved).length, 1);
    assert.equal(changedSettings(off, saved)[0]?.tier, 'expert');
    assert.deepEqual(toChanges(off, saved), []);
    const restored = applied({ milkflint }, toChanges(defaults, saved));
    assert.deepEqual(restored['milkflint'], having({ other: '1' }));
  }
});

test('changing WED with forwarding writes the Wi-Fi section once, even if WED was its only option', () => {
  const base = { network: [], sqm: [], firewall: [] };
  const initial = tuningData({ ...base, milkflint: first() });
  assert.deepEqual(toChanges({ ...initial.form, wed: true, txSegments: false }, initial), [
    { op: 'set', config: 'milkflint', section: 'wifi', values: { tx_segments: '0', wed: '1' } },
  ]);
  const milkflint = [section('wifi', 'wifi', { wed: '1' })];
  const wed = tuningData({ ...base, milkflint });
  const off = toChanges({ ...wed.form, wed: false, txSegments: true }, wed);
  assert.deepEqual(applied({ milkflint }, off)['milkflint'], [section('wifi', 'wifi', { tx_segments: '1' })]);
});

test('a forwarding-only change keeps explicit defaults for older tuning options', () => {
  const milkflint = first({ rx_dim_per_ring: '0', rx_delay: '80' }, { retries: '15', indexed_tokens: '1' });
  const data = tuningData({ network: [], sqm: [], firewall: [], milkflint });
  assert.deepEqual(toChanges({ ...data.form, deferUdp: false, txSegments: false }, data), [
    { op: 'set', config: 'milkflint', section: 'wifi', values: { tx_segments: '0' } },
    { op: 'set', config: 'milkflint', section: 'steering', values: { defer_udp: '0' } },
  ]);
});

test('extra Wi-Fi passwords by subnet are seen, so WED can’t be turned on beside them', () => {
  const base = { milkflint: [], network: [], sqm: [], firewall: [] };
  assert.equal(tuningData(base).extraPasswords, false);
  assert.equal(tuningData({ ...base, wireless: [section('wifi-vlan', 'ppsk_net1_1', { vid: '1' })] }).extraPasswords, true);
});

test('WED and custom Wi-Fi queue limits save together and restoring SQM preserves AQL', () => {
  const start = page({ download: '100000', upload: '12000' });
  const custom = { aql: 'custom', aqlLow: '1200', aqlHigh: '4500', aqlTotal: 'custom', aqlTotalCustom: '15000' } as const;
  const fields = { ...start.data.form, ...custom, wed: true };
  assert.ok(tuningFormSchema.safeParse(fields).success);
  for (const invalid of [{ aqlLow: '499' }, { aqlHigh: '1199' }, { aqlHigh: '50001' }, { aqlTotalCustom: '4499' }]) {
    assert.equal(tuningFormSchema.safeParse({ ...fields, ...invalid }).success, false);
  }
  const hardware = saved(start, fields);
  assert.equal(hardware.data.form.wed, true);
  assert.equal(wan(hardware)?.['enabled'], '0');
  const software = saved(hardware, { wed: false });
  assert.equal(wan(software)?.['enabled'], '1');
  for (const [key, value] of Object.entries(custom)) assert.equal(software.data.form[key as keyof TuningForm], value);
  assert.deepEqual(toChanges(software.data.form, software.data), []);
});
