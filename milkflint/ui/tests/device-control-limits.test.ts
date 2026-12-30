// App blocks and time limits: what a save writes and keeps (sections written
// by hand too), the set and rule a limit on the internet needs, the room the
// router has for choices of their own, when Filtered Milk is needed, how the
// sheet opens again, a limit's words, the state of a card once time is used
// up, and which limitations are said.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  asksForFilter,
  blockError,
  cautions,
  CHOICES_MAX,
  limitError,
  type LimitForm,
  limitPercent,
  type LimitStatus,
  limitText,
  needsFilter,
  NO_LIMIT,
  notices,
  type NoticeFacts,
  ownChoices,
  parseBlocks,
  parseLimit,
  roomError,
  stateNow,
} from '../src/features/device-control/limits-model.ts';
import { deviceRules, NO_OVERRIDES, parsePeople, personChanges, type PersonForm } from '../src/features/device-control/model.ts';
import { initialForm, sheetFormSchema } from '../src/features/device-control/sheet-form.ts';
import { entries, entryState } from '../src/features/device-control/view.ts';
import { networkChanges } from '../src/features/dnsfilter/who.ts';
import { NO_CHOICE } from '../src/features/dnsfilter/choice.ts';
import { parseFirewall } from '../src/features/firewall/model.ts';
import type { Section } from '../src/lib/api/uci.ts';
import { formErrors } from '../src/lib/form/errors.ts';
import { applied, section } from './uci-fixture.ts';

const SAM = 'devctl_s4m0';
const PHONE = 'aa:00:00:00:00:01';
const zones: Section[] = [
  section('zone', 'lan', { name: 'lan', network: ['lan'] }),
  section('zone', 'wan', { name: 'wan', network: ['wan'], masq: '1' }),
];

const limit = (over: Partial<LimitForm> = {}): LimitForm => ({ ...NO_LIMIT, on: true, ...over });
const form = (over: Partial<PersonForm> = {}): PersonForm => ({
  ...NO_CHOICE,
  lists: [],
  name: 'Sam',
  devices: [PHONE],
  windows: [],
  always: false,
  guest: false,
  ...over,
});

interface Configs {
  firewall: Section[];
  milkflint: Section[];
}

function save(before: Configs, f: PersonForm | undefined): Configs {
  const changes = personChanges(SAM, f, {
    cfg: parseFirewall(before.firewall),
    firewall: before.firewall,
    milkflint: before.milkflint,
    deviceName: () => undefined,
  });
  const after = applied({ ...before }, changes);
  return { firewall: after['firewall'] ?? [], milkflint: after['milkflint'] ?? [] };
}

const empty: Configs = { firewall: zones, milkflint: [] };
const has = (sections: Section[], name: string): boolean => sections.some((s) => s['.name'] === name);

test('app blocks and a limit are written as sections and read back as they were', () => {
  const blocks = [
    { apps: ['tiktok'], times: undefined },
    { apps: ['youtube', 'roblox'], times: { start: '21:00', stop: '07:00', days: ['Mon' as const, 'Tue' as const] } },
  ];
  const set = limit({ weekday: '45', weekend: '', windowed: true, count: 'session', then: 'apps', apps: ['youtube'] });
  const after = save(empty, form({ blocks, limit: set }));
  assert.deepEqual(parseBlocks(after.milkflint, SAM), blocks);
  assert.deepEqual(parseLimit(after.milkflint, SAM), { ...set, weekend: '' });
  // nothing to change the second time
  assert.deepEqual(save(after, form({ blocks, limit: set })), after);
});

test('a form that says nothing of them leaves them; one without any takes them out; so does deleting', () => {
  const after = save(empty, form({ blocks: [{ apps: ['tiktok'], times: undefined }], limit: limit() }));
  const kept = save(after, form({ name: 'Samuel' }));
  assert.equal(parseBlocks(kept.milkflint, SAM).length, 1);
  assert.equal(parseLimit(kept.milkflint, SAM).on, true);
  const cleared = save(after, form({ blocks: [], limit: { ...NO_LIMIT } }));
  assert.equal(parseBlocks(cleared.milkflint, SAM).length, 0);
  assert.equal(parseLimit(cleared.milkflint, SAM).on, false);
  assert.deepEqual(save(after, undefined).milkflint, []);
});

test('sections written by hand are read as the router reads them, and keep their names', () => {
  const times = { start_time: '9:00', stop_time: '17:30', weekdays: ['sat', 'SUN'] };
  const milkflint = [
    section('devctl_apps', 'cfg0a1b2c', { target: SAM, app: ['tiktok'], ...times }),
    section('devctl_apps', `${SAM}_a1`, { target: SAM, app: ['youtube'] }),
    section('devctl_budget', 'sams_time', { target: SAM, weekday_mins: '60' }),
  ];
  assert.deepEqual(parseBlocks(milkflint, SAM), [
    { apps: ['tiktok'], times: { start: '09:00', stop: '17:30', days: ['Sat', 'Sun'] } },
    { apps: ['youtube'], times: undefined },
  ]);
  const before = { firewall: zones, milkflint };
  const blocks = [...parseBlocks(milkflint, SAM), { apps: ['roblox'], times: undefined }];
  const after = save(before, form({ blocks, limit: { ...parseLimit(milkflint, SAM), weekend: '90' } }));
  assert.deepEqual(
    after.milkflint.filter((s) => s['.type'] !== 'person').map((s) => s['.name']),
    ['cfg0a1b2c', `${SAM}_a1`, 'sams_time', `${SAM}_a2`],
  );
  assert.equal(after.milkflint.find((s) => s['.name'] === 'sams_time')?.['weekend_mins'], '90');
});

