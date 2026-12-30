// The DNS filter's settings as the page reads and saves them (milkflint's
// dnsfilter section, a dnsfilter_list section a list), the memory an
// update would take as the router counts it, and what the page says about
// the lists that are on, the filter's state and a list's last update.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  type Catalog,
  CHECK_TYPES,
  countingSince,
  lookupsSeries,
  dayTotals,
  describe,
  followRules,
  formSchema,
  frontTime,
  hourSeries,
  insightsParts,
  knownRules,
  lastText,
  lastUpdateText,
  listUpdate,
  listsError,
  type ListsPart,
  listsSentence,
  lookupsView,
  neededKb,
  onFirst,
  outcomeText,
  type OwnList,
  reasonText,
  resultText,
  updatingText,
  SEND_MOST,
  sectionName,
  sentBytes,
  skipText,
  toChanges,
  toForm,
  tookText,
  tooLongText,
  typeName,
  unkeepable,
  usingText,
  whenText,
} from '../src/features/dnsfilter/model.ts';
import { applied, section } from './uci-fixture.ts';

const list = (id: string, rules: number | null) => ({
  id,
  name: id,
  description: '',
  home: '',
  group: 'ads',
  role: 'block',
  rules,
  index_bytes: null,
  on: false,
  last: null,
  left_out_since: null,
});

/** A list of your own, on or not, with its last update. */
const own = (id: string, on: boolean, last: OwnList['last']): OwnList => ({
  id,
  urls: ['https://example.org/…'],
  pasted: false,
  role: 'block',
  plain: 'host',
  tlds: false,
  on,
  last,
  left_out_since: null,
});

const catalog: Catalog = {
  lists: [list('l1', 1000), list('b1', 2000), list('b2', null), list('s1', 3000), list('s2', 4000)],
  own: [],
};

test('fresh settings: the defaults, and the lists that are on', () => {
  const f = toForm([], catalog);
  assert.deepEqual(f.lists, []);
  assert.equal(f.mode, 'block');
  assert.equal(f.fallback, 'open');
  assert.equal(f.schedule, 'daily');
  assert.equal(f.stats && f.statsNames && !f.recent, true);
  // as the first boot leaves them: two lists on (and, from an earlier one, a preset's name)
  const first = [
    section('dnsfilter', 'dnsfilter', { enabled: '0', preset: 'balanced', schedule: 'daily', time: '04:17' }),
    section('dnsfilter_list', 'list_b1', { id: 'b1', enabled: '1' }),
    section('dnsfilter_list', 'list_b2', { id: 'b2', enabled: '1' }),
  ];
  const g = toForm(first, catalog);
  assert.deepEqual(g.lists, ['b1', 'b2']);
  assert.equal(g.time, '04:17');
});

test('a save writes the options, turns each list on or off, and drops the preset’s name nothing reads', () => {
  const before = {
    milkflint: [
      section('dnsfilter', 'dnsfilter', { preset: 'balanced', schedule: 'daily', time: '04:00' }),
      section('dnsfilter_list', 'list_b1', { id: 'b1', enabled: '1' }),
    ],
  };
  const f = { ...toForm(before.milkflint, catalog), lists: ['s2', 's1'], recent: true, fallback: 'block' as const };
  const after = applied(before, toChanges(f, before.milkflint, catalog))['milkflint'] ?? [];
  const opt = (name: string, option: string): unknown => after.find((s) => s['.name'] === name)?.[option];
  assert.equal(opt('dnsfilter', '.type'), 'dnsfilter');
  assert.equal(opt('dnsfilter', 'recent'), '1');
  assert.equal(opt('dnsfilter', 'fallback'), 'block');
  assert.equal(opt('dnsfilter', 'preset'), undefined);
  assert.equal(opt('list_b1', 'enabled'), '0');
  for (const id of ['s1', 's2']) {
    assert.equal(opt(sectionName(id), '.type'), 'dnsfilter_list');
    assert.equal(opt(sectionName(id), 'id'), id);
    assert.equal(opt(sectionName(id), 'enabled'), '1');
  }
  assert.equal(sectionName('hagezi-pro'), 'list_hagezi_pro');
  // nothing changed: nothing written
  const again = toForm(after, catalog);
  assert.deepEqual(toChanges(again, after, catalog), []);
});

