import assert from 'node:assert/strict';
import { test } from 'node:test';
import { builtIns, catalogue, descriptionFor, entriesFor, searchEntries } from '@/features/priorities/preset-catalogue';
import {
  expandPreset,
  exportPresets,
  importPresets,
  libraryProblem,
  presetSchema,
  rule,
  rulesProblem,
} from '@/features/priorities/priority-presets';
import { presetIndex } from '@/features/priorities/priority-candidates';

const device = '02:00:00:00:00:50';
function preset(name: string) {
  const match = builtIns.find((p) => p.name === name);
  assert.ok(match, name);
  return match;
}

test('built-ins respect ordinary rule validation, unmarked traffic and the rule budget', () => {
  assert.equal(new Set(catalogue.map((row) => row.name)).size, catalogue.length);
  for (const item of builtIns) {
    assert.deepEqual(presetSchema.parse(item), item);
    const result = expandPreset(item, [device], []);
    assert.ok(result.value, item.name);
    assert.equal(result.value.length, item.services.length);
    assert.equal(rulesProblem(result.value), undefined);
    for (const r of result.value) {
      assert.deepEqual(rule.parse(JSON.parse(JSON.stringify(r))), r);
      assert.equal(r.device, device);
      if (r.priority === 'gaming') {
        assert.equal(r.protocol, 'udp');
        assert.equal(r.preset, true);
      } else assert.equal(r.matchDscp, 0);
      for (const port of [r.sourcePorts, r.ports, r.ports6]) {
        if (port === undefined || port === '') continue;
        const [lo = 0, hi = lo] = port.split('-').map(Number);
        assert.ok(hi - lo <= 2000, item.name);
        for (const shared of [53, 80, 443]) assert.ok(shared < lo || shared > hi);
      }
    }
    assert.equal(expandPreset(item, [device], result.value).value, undefined);
  }
});

test('search understands platform aliases, ports within ranges, nicknames and guided games', () => {
  const names = (text: string) => searchEntries(catalogue, text).map((e) => e.name);
  assert.ok(names('ps5').includes('PlayStation Network'));
  assert.ok(names('warzone').includes('Call of Duty'));
  assert.ok(names('CS2').includes('Counter-Strike 2'));
  assert.ok(names('xbox series x').includes('Xbox Live'));
  assert.deepEqual(names('mario kart'), ['Nintendo Switch Online']);
  assert.deepEqual(names('udp 7003'), ['League of Legends', 'Rocket League', 'VALORANT']);
  assert.deepEqual(names('valorant 8001'), []);
  assert.deepEqual(names('VALORANT 8180'), ['VALORANT']);
  assert.deepEqual(names('19133'), ['Minecraft Bedrock']);
  assert.deepEqual(names('tcp 873'), ['rsync']);
  for (const title of ['Nintendo Switch Online', 'Roblox', 'Fortnite', 'Discord']) {
    const entry = catalogue.find((e) => e.name === title);
    assert.ok(entry);
    assert.equal(entry.item, undefined);
  }
});

test('client ports stay on the device side and shared destination ports remain suggestions', () => {
  const hints = presetIndex([]);
  const matches = (lport: number, rport: number) =>
    hints({
      owner: '192.168.1.20',
      l3: 'ipv4',
      l4: 'udp',
      lport,
      rport,
      remote: '198.51.100.2',
      state: null,
      in_bytes: 0,
      out_bytes: 0,
      inbound: false,
      offloaded: false,
    }).map((h) => h.preset.name);
  assert.deepEqual(matches(3074, 48212), ['Xbox Live']);
  assert.deepEqual(matches(48212, 3074), ['Call of Duty']);
  assert.deepEqual(matches(48212, 3479), ['PlayStation Network']);
  assert.deepEqual(matches(49005, 15000), ['GeForce NOW']);
  assert.deepEqual(matches(55555, 49005), []);
  assert.deepEqual(matches(27032, 55555), ['Steam Remote Play']);
  assert.deepEqual(matches(4951, 55666), []);
  assert.deepEqual(matches(4955, 55666), ['Warframe']);
  assert.equal(preset('GeForce NOW').services[0]?.priority, 'video');
  assert.equal(preset('Syncthing').services[0]?.priority, 'background');
  assert.equal(preset('TeamSpeak').services[0]?.priority, 'voice');
});

test('upgrading keeps personal presets even if a new menu entry uses the same name', () => {
  const personal = { ...preset('Rust'), name: 'Xbox Live' };
  assert.equal(libraryProblem([personal]), undefined);
  const roundTrip = importPresets(exportPresets([personal]), []);
  assert.deepEqual(roundTrip.value, [personal]);
  const found = searchEntries(entriesFor([personal]), 'Xbox Live');
  assert.deepEqual(
    found.map((e) => e.group),
    ['My presets', 'Consoles'],
  );
  assert.equal(descriptionFor(personal), undefined);
  assert.equal(descriptionFor(preset('Xbox Live'))?.group, 'Consoles');
});