test('a section the sheet can’t show is left alone by a save, and goes with the group', () => {
  const app = { target: SAM, app: ['tiktok'] };
  const unread: Section[] = [
    section('devctl_apps', 'half', { ...app, start_time: '21:00' }),
    section('devctl_apps', 'inverted', { ...app, start_time: '21:00', stop_time: '07:00', weekdays: ['!sat'] }),
    section('devctl_apps', 'seconds', { ...app, start_time: '21:00:30', stop_time: '07:00' }),
    section('devctl_apps', 'whole_day', { ...app, start_time: '00:00', stop_time: '00:00', weekdays: ['sat'] }),
    section('devctl_apps', 'empty', { target: SAM }),
    section('devctl_budget', 'too_long', { target: SAM, weekday_mins: '2000' }),
  ];
  assert.deepEqual(parseBlocks(unread, SAM), []);
  assert.equal(parseLimit(unread, SAM).on, false);
  const before = { firewall: zones, milkflint: unread };
  const saved = save(before, form({ blocks: [], limit: { ...NO_LIMIT } }));
  assert.deepEqual(
    saved.milkflint.filter((s) => s['.type'] !== 'person'),
    unread,
  );
  assert.deepEqual(save(saved, undefined).milkflint, []);
});

test('a group with no times of its own opens again as it was saved, ready to save', () => {
  for (const only of [
    form({ blocks: [{ apps: ['tiktok'], times: undefined }] }),
    form({ limit: limit() }),
    form({ filtering: 'security' }),
  ]) {
    const { firewall, milkflint } = save(empty, only);
    const [sam] = entries(parseFirewall(firewall), firewall, parsePeople(milkflint), () => undefined);
    const opened = initialForm(sam, 'person', false, milkflint);
    assert.equal(opened.when, 'never');
    assert.deepEqual(formErrors(sheetFormSchema(false), opened), {});
  }
  // a new one starts from set times
  assert.equal(initialForm(undefined, 'person', false, []).when, 'times');
});

test('the set and rule that take the internet are there only while a limit does', () => {
  const internet = save(empty, form({ limit: limit() }));
  assert.ok(has(internet.firewall, 'devctl_over') && has(internet.firewall, 'devctl_limit'));
  // unchanged by a save that says nothing of the limit
  assert.ok(has(save(internet, form()).firewall, 'devctl_limit'));
  for (const changed of [limit({ then: 'apps', apps: ['tiktok'] }), { ...NO_LIMIT }]) {
    const after = save(internet, form({ limit: changed }));
    assert.ok(!has(after.firewall, 'devctl_over') && !has(after.firewall, 'devctl_limit'));
  }
  assert.ok(!has(save(empty, form()).firewall, 'devctl_limit'));
});

test('a block and a limit that can’t work are refused', () => {
  assert.notEqual(blockError({ apps: [], times: undefined }), undefined);
  assert.notEqual(blockError({ apps: ['tiktok'], times: { start: '10:00', stop: '10:00', days: ['Mon'] } }), undefined);
  assert.equal(blockError({ apps: ['tiktok'], times: undefined }), undefined);
  assert.equal(limitError({ ...NO_LIMIT, weekday: 'x' }), undefined);
  assert.equal(limitError(limit()), undefined);
  assert.equal(limitError(limit({ weekday: '0', weekend: '' })), undefined);
  for (const bad of [
    limit({ weekday: '1441' }),
    limit({ weekday: '1.5' }),
    limit({ weekday: '', weekend: '' }),
    limit({ then: 'apps', apps: [] }),
    limit({ windowed: true, times: { start: '', stop: '10:00', days: ['Mon'] } }),
  ])
    assert.notEqual(limitError(bad), undefined);
});

test('the one choice too many is refused; one that has its place already is not', () => {
  const people = Array.from({ length: CHOICES_MAX }, (_, i) =>
    section('person', `devctl_p${String(i)}`, { device: [PHONE], safesearch: '1' }),
  );
  assert.equal(ownChoices(people).size, CHOICES_MAX);
  assert.notEqual(roomError(people, SAM, true), undefined);
  assert.equal(roomError(people, SAM, false), undefined);
  assert.equal(roomError(people, 'devctl_p0', true), undefined);
  assert.equal(roomError(people.slice(1), SAM, true), undefined);
  // app blocks take a place, a person's and a network's alike; a person with no device takes none
  const apps = [
    section('person', 'devctl_a', { device: [PHONE] }),
    section('person', 'devctl_none', { safesearch: '1' }),
    section('devctl_apps', 'devctl_a_a1', { target: 'devctl_a', app: ['tiktok'] }),
    section('devctl_apps', 'net_lan_a1', { target: 'net_lan', app: ['tiktok'] }),
  ];
  assert.deepEqual([...ownChoices(apps)].sort(), ['devctl_a', 'net_lan']);
});