test('your own lists: each one’s switch read from its section, and a save writes only the ones changed', () => {
  const mine: Catalog = { ...catalog, own: [own('mine', true, null), own('work', false, null), own('pasted', true, null)] };
  const before = {
    milkflint: [
      section('dnsfilter', 'dnsfilter', { schedule: 'daily', time: '04:00' }),
      section('dnsfilter_list', 'list_b1', { id: 'b1', enabled: '1' }),
      section('dnsfilter_list', 'mine', { id: 'mine', enabled: '1', url: ['https://example.org/mine'] }),
      section('dnsfilter_list', 'work', { id: 'work', enabled: '0', url: ['https://example.org/work'] }),
      section('dnsfilter_list', 'pasted', { id: 'pasted', enabled: '1', file: '/etc/milkflint/dnsfilter/lists/pasted' }),
    ],
  };
  const f = toForm(before.milkflint, mine);
  // the catalog's lists and your own are kept apart
  assert.deepEqual(f.lists, ['b1']);
  assert.deepEqual(f.own, ['mine', 'pasted']);
  assert.deepEqual(toChanges(f, before.milkflint, mine), []);
  // one off, one on, one left alone (and one removed since, which has no section: nothing written for it)
  const changes = toChanges({ ...f, own: ['work', 'pasted', 'gone'] }, before.milkflint, mine);
  assert.deepEqual(changes, [
    { op: 'set', config: 'milkflint', section: 'mine', values: { enabled: '0' } },
    { op: 'set', config: 'milkflint', section: 'work', values: { enabled: '1' } },
  ]);
  const after = applied(before, changes)['milkflint'] ?? [];
  // what it is and where it comes from stay as they were
  assert.deepEqual(after.find((s) => s['.name'] === 'mine')?.['url'], ['https://example.org/mine']);
  assert.deepEqual(toForm(after, mine).own, ['work', 'pasted']);
  assert.deepEqual(toForm(after, mine).lists, ['b1']);
});

test('the form refuses what the router would', () => {
  const ok = toForm([], catalog);
  const schema = formSchema(catalog);
  assert.equal(schema.safeParse(ok).success, true);
  assert.equal(schema.safeParse({ ...ok, ttl: '3601' }).success, false);
  assert.equal(schema.safeParse({ ...ok, ttl: 'x' }).success, false);
  assert.equal(schema.safeParse({ ...ok, time: '25:00' }).success, false);
  const ids = (n: number): string[] => Array.from({ length: n }, (_, i) => `l${String(i)}`);
  assert.equal(schema.safeParse({ ...ok, lists: ids(32) }).success, true);
  assert.equal(schema.safeParse({ ...ok, lists: ids(33) }).success, false);
  assert.equal(listsError(ids(33), [], catalog), 'At most 32 lists can be on: turn some off.');
  // your own lists switched on count among the 32, as the router counts them; one that is off doesn't,
  // nor one removed since its switch was changed
  const withOwn: Catalog = { ...catalog, own: [own('a', true, null), own('b', true, null), own('c', false, null)] };
  assert.equal(listsError(ids(30), ['a', 'b', 'gone'], withOwn), undefined);
  assert.equal(listsError(ids(31), ['a', 'b'], withOwn), 'At most 32 lists can be on, your own 2 among them: turn some off.');
  // one of them switched off, not saved yet: room for the catalog's again
  assert.equal(listsError(ids(31), ['a'], withOwn), undefined);
  const refused = formSchema(withOwn).safeParse({ ...ok, lists: ids(31), own: ['a', 'b'] });
  assert.deepEqual(
    refused.error?.issues.map((i) => i.path),
    [['lists']],
  );
  // a list only a group has takes a place too, once
  const kids = new Map([
    ['kids', ['Kids']],
    ['l0', ['Kids']],
  ]);
  assert.equal(formSchema(catalog, kids).safeParse({ ...ok, lists: ids(31) }).success, true);
  assert.equal(formSchema(catalog, kids).safeParse({ ...ok, lists: ids(32) }).success, false);
});

