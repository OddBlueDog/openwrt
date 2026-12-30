// A filtering choice of its own, as the pages read and save it, and who has
// one: Device control's people and the networks.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { parsePeople } from '@/features/device-control/model';
import {
  chosen,
  choiceValues,
  filteringWords,
  filterOn,
  NO_CHOICE,
  parseChoice,
  parseNetworkChoices,
} from '@/features/dnsfilter/choice';
import { alsoOnFor, everyone, networkChanges, ungrouped } from '@/features/dnsfilter/who';
import type { Section } from '@/lib/api/uci';

const section = (type: string, name: string, options: Record<string, string | string[]>): Section => ({
  '.type': type,
  '.name': name,
  ...options,
});

const KID = '02:00:00:00:00:01';
const TV = '02:00:00:00:00:02';

const milkflint: Section[] = [
  section('person', 'devctl_kid1', {
    name: 'Kids',
    device: [KID],
    safesearch: '1',
    youtube: 'strict',
    dns_list: ['hagezi-gambling-blocklist', 'own_list'],
  }),
  section('person', 'devctl_tv00', { device: [TV], dns_mode: 'off', dns_list: 'hagezi-nsfw' }),
  section('dnsfilter_network', 'net_guest', { network: 'guest', dns_mode: 'security' }),
];

const devices = [
  { mac: KID, name: 'tablet' },
  { mac: TV, name: 'television' },
  { mac: '02:00:00:00:00:03', name: undefined },
];

test('a choice reads from its section, and what is the default is left out of it', () => {
  assert.deepEqual(parseChoice(undefined), NO_CHOICE);
  assert.deepEqual(parseChoice(section('person', 'devctl_aaaa', { dns_mode: 'loud', youtube: '1' })), NO_CHOICE);
  const [kids] = parsePeople(milkflint);
  assert.ok(kids);
  assert.deepEqual(choiceValues(kids), {
    dns_mode: undefined,
    dns_list: ['hagezi-gambling-blocklist', 'own_list'],
    safesearch: '1',
    youtube: 'strict',
  });
  assert.equal(chosen(NO_CHOICE), false);
  assert.equal(chosen(kids), true);
  // nothing is added to nothing
  assert.equal(choiceValues({ ...kids, filtering: 'off' })['dns_list'], undefined);
});

test('a choice’s filtering is said in words', () => {
  assert.deepEqual(filteringWords(NO_CHOICE), []);
  const [kids] = parsePeople(milkflint);
  assert.ok(kids);
  assert.deepEqual(filteringWords(kids), ['Gambling', 'YouTube restricted (strict)']);
  assert.deepEqual(filteringWords({ ...kids, filtering: 'off', youtube: 'off' }), ['Unfiltered']);
});

test('who has a choice, the devices in no group and the lists only some have', () => {
  const who = everyone(milkflint, devices);
  assert.deepEqual(
    who.map((w) => [w.id, w.name]),
    [
      ['devctl_kid1', 'Kids'],
      ['devctl_tv00', 'television'],
      ['net_guest', 'Everyone on Guests'],
    ],
  );
  assert.deepEqual(ungrouped(who, devices), [devices[2]]);
  // an unfiltered one has no lists
  assert.deepEqual(
    [...alsoOnFor(who)],
    [
      ['hagezi-gambling-blocklist', ['Kids']],
      ['own_list', ['Kids']],
    ],
  );
});

test('a network’s choice is a section of its own, gone when it is the default', () => {
  assert.deepEqual(networkChanges('lan', { ...NO_CHOICE, safeSearch: true }, milkflint), [
    {
      op: 'add',
      config: 'milkflint',
      type: 'dnsfilter_network',
      name: 'net_lan',
      values: { network: 'lan', safesearch: '1' },
    },
  ]);
  assert.deepEqual(networkChanges('guest', { ...NO_CHOICE, youtube: 'moderate' }, milkflint), [
    { op: 'set', config: 'milkflint', section: 'net_guest', values: { youtube: 'moderate' } },
    { op: 'unset', config: 'milkflint', section: 'net_guest', options: ['dns_mode'] },
  ]);
  assert.deepEqual(networkChanges('guest', NO_CHOICE, milkflint), [{ op: 'delete', config: 'milkflint', section: 'net_guest' }]);
  assert.deepEqual(networkChanges('lan', NO_CHOICE, milkflint), []);
  assert.deepEqual(
    parseNetworkChoices(milkflint).map((n) => n.network),
    ['guest'],
  );
});

test('the choices are carried out while Filtered Milk is on', () => {
  assert.equal(filterOn(milkflint), false);
  assert.equal(filterOn([...milkflint, section('dnsfilter', 'dnsfilter', { enabled: '1' })]), true);
});