test('Filtered Milk is needed by app blocks and SafeSearch, not by a limit on the internet', () => {
  assert.equal(needsFilter([], { ...NO_LIMIT }, false), false);
  assert.equal(needsFilter([], limit(), false), false);
  assert.equal(needsFilter([], limit({ then: 'apps' }), false), true);
  assert.equal(needsFilter([{ apps: ['tiktok'], times: undefined }], { ...NO_LIMIT }, false), true);
  assert.equal(needsFilter([], { ...NO_LIMIT }, true), true);
  assert.equal(asksForFilter([]), false);
  assert.equal(asksForFilter([section('person', SAM, { safesearch: '1' })]), true);
});

test('a network’s app blocks are saved with its choice and kept when not given', () => {
  const blocks = [{ apps: ['tiktok'], times: undefined }];
  const milkflint = applied({ milkflint: [] }, networkChanges('lan', NO_CHOICE, [], blocks))['milkflint'] ?? [];
  assert.deepEqual(parseBlocks(milkflint, 'net_lan'), blocks);
  assert.deepEqual(networkChanges('lan', NO_CHOICE, milkflint), []);
  assert.deepEqual(networkChanges('lan', NO_CHOICE, milkflint, []), [
    { op: 'delete', config: 'milkflint', section: 'net_lan_a1' },
  ]);
});

/** Monday 2026-01-05 12:00 UTC. */
const clock = { now: 1_767_614_400, offset: 0 };
const running: LimitStatus = { limit: 3600, used: 1500, left: 2100, out: false, session: 0, sessions: false, internet: true };
const spent: LimitStatus = { ...running, used: 3600, left: 0, out: true };

test('a limit says what is used and left, time added to it counted', () => {
  assert.equal(limitText(running, clock), '25m used · 35m left');
  assert.equal(limitText({ ...running, sessions: true }, clock), 'No session running · 35m left');
  assert.equal(limitText({ ...running, sessions: true, session: clock.now + 1800 }, clock), 'Session until 12:30 · 35m left');
  assert.equal(limitText(spent, clock), 'Time used up (1h 0m)');
  // an hour used of an hour, and 15 minutes more given
  assert.equal(limitPercent({ ...running, used: 3600, left: 900 }), 80);
  assert.equal(limitPercent({ ...running, limit: 0, used: 0, left: 0 }), 100);
});

test('a device whose time is up is off, except while it has extra time', () => {
  const now = (l: LimitStatus | undefined, extra = NO_OVERRIDES.extra): string => {
    const s = stateNow(PHONE, [], { ...NO_OVERRIDES, extra }, clock, l);
    return `${s.reason}${s.blocked ? ', off' : ''}`;
  };
  assert.equal(now(undefined), 'free');
  assert.equal(now(running), 'free');
  assert.equal(now(spent), 'limit, off');
  // none running: off, but not for time used up
  assert.equal(now({ ...running, sessions: true, out: true }), 'session, off');
  // apps go, the internet stays
  assert.equal(now({ ...spent, internet: false }), 'free');
  // no rule is on for the extra time to lift: it still says so, and ends
  assert.equal(now(spent, new Map([[PHONE, clock.now + 600]])), 'extra');
  assert.equal(now(spent, new Map([[PHONE, clock.now - 1]])), 'limit, off');
  // one of two devices has it: the other is off
  const two = { macs: [PHONE, 'aa:00:00:00:00:02'] };
  const st = entryState(two, [], { ...NO_OVERRIDES, extra: new Map([[PHONE, clock.now + 600]]) }, clock, spent);
  assert.deepEqual([st.partly, st.mac], [true, two.macs[1]]);
  // a rule's own time off is said first
  const bedtime = save(empty, form({ always: true }));
  const rules = deviceRules(parseFirewall(bedtime.firewall));
  assert.equal(stateNow(PHONE, rules, NO_OVERRIDES, clock, spent).reason, 'always');
});

test('each limitation is said only where it applies', () => {
  const none: NoticeFacts = {
    apps: false,
    safeSearch: false,
    counted: false,
    limited: false,
    intercept: false,
    blockDot: false,
    wed: true,
  };
  assert.deepEqual(notices(none), []);
  assert.deepEqual(notices({ ...none, apps: true }), ['mobile', 'vpn', 'intercept', 'blockDot']);
  assert.deepEqual(notices({ ...none, safeSearch: true, intercept: true, blockDot: true }), []);
  assert.deepEqual(notices({ ...none, limited: true, counted: true }), ['mobile', 'wed']);
  assert.deepEqual(notices({ ...none, limited: true, counted: true, wed: false }), ['mobile']);
  assert.deepEqual(cautions(['tiktok']), []);
  assert.equal(cautions(['facebook', 'youtube']).length, 2);
});