test('memory as the router counts it: 17 bytes a rule and 4 MB; a list with no size as 100,000 rules', () => {
  assert.deepEqual(neededKb(['l1'], [], catalog), { kb: Math.ceil((1000 * 17 + 4 * 1024 * 1024) / 1024), unknown: 0 });
  const b = neededKb(['b1', 'b2'], [], catalog);
  assert.equal(b.unknown, 1);
  assert.equal(b.kb, Math.ceil(((2000 + 100_000) * 17 + 4 * 1024 * 1024) / 1024));
  // its last good update's count, once it has one
  const measured: Catalog = {
    ...catalog,
    lists: catalog.lists.map((l) =>
      l.id === 'b2' ? { ...l, last: { name: 'b2', verdict: 'good', reason: null, rules: 50 } } : l,
    ),
  };
  assert.equal(neededKb(['b2'], [], measured).unknown, 0);
  // your own lists that are on count too, as the router counts them: their last good count, else 100,000 rules
  const withOwn: Catalog = {
    ...catalog,
    own: [
      own('fetched', true, { name: 'fetched', verdict: 'good', reason: null, rules: 500 }),
      own('new', true, null),
      own('failing', true, { name: 'failing', verdict: 'failed', reason: 'network', rules: null }),
      own('off', false, { name: 'off', verdict: 'good', reason: null, rules: 9_000_000 }),
    ],
  };
  const o = neededKb(['l1'], ['fetched', 'new', 'failing'], withOwn);
  assert.equal(o.unknown, 2);
  assert.equal(o.kb, Math.ceil(((1000 + 500 + 2 * 100_000) * 17 + 4 * 1024 * 1024) / 1024));
  // by the page's switches, not by what is saved: one switched off leaves, one switched on counts
  assert.equal(
    neededKb(['l1'], ['fetched', 'off'], withOwn).kb,
    Math.ceil(((1000 + 500 + 9_000_000) * 17 + 4 * 1024 * 1024) / 1024),
  );
});

test('the sentence naming the lists that are on, and the table with them first', () => {
  const text = (parts: ListsPart[]): string => parts.map((p) => (typeof p === 'string' ? p : p.name)).join('');
  // a list the catalog has no size for is named without one
  assert.equal(text(listsSentence(['b1', 'b2'], [], catalog)), '2 lists are on: b1 (2,000 rules) and b2.');
  assert.equal(text(listsSentence(['l1'], [], catalog)), '1 list is on: l1 (1,000 rules).');
  // in the catalog's order, whatever order they were turned on in
  assert.equal(
    text(listsSentence(['s2', 'l1', 'b2'], [], catalog)),
    '3 lists are on: l1 (1,000 rules), b2 and s2 (4,000 rules).',
  );
  assert.equal(text(listsSentence([], [], catalog)), 'No lists are on yet: turn them on with the switches below.');
  // your own lists that are on, after the catalog's, by their names
  const mine: Catalog = { ...catalog, own: [own('mine', true, null), own('spare', false, null)] };
  assert.equal(text(listsSentence(['l1'], ['mine'], mine)), '2 lists are on: l1 (1,000 rules) and mine.');
  assert.equal(text(listsSentence([], ['mine'], mine)), '1 list is on: mine.');
  assert.equal(text(listsSentence([], [], mine)), 'No lists are on yet: turn them on with the switches below.');
  // six are named; more than six, the first five and how many more
  const many: Catalog = { ...catalog, lists: Array.from({ length: 9 }, (_, i) => list(`m${String(i)}`, 10)) };
  const ids = many.lists.map((l) => l.id);
  assert.match(text(listsSentence(ids.slice(0, 6), [], many)), /^6 lists are on: .*m4 \(10 rules\) and m5 \(10 rules\)\.$/);
  assert.equal(
    text(listsSentence(ids, [], many)),
    '9 lists are on: m0 (10 rules), m1 (10 rules), m2 (10 rules), m3 (10 rules), m4 (10 rules) and 4 more.',
  );
  // each name carries its home page (a link when there is one)
  const homed: Catalog = {
    ...catalog,
    lists: catalog.lists.map((l) => (l.id === 'b1' ? { ...l, name: 'B one', home: 'https://example.org/b1' } : l)),
  };
  assert.deepEqual(
    listsSentence(['b1', 'b2'], [], homed).filter((p) => typeof p !== 'string'),
    [
      { id: 'b1', name: 'B one', home: 'https://example.org/b1' },
      { id: 'b2', name: 'b2', home: '' },
    ],
  );
  // the table: the lists in use first, then the rest, each in the catalog's order
  assert.deepEqual(
    onFirst(catalog.lists, ['s2', 'b1']).map((l) => l.id),
    ['b1', 's2', 'l1', 'b2', 's1'],
  );
  assert.deepEqual(
    onFirst(catalog.lists, []).map((l) => l.id),
    ['l1', 'b1', 'b2', 's1', 's2'],
  );
});

test('the memory it uses now, in a sentence: a part that is zero left out, nothing when not known', () => {
  assert.equal(
    usingText({ index_kb: 8806, kept_kb: 3482, programs_kb: 4500 }),
    'Using about 16 MB of memory: 8.6 MB for the lists in use, 3.4 MB for the ones before them, kept in case the new ones fail, and 4.4 MB for the filter’s programs.',
  );
  // no index before this one
  assert.equal(
    usingText({ index_kb: 8806, kept_kb: 0, programs_kb: 4500 }),
    'Using about 13 MB of memory: 8.6 MB for the lists in use and 4.4 MB for the filter’s programs.',
  );
  // starting: no index yet
  assert.equal(
    usingText({ index_kb: 0, kept_kb: 0, programs_kb: 4500 }),
    'Using about 4.4 MB of memory, for the filter’s programs.',
  );
  // not running, or an older router that doesn't say
  assert.equal(usingText(null), undefined);
  assert.equal(usingText(undefined), undefined);
  assert.equal(usingText({ index_kb: 0, kept_kb: 0, programs_kb: 0 }), undefined);
});

const status = (over: Partial<Parameters<typeof describe>[0]>): Parameters<typeof describe>[0] => ({
  enabled: true,
  installed: true,
  mode: 'block',
  fallback: 'open',
  state: { state: 'filtering' },
  front: { paused: 0 },
  update: null,
  adguardhome: false,
  ...over,
});

test('a list’s size: its last good update’s count, else the catalog’s; its last update, when and what', () => {
  const good = { name: 'pol', verdict: 'good' as const, reason: null, rules: 380 };
  // no size in the catalog, measured since: the measured one, as the router counts it for an update
  assert.equal(knownRules(null, good), 380);
  assert.equal(knownRules(1000, good), 380);
  assert.equal(knownRules(null, null), null);
  assert.equal(knownRules(1000, { ...good, verdict: 'failed', rules: null }), 1000);
  assert.equal(knownRules(1000, { ...good, verdict: 'suspect', rules: 12 }), 1000);
  const pol = { ...list('pol', null), last: good };
  assert.equal(neededKb(['pol'], [], { ...catalog, lists: [pol] }).unknown, 0);
  // the result and its time from the status's last round; the catalog's, without a time, before there is a status
  const at = 1_800_000_000;
  assert.deepEqual(listUpdate(pol, undefined), { result: good, at: undefined });
  assert.deepEqual(listUpdate(pol, { at, round: { lists: [{ ...good, rules: 400 }] } }), {
    result: { ...good, rules: 400 },
    at,
  });
  assert.deepEqual(listUpdate(pol, { at, round: { lists: [] } }), { result: null, at: undefined });
  // a round that failed keeps the one before's account, and its time
  assert.deepEqual(listUpdate(pol, { at, round: { at: at - 86_400, lists: [good] } }), {
    result: good,
    at: at - 86_400,
  });
  assert.deepEqual(listUpdate(pol, null), { result: null, at: undefined });
  // in words
  const when = whenText(at);
  assert.match(when, /^.+ at \d\d:\d\d$/);
  assert.equal(lastUpdateText(good, null, at), `Fetched on ${when}: 380 rules`);
  assert.equal(lastUpdateText(good, null, undefined), '380 rules');
  assert.equal(lastUpdateText({ ...good, rules: null }, null, at), `Fetched on ${when}`);
  const failed = { ...good, verdict: 'failed' as const, reason: 'too-slow', rules: null };
  assert.equal(lastUpdateText(failed, null, at), `${resultText(failed, null)}, on ${when}`);
  assert.equal(lastUpdateText(null, at, at), `${resultText(null, at)}, since ${when}`);
  assert.equal(lastUpdateText(null, null, at), resultText(null, null));
});

test('what the filter is doing, in a sentence', () => {
  assert.equal(describe(status({})).title, 'Filtering');
  assert.equal(describe(status({ enabled: false })).tone, 'off');
  assert.equal(describe(status({ state: { state: 'starting' } })).title, 'Starting: not filtering yet');
  assert.match(
    describe(status({ state: { state: 'starting' }, update: { result: 'refused' } })).sentence,
    /turn some of them off/,
  );
  assert.equal(describe(status({ state: { state: 'crash-loop' } })).tone, 'bad');
  assert.match(describe(status({ state: { state: 'down' }, fallback: 'block' })).sentence, /fail/);
  assert.equal(describe(status({ state: { state: 'yielded' } })).tone, 'warn');
  assert.equal(describe(status({ front: { paused: 300 } })).title, 'Paused');
  assert.equal(describe(status({ mode: 'observe' })).title, 'Watching only');
  assert.equal(describe(status({ installed: false })).title, 'Not in this firmware');
  // access point mode: stopped on purpose, its state gone; not "not answering"
  const ap = describe(status({ state: null, access_point: true, fallback: 'block' }));
  assert.deepEqual([ap.title, ap.tone], ['Not used in access point mode', 'off']);
  assert.equal(describe(status({ state: null })).title, 'Not answering');
  assert.equal(describe(status({ enabled: false, access_point: true })).title, 'Off');
});

test('a round of updates under way, in words by its stage', () => {
  const round = { since: 1_765_300_000, why: 'now', stage: 'fetching', fetched: 3, lists: 9 };
  assert.equal(updatingText(round), 'Updating the lists: fetching them (3 of 9)…');
  assert.equal(updatingText({ ...round, fetched: 0 }), 'Updating the lists: fetching them (0 of 9)…');
  assert.equal(updatingText({ ...round, stage: 'building', fetched: 9 }), 'Updating the lists: building the new index…');
  assert.equal(updatingText({ ...round, stage: 'loading', fetched: 9 }), 'Updating the lists: putting it in use…');
  // a stage a newer router may add: still said to be updating
  assert.equal(updatingText({ ...round, stage: 'checking' }), 'Updating the lists…');
});

test('a list’s last update and a line not taken, in words', () => {
  assert.equal(resultText(null, null), 'Not fetched yet');
  assert.equal(resultText({ name: 'a', verdict: 'good', reason: null, rules: 12345 }, null), '12,345 rules');
  assert.match(resultText({ name: 'a', verdict: 'failed', reason: 'html', rules: null }, null), /web page/);
  assert.match(resultText({ name: 'a', verdict: 'suspect', reason: null, rules: 1 }, null), /smaller/);
  assert.match(resultText({ name: 'a', verdict: 'suspect', reason: 'shrank', rules: 1 }, null), /smaller/);
  assert.equal(resultText(null, 1_800_000_000), 'Not in use: it didn’t work at an earlier update');
  const limited = { name: 'a', verdict: 'failed', reason: 'rule-limit', rules: null } as const;
  assert.equal(resultText(limited, null), 'Too many rules to load the whole list');
  assert.equal(unkeepable({ result: null, failed: limited.reason }), 'Too many rules to load the whole list.');
  // a list that came with no rules was fetched: it isn't worded as a failed fetch
  // a pasted list whose text is gone: nothing was fetched
  const gone = { name: 'a', verdict: 'failed', reason: 'unreadable', rules: null } as const;
  assert.equal(resultText(gone, null), 'It couldn’t be read');
  assert.equal(resultText(gone, 1_800_000_000), 'Not in use: it couldn’t be read');
  assert.equal(unkeepable({ result: null, failed: gone.reason }), 'It couldn’t be read.');
  const none = { name: 'a', verdict: 'failed', reason: 'no-rules', rules: 0, not_understood: 1008 } as const;
  assert.equal(resultText(none, null), 'Nothing in it could be used (1,008 lines not understood)');
  assert.equal(resultText({ ...none, not_understood: 1 }, null), 'Nothing in it could be used (1 line not understood)');
  // a router before it said how many
  assert.equal(resultText({ ...none, not_understood: null }, null), 'Nothing in it could be used');
  assert.equal(resultText({ name: 'a', verdict: 'failed', reason: 'no-rules', rules: 0 }, null), 'Nothing in it could be used');
  assert.doesNotMatch(resultText(none, null), /fetch/);
  // left out: not in use, and why
  assert.equal(resultText(none, 1_800_000_000), 'Not in use: nothing in it could be used (1,008 lines not understood)');
  assert.equal(
    resultText({ name: 'a', verdict: 'failed', reason: 'network', rules: null }, 1_800_000_000),
    'Not in use: couldn’t fetch it (no answer from its address)',
  );
  assert.equal(
    resultText({ name: 'a', verdict: 'failed', reason: 'network', rules: null }, null),
    'Couldn’t fetch it (no answer from its address)',
  );
  // mostly not understood, used as it is
  const garbled = { name: 'a', verdict: 'suspect', reason: 'garbled', rules: 3, not_understood: 7 } as const;
  assert.equal(resultText(garbled, null), '3 rules, 7 lines not understood');
  assert.equal(resultText({ ...garbled, rules: null }, null), 'Mostly not understood');
  // a list of your own tried alone: its fetch's word in words, and none kept without a usable rule
  assert.equal(unkeepable({ result: null, failed: 'network' }), 'No answer from its address.');
  assert.equal(unkeepable({ result: null, failed: 'start' }), 'The router’s fetching program didn’t run.');
  assert.equal(unkeepable({ result: null, failed: null }), 'It couldn’t be read.');
  for (const word of ['start', 'network', 'html', 'too-large', 'too-slow', 'ratio', 'gzip']) {
    assert.notEqual(reasonText(word), word);
  }
  assert.match(unkeepable({ result: { rules: 0 }, failed: null }) ?? '', /fail at every update/);
  assert.equal(unkeepable({ result: { rules: 1 }, failed: null }), undefined);
  assert.match(skipText('top-level'), /top-level/);
  assert.equal(skipText('something-new'), 'something-new');
  assert.deepEqual(
    dayTotals([
      { asked: 3, blocked: 1 },
      { asked: 1, blocked: 0 },
    ]),
    { asked: 4, blocked: 1, share: '25.0 %' },
  );
  assert.equal(dayTotals([]).share, '—');
});

test('your own rules’ box once the router’s text changed: followed when untouched, else a gained line added to the edits', () => {
  const allow = '||ads.example^\n@@||shop.example^\n';
  assert.equal(followRules('||ads.example^\n', '||ads.example^\n', allow), allow);
  // edits kept, the line the router gained added unless the box has it
  assert.equal(
    followRules('||ads.example^\n||more.example^', '||ads.example^\n', allow),
    `||ads.example^\n||more.example^\n@@||shop.example^\n`,
  );
  assert.equal(followRules('@@||shop.example^\n||x.example^\n', '||ads.example^\n', allow), '@@||shop.example^\n||x.example^\n');
  assert.equal(followRules('', '||ads.example^\n', allow), '@@||shop.example^\n');
  // the router lost a line: the edits stay as they are
  assert.equal(followRules('||ads.example^\n||y^\n', '||ads.example^\n||z^\n', '||ads.example^\n'), '||ads.example^\n||y^\n');
});

test('a text sent to the router: measured as it goes (JSON, UTF-8), refused over the web server’s limit', () => {
  assert.equal(sentBytes('ab'), 4);
  // a line break goes as two characters, a letter with an accent as two bytes
  assert.equal(sentBytes('a\nb'), 6);
  assert.equal(sentBytes('é'), 4);
  const most = 'a'.repeat(SEND_MOST - 2);
  assert.equal(tooLongText(most, 'rules'), undefined);
  assert.match(
    tooLongText(`${most}a`, 'rules') ?? '',
    /^Too long to send to the router: your own rules can be about 60 KB at most\.$/,
  );
  // a list: its address instead
  assert.match(tooLongText(`${most}a`, 'list') ?? '', /Give its address instead\.$/);
  // what JSON writes longer counts as it goes: 30,000 line breaks are 60,000 bytes and more
  assert.notEqual(tooLongText('\n'.repeat(30_000), 'list'), undefined);
});

test('the hours as the chart draws them: the last day, each at its hour’s end on this browser’s clock, none before the front started', () => {
  const readAt = 1_800_000_000;
  const hour = (number: number, asked: number) => ({ number, asked, blocked: asked / 10 });
  // the front up 10 h 10 min: hours 0 to 10, the last going on now; hours with nothing counted are not sent
  const young = hourSeries({ now: 10 * 3600 + 600, hours: [hour(8, 100), hour(10, 50)] }, readAt);
  assert.equal(young.asked.length, 11);
  assert.deepEqual(young.asked.at(-1), [readAt, 50]);
  // hour 9 ended 10 minutes ago, hour 8 an hour before that
  assert.deepEqual(young.asked.at(-2), [readAt - 600, 0]);
  assert.deepEqual(young.asked.at(-3), [readAt - 600 - 3600, 100]);
  assert.deepEqual(young.blocked.at(-3), [readAt - 600 - 3600, 10]);
  assert.deepEqual([young.from, young.to], [readAt - 86_400, readAt]);
  // up 30 hours: the last 24
  const old = hourSeries({ now: 30 * 3600 + 5, hours: [] }, readAt);
  assert.equal(old.asked.length, 24);
  assert.ok(old.asked.every(([t, v]) => v === 0 && t > readAt - 86_400));
});

test('the record type picker and lookup history agree on every selector', () => {
  assert.equal(CHECK_TYPES.length, 31);
  assert.equal(new Set(CHECK_TYPES.map(([, name]) => name)).size, CHECK_TYPES.length);
  for (const [code, name] of CHECK_TYPES) assert.equal(typeName(code), name);
  assert.equal(typeName(99), 'SPF');
  assert.equal(typeName(257), 'CAA');
  assert.equal(typeName(65000), '65000');
});

test('a lookup’s time of day, its type by name, what was done and how long it took', () => {
  // `at` counts from the front's start, as its hours' `now` does
  assert.equal(frontTime(2025, 3000, 1_800_000_000), 1_800_000_000 - 975);
  assert.equal(typeName(1), 'A');
  assert.equal(typeName(28), 'AAAA');
  assert.equal(typeName(65), 'HTTPS');
  assert.equal(typeName(12), 'PTR');
  assert.equal(outcomeText('blocked', ['HaGeZi’s Pro Blocklist']), 'Blocked by HaGeZi’s Pro Blocklist');
  assert.equal(outcomeText('observed', ['A', 'B']), 'Would be blocked by A, B');
  assert.equal(outcomeText('forwarded', []), 'Looked up');
  assert.equal(outcomeText('rewritten', []), 'Given safe results');
  assert.equal(outcomeText('something-new', []), 'something-new');
  assert.equal(tookText(400), '0.4 ms');
  assert.equal(tookText(10_663), '11 ms');
  assert.equal(tookText(1_234_567), '1.2 s');
});

test('under the chart, while the filter has counted for less than a day: since when, and why it is short', () => {
  const at = (h: number, m: number): number => new Date(2026, 11, 9, h, m).getTime() / 1000;
  // started 42 minutes ago, at noon
  assert.equal(
    countingSince(42 * 60, at(12, 0), 300),
    'Counting since 11:18 today, when the filter last started. The chart gains a point every five minutes, and starts again when the filter restarts.',
  );
  // from an older router, by the hour
  assert.equal(
    countingSince(42 * 60, at(12, 0), 3600),
    'Counting since 11:18 today, when the filter last started. The chart gains a point each hour, and starts again when the filter restarts.',
  );
  // started before midnight
  assert.match(countingSince(2 * 3600, at(0, 30), 300) ?? '', /^Counting since 22:30 yesterday, when the filter last started\./);
  // a full day counted: no line
  assert.equal(countingSince(86_400, at(12, 0), 300), undefined);
  assert.equal(countingSince(30 * 3600, at(12, 0), 3600), undefined);
});

test('the chart of lookups: every five minutes over the hours counted, or by the hour from an older router', () => {
  const readAt = 1_800_000_000;
  // every five minutes since the front started, a day of them at most, each with a lookup a minute
  const counted = (now: number) => {
    const newest = Math.floor(now / 300);
    const first = Math.max(0, newest - 287);
    const slots = Array.from({ length: newest - first + 1 }, (_, i) => ({ number: first + i, asked: 5, blocked: 1 }));
    return { now, hours: [], five_minutes: { now, secs: 300, slots } };
  };
  // its first minutes: an hour wide, a point each five minutes, the one going on now at the end, dots
  const first = lookupsSeries(counted(42 * 60), readAt);
  assert.deepEqual([first.span, first.from, first.to, first.step, first.dots], ['1 hour', readAt - 3600, readAt, 300, true]);
  assert.equal(first.asked.length, 9);
  assert.deepEqual(first.asked[0], [readAt - (42 * 60 - 300), 5]);
  assert.deepEqual(first.asked.at(-1), [readAt, 5]);
  assert.deepEqual(first.blocked.at(-1), [readAt, 1]);
  // an hour exactly, and a second more
  assert.equal(lookupsSeries(counted(3600), readAt).span, '1 hour');
  assert.equal(lookupsSeries(counted(3601), readAt).span, '2 hours');
  // six hours: the axis from six hours ago, no dots
  const six = lookupsSeries(counted(5.5 * 3600), readAt);
  assert.deepEqual([six.span, six.from, six.dots, six.asked.length], ['6 hours', readAt - 6 * 3600, false, 67]);
  assert.ok(six.asked.every(([t]) => t >= six.from && t <= readAt));
  // a full day and more: the last day's 288, from 24 hours ago
  const day = lookupsSeries(counted(30 * 3600 + 100), readAt);
  assert.deepEqual([day.span, day.from, day.asked.length], ['24 hours', readAt - 86_400, 288]);
  assert.ok((day.asked[0]?.[0] ?? 0) > day.from);
  // an older router: no five minutes, the hours over the whole day as before
  const old = lookupsSeries({ now: 42 * 60, hours: [{ number: 0, asked: 7, blocked: 2 }] }, readAt);
  assert.deepEqual([old.span, old.from, old.step, old.dots], ['24 hours', readAt - 86_400, 3600, true]);
  assert.deepEqual(old.asked, [[readAt, 7]]);
});

test('the chart as the page and Home’s widget draw it: its span in words, the day’s totals, since when', () => {
  const readAt = 1_800_000_000;
  const hours = [
    { number: 6, asked: 1_200, blocked: 150 },
    { number: 7, asked: 800, blocked: 50 },
  ];
  const five = (now: number) => ({ now, secs: 300, slots: [{ number: Math.floor(now / 300), asked: 9, blocked: 1 }] });
  // over a day counted: the last day, the totals the hours', the blocked with their share, no word on since when
  const day = lookupsView({ now: 30 * 3600, hours, five_minutes: five(30 * 3600) }, readAt);
  assert.deepEqual([day.last, day.totals.asked, day.totals.blocked, day.blockedFigure], ['day', 2_000, 200, '200 · 10.0 %']);
  assert.equal(day.label, 'Lookups and blocked lookups every five minutes over the last day');
  assert.equal(day.since, undefined);
  // 42 minutes: the last hour, nothing blocked yet (no share), and since when
  const start = lookupsView({ now: 42 * 60, hours: [], five_minutes: five(42 * 60) }, readAt);
  assert.deepEqual([start.last, start.blockedFigure], ['hour', '0']);
  assert.match(start.since ?? '', /^Counting since \d\d:\d\d (today|yesterday)/);
  // five and a half hours: six; an older router: the hours, over the day
  assert.equal(lookupsView({ now: 5.5 * 3600, hours, five_minutes: five(5.5 * 3600) }, readAt).last, '6 hours');
  const old = lookupsView({ now: 30 * 3600, hours }, readAt);
  assert.deepEqual([old.last, old.label], ['day', 'Lookups and blocked lookups per hour over the last day']);
  assert.deepEqual(['1 hour', '6 hours', '24 hours'].map(lastText), ['hour', '6 hours', 'day']);
});

test('Home’s lookups widget: two rows tall the chart and the busiest; one row tall (2×1) the chart alone', () => {
  for (const size of [
    { w: 4, h: 2 },
    { w: 3, h: 2 },
  ])
    assert.deepEqual(insightsParts(size), { lists: true, chartAlone: false });
  assert.deepEqual(insightsParts({ w: 2, h: 1 }), { lists: false, chartAlone: true });
});
