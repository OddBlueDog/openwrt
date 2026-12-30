// The interface's languages: the message syntax and its formatting in each
// language's own grammar, picking a language from a browser's, the texts on
// disk (every translation valid, the generated types current), and every
// page having its menu texts.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { check, GENERATED, generatedTypes } from '../scripts/i18n.ts';
import { localeTags, readLocale } from '../scripts/locales.ts';
import { displayBand, ms } from '@/features/dashboard/model';
import { lineForm, lineFormSchema, lineSpeedFrom } from '@/features/dashboard/traffic-map/line-form';
import { describe as describeDns, type ServerPick } from '@/features/dns/upstreams';
import { impactLines } from '@/features/wifi/model';
import { airtimeAutoOption, airtimeBandOption } from '@/features/wifi/airtime';
import { muruOption } from '@/features/wifi/muru';
import { twtOption } from '@/features/wifi/twt';
import { directions, sideLabel } from '@/features/sqm/priority-classes';
import { days } from '@/features/schedules/model';
import { lanFormSchema } from '@/features/lan/model';
import { featureIds } from '@/features/ids';
import {
  addTexts,
  formatText,
  hasText,
  loadLocale,
  offeredLocales,
  textLocale,
  translatedShare,
  tx,
  PSEUDO_LOCALE,
  setActiveLocale,
} from '@/i18n/core';
import { resolveSetting } from '@/i18n/language';
import { flagIds } from '@/i18n/flag-ids';
import { carryOn, midSentence } from '@/i18n/intl';
import { intlLocale, locales, lookupChain } from '@/i18n/locales';
import { argumentsOf, formatParts, formatToString, MessageSyntaxError, parse, type Value } from '@/i18n/message-format';
import { negotiate } from '@/i18n/negotiate';

const fmt = (message: string, values: Record<string, Value> = {}, locale = 'en'): string =>
  formatToString(parse(message), values, locale);

test('plain text, arguments as given, and numbers in the language’s format', () => {
  assert.equal(fmt('Hello'), 'Hello');
  assert.equal(fmt('Port {port} on {name}', { port: 51820, name: 'wg0' }), 'Port 51820 on wg0');
  assert.equal(fmt('{n, number} devices', { n: 1234.5 }), '1,234.5 devices');
  assert.equal(fmt('{n, number} Geräte', { n: 1234.5 }, 'de'), '1.234,5 Geräte');
  assert.equal(fmt('{n, number, integer}', { n: 2.6 }), '3');
  assert.equal(fmt('{n, number, percent}', { n: 0.25 }), '25%');
  assert.equal(fmt('{n, number, percent}', { n: 0.25 }, 'fr'), '25 %');
});

test('a missing value shows as its name, never throws', () => {
  assert.equal(fmt('Hello {name}'), 'Hello {name}');
  assert.equal(fmt('{n, number} left'), '{n} left');
});

test('plurals follow each language’s CLDR rules', () => {
  const en = '{n, plural, =0 {no devices} one {# device} other {# devices}}';
  assert.equal(fmt(en, { n: 0 }), 'no devices');
  assert.equal(fmt(en, { n: 1 }), '1 device');
  assert.equal(fmt(en, { n: 1500 }), '1,500 devices');
  const ru = '{n, plural, one {# устройство} few {# устройства} many {# устройств} other {# устройства}}';
  assert.equal(fmt(ru, { n: 1 }, 'ru'), '1 устройство');
  assert.equal(fmt(ru, { n: 3 }, 'ru'), '3 устройства');
  assert.equal(fmt(ru, { n: 5 }, 'ru'), '5 устройств');
  assert.equal(fmt(ru, { n: 21 }, 'ru'), '21 устройство');
  // Welsh: zero, one, two, few, many, other
  const cy = '{n, plural, zero {# dyfais} one {# ddyfais} two {# ddyfais} few {# dyfais} many {# dyfais} other {# dyfais}}';
  assert.equal(fmt(cy, { n: 2 }, 'cy'), '2 ddyfais');
  const cyForms = [0, 1, 2, 3, 6, 7].map((n) => new Intl.PluralRules('cy').select(n));
  assert.deepEqual(cyForms, ['zero', 'one', 'two', 'few', 'many', 'other']);
  // Scottish Gaelic: one and two for 1, 11 and 2, 12
  assert.deepEqual(
    [1, 2, 3, 11, 12, 20].map((n) => new Intl.PluralRules('gd').select(n)),
    ['one', 'two', 'few', 'one', 'two', 'other'],
  );
  assert.equal(
    fmt('{n, plural, offset:1 =0 {nobody} one {you and # other} other {you and # others}}', { n: 3 }),
    'you and 2 others',
  );
  assert.equal(fmt('{n, selectordinal, one {#st} two {#nd} few {#rd} other {#th}}', { n: 22 }), '22nd');
});

test('select, nested in a plural, with # still the plural’s number', () => {
  const m =
    '{n, plural, one {# {kind, select, wifi {Wi-Fi} other {wired}} device} other {# {kind, select, wifi {Wi-Fi} other {wired}} devices}}';
  assert.equal(fmt(m, { n: 2, kind: 'wifi' }), '2 Wi-Fi devices');
  assert.equal(fmt(m, { n: 1, kind: 'cable' }), '1 wired device');
});

test('dates and times in the language’s format', () => {
  const d = new Date(Date.UTC(2026, 10, 22, 15, 30));
  assert.match(fmt('{d, date, long}', { d }), /22 November 2026|November 22, 2026/);
  assert.match(fmt('{d, date, long}', { d }, 'de'), /22\. November 2026/);
});

test('tags: content as plain text, or drawn by the caller', () => {
  const m = 'Run <code>apk add {pack}</code> on the router';
  assert.equal(fmt(m, { pack: 'luci-i18n-base-de' }), 'Run apk add luci-i18n-base-de on the router');
  const parts = formatParts(parse(m), { pack: 'x' }, 'en', {
    text: (s) => s,
    value: (v) => (typeof v === 'string' ? v : ''),
    tag: (name, children) => `[${name}:${children.join('')}]`,
  });
  assert.equal(parts.join(''), 'Run [code:apk add x] on the router');
  // a lone < is text, not a tag
  assert.equal(fmt('a < b and c <d'), 'a < b and c <d');
});

test("apostrophes: ’ and a lone ' are text; '' is one; '{' quotes a brace", () => {
  assert.equal(fmt('The router’s name'), 'The router’s name');
  assert.equal(fmt("The router's name"), "The router's name");
  assert.equal(fmt("It''s {x}", { x: 'on' }), "It's on");
  assert.equal(fmt("Type '{name}' literally"), 'Type {name} literally');
  assert.equal(fmt("'<b>' isn't a tag"), "<b> isn't a tag");
});

test('syntax errors say where', () => {
  for (const bad of ['{', '{n, plural, one {x}}', '{n, frobnicate}', '<b>open', 'a } b', '{n, select, a {x} a {y} other {z}}']) {
    assert.throws(() => parse(bad), MessageSyntaxError, bad);
  }
});

test('arguments and what they’re used as', () => {
  const args = argumentsOf(
    parse('{name} has {n, plural, one {# device} other {# devices}} <b>{kind, select, a {A} other {B}}</b>'),
  );
  assert.deepEqual(Object.fromEntries(args), { name: 'text', n: 'number', b: 'tag', kind: 'select' });
});

test('a browser’s languages pick one of ours, as BCP 47 matching does', () => {
  const ours = locales.map((l) => l.tag);
  assert.equal(negotiate(['de-AT', 'en'], ours), 'de');
  assert.equal(negotiate(['en-US'], ours), 'en');
  assert.equal(negotiate(['pt-PT'], ours), 'pt-BR');
  assert.equal(negotiate(['zh-CN'], ours), 'zh-Hans');
  assert.equal(negotiate(['zh-SG'], ours), 'zh-Hans');
  assert.equal(negotiate(['zh-TW'], ours), 'zh-Hant');
  assert.equal(negotiate(['zh-HK'], ours), 'zh-Hant');
  assert.equal(negotiate(['zh-Hant'], ours), 'zh-Hant');
  assert.equal(negotiate(['zh-Hans-TW'], ours), 'zh-Hans');
  assert.equal(negotiate(['it-CH'], ours), 'it');
  assert.equal(negotiate(['ru-RU'], ours), 'ru');
  assert.equal(negotiate(['cy-GB', 'en-GB'], ours), 'cy');
  assert.equal(negotiate(['gd'], ours), 'gd');
  assert.equal(negotiate(['nb-NO', 'sv', 'fr-CA'], ours), 'fr');
  assert.equal(negotiate(['xx-invalid-tag-', 'nl'], ours), 'en');
  assert.equal(negotiate([], ours), 'en');
  // with two of a language, region decides
  assert.equal(negotiate(['pt-PT'], ['en', 'pt-BR', 'pt-PT']), 'pt-PT');
  assert.equal(negotiate(['pt-AO'], ['en', 'pt-BR', 'pt-PT']), 'pt-BR');
});

test('a missing text is looked for in the fallbacks, then English', () => {
  assert.deepEqual(lookupChain('de'), ['de', 'en']);
  assert.deepEqual(lookupChain('en'), ['en']);
});

test('a language without a text, or with a broken one, shows the English', () => {
  // Esperanto: a language the interface doesn't have, made up here
  addTexts('eo', { common: { save: 'Konservi', cancel: 'Nuligi {' } });
  setActiveLocale('eo');
  try {
    assert.equal(formatText('common', 'save'), 'Konservi');
    assert.equal(formatText('common', 'cancel'), 'Cancel', 'one that doesn’t parse');
    assert.equal(formatText('common', 'close'), 'Close', 'one it hasn’t got');
    assert.equal(formatText('login', 'title'), 'Sign in', 'a namespace it hasn’t got');
    assert.equal(formatText('common', 'no.such.key'), 'no.such.key', 'a key nobody has shows itself');
  } finally {
    setActiveLocale('en');
  }
});

test('the pseudo-language marks every text that comes from src/locales', () => {
  const shown = formatText('common', 'save', {}, PSEUDO_LOCALE);
  assert.match(shown, /^⟦Šåvé~*⟧$/);
  assert.match(formatText('shell', 'search.none', { query: 'qos' }, PSEUDO_LOCALE), /qos/, 'values as given');
});

test('a setting comes to a language; English writes dates and lists the British way', () => {
  assert.equal(resolveSetting('de'), 'de');
  assert.equal(resolveSetting('pt-BR'), 'pt-BR');
  assert.equal(resolveSetting('xx'), 'en');
  assert.equal(intlLocale('en'), 'en-GB');
  assert.equal(intlLocale('de'), 'de');
});

test('only languages with 99% of the English texts are offered, and Automatic picks from those', () => {
  const offered = offeredLocales.map((l) => l.tag);
  assert.ok(offered.includes('en'));
  for (const l of locales) assert.equal(offered.includes(l.tag), translatedShare(l.tag) >= 0.99, l.tag);
  // one that isn't offered, whichever it is by now: neither a saved choice nor a browser's wish shows it
  for (const l of locales.filter((x) => !offered.includes(x.tag))) {
    assert.equal(resolveSetting(l.tag), 'en');
    assert.equal(negotiate([l.tag, 'de'], offered), offered.includes('de') ? 'de' : 'en');
  }
});

test('every language: a valid tag, its own name, a flag drawn, and a folder of texts', () => {
  const tags = new Set<string>();
  for (const l of locales) {
    assert.equal(Intl.getCanonicalLocales(l.tag)[0], l.tag, `${l.tag} is a canonical BCP 47 tag`);
    assert.ok(!tags.has(l.tag), `${l.tag} once`);
    tags.add(l.tag);
    assert.ok(l.name.length > 0 && l.english.length > 0);
    assert.ok((flagIds as readonly string[]).includes(l.flag), `${l.tag}'s flag ${l.flag} is drawn in flags.tsx`);
    for (const code of l.luci) assert.match(code, /^[a-z]{2,3}(_[a-z0-9]{2,4})?$/, `${l.tag}: LuCI code ${code}`);
  }
  assert.deepEqual(new Set(localeTags()), tags, 'src/locales has a folder for each language, and only those');
});

test('the texts on disk: every translation valid and complete in its grammar', () => {
  assert.deepEqual(check(), []);
});

test('the generated types are current (run pnpm i18n after changing src/locales/en)', () => {
  assert.equal(readFileSync(GENERATED, 'utf8'), generatedTypes());
});

test('every page has its title and description in English', () => {
  for (const id of featureIds) {
    assert.ok(hasText('menu', `page.${id}.title`), `${id}: menu.json page.${id}.title`);
    assert.ok(hasText('menu', `page.${id}.description`), `${id}: menu.json page.${id}.description`);
  }
});

const complete = ['es', 'fr', 'zh-Hans', 'zh-Hant', 'de', 'pt-BR', 'ru', 'it'];

test('complete translations have every English message and no empty strings', () => {
  const english = readLocale('en');
  for (const tag of complete) {
    const translated = readLocale(tag);
    assert.deepEqual(Object.keys(translated), Object.keys(english), tag);
    for (const [ns, entries] of Object.entries(english)) {
      const target = translated[ns] ?? {};
      assert.deepEqual(Object.keys(target).sort(), Object.keys(entries).sort(), `${tag}/${ns}`);
      for (const [key, value] of Object.entries(target)) assert.notEqual(value.trim(), '', `${tag}/${ns}: ${key}`);
    }
  }
});

test('DDNS placeholders and WireGuard configuration fields keep their literal spelling', () => {
  const english = readLocale('en');
  for (const tag of localeTags()) {
    const translated = readLocale(tag);
    for (const ns of ['api', 'ddns', 'vpn-client']) {
      for (const [key, text] of Object.entries(translated[ns] ?? {})) {
        const source = english[ns]?.[key] ?? '';
        const tokens: string[] =
          source.match(/\[\w+\]|\b(?:PrivateKey|PublicKey|AllowedIPs|PresharedKey|PersistentKeepalive)\b/g) ?? [];
        if (source.includes('[Peer] Endpoint')) tokens.push('Endpoint');
        if (source.includes('[Interface] Address')) tokens.push('Address');
        for (const token of tokens) assert.ok(text.includes(token), `${tag}/${ns} ${key} must preserve ${token}`);
      }
    }
  }
});

test('package key headers, configuration paths and DNS service names remain usable in translations', () => {
  const english = readLocale('en');
  const literals = [
    '-----BEGIN PUBLIC KEY-----',
    '/etc/banip/banip.custom.feeds',
    'use-application-dns.net',
    'mask.icloud.com',
    'mask-h2.icloud.com',
    'dedyn.io',
    'sysupgrade.bin',
  ];
  for (const tag of localeTags()) {
    for (const [ns, entries] of Object.entries(readLocale(tag))) {
      for (const [key, text] of Object.entries(entries)) {
        const source = english[ns]?.[key] ?? '';
        for (const literal of literals) {
          if (source.includes(literal)) assert.ok(text.includes(literal), `${tag}/${ns} ${key} must preserve ${literal}`);
        }
      }
    }
  }
});

test('DNS summaries keep fallback order and use the selected language for transport and ordering', async () => {
  const picks = ['192.0.2.1', '192.0.2.2', '192.0.2.3'].map((custom): ServerPick => ({ provider: 'custom', server: '', custom }));
  try {
    for (const tag of complete) {
      await loadLocale(tag);
      setActiveLocale(tag);
      const summary = describeDns('static', picks, 'fallback', 'doh');
      assert.match(summary, /192\.0\.2\.1.*192\.0\.2\.2.*192\.0\.2\.3/, tag);
      assert.ok(summary.includes(tx('dns', 'upstreams.unencrypted')), tag);
      assert.doesNotMatch(summary, /\b(?:unencrypted|then)\b/, tag);
    }
  } finally {
    setActiveLocale('en');
  }
});

test('rule counters, package downloads and radar waits use local word order and number agreement', async () => {
  try {
    await loadLocale('ru');
    setActiveLocale('ru');
    const matches = (count: number): string => tx('firewall', 'rulesTable.matches', { count, total: String(count) });
    assert.equal(matches(11), '11 срабатываний');
    assert.equal(matches(21), '21 срабатывание');
    assert.equal(matches(22), '22 срабатывания');
    await loadLocale('de');
    setActiveLocale('de');
    assert.equal(tx('upgrade', 'imageSteps.downloadPackages', { packages: '3 Pakete' }), '3 Pakete herunterladen');
    assert.match(tx('wifi', 'radar.blockedUntil', { channels: 'Kanal 52', minutes: 1 }), /1 Minute /);
    assert.match(tx('wifi', 'radar.blockedUntil', { channels: 'Kanal 52', minutes: 2 }), /2 Minuten /);
  } finally {
    setActiveLocale('en');
  }
});

test('line speed accepts the decimal separator shown in the selected language and validates in that language', async () => {
  try {
    for (const tag of complete) {
      await loadLocale(tag);
      setActiveLocale(tag);
      const speed = { down: 1234567, up: 67500 };
      const fields = lineForm(speed);
      assert.equal(fields.up, tag.startsWith('zh-') ? '67.5' : '67,5', tag);
      assert.deepEqual(lineSpeedFrom(lineFormSchema.parse(fields)), speed, tag);
      assert.deepEqual(lineSpeedFrom({ down: '1234.567', up: '67.5' }), speed);
      const bad = lineFormSchema.safeParse({ ...fields, up: '67,5.2' });
      assert.ok(!bad.success);
      assert.equal(bad.error.issues[0]?.message, tx('dashboard', 'lineForm.typeASpeedInMbitSSuch'), tag);
    }
  } finally {
    setActiveLocale('en');
  }
});

test('Home units, device counts and Wi-Fi warnings use the selected language throughout', async () => {
  try {
    for (const [tag, two, five, password, band, latency] of [
      ['ru', '2 устройства', '5 устройств', 'пароль', '2,4 ГГц', '9,5 мс'],
      ['it', '2 dispositivi', '5 dispositivi', 'password', '2,4 GHz', '9,5 ms'],
      ['zh-Hant', '2 台裝置', '5 台裝置', '密碼', '2.4 GHz', '9.5 ms'],
    ] as const) {
      await loadLocale(tag);
      setActiveLocale(tag);
      assert.equal(displayBand('2.4 GHz'), band);
      assert.equal(displayBand('radio0'), 'radio0');
      assert.equal(ms(9.5), latency);
      assert.equal(tx('dashboard', 'guest.devices', { count: 2 }), two);
      assert.equal(tx('dashboard', 'guest.devices', { count: 5 }), five);
      const warning = impactLines([{ kind: 'rejoin', band: '5g', changed: ['password'], radarS: 60 }]).join(' ');
      assert.ok(warning.includes(password), warning);
      assert.doesNotMatch(warning, /\b(?:stays?|their|turns?|name)\b/);
    }
  } finally {
    setActiveLocale('en');
  }
});

test('changing the language updates labels and validation without changing queue identifiers', async () => {
  const day = days[0];
  const dayName = day.name;
  const validation = (): string | undefined =>
    lanFormSchema.safeParse({ ipaddr: 'invalid' }).error?.issues.find((i) => i.path[0] === 'ipaddr')?.message;
  const english = validation();
  assert.notEqual(english, undefined);
  try {
    for (const tag of complete) {
      await loadLocale(tag);
      setActiveLocale(tag);
      assert.equal(textLocale('clients', 'header.title'), tag);
      assert.notEqual(day.name, dayName, tag);
      assert.deepEqual(directions, ['Download', 'Upload']);
      assert.equal(sideLabel('Download'), tx('sqm', 'direction.download'));
      assert.equal(sideLabel('Upload'), tx('sqm', 'direction.upload'));
      assert.notEqual(validation(), undefined);
      assert.notEqual(validation(), english, tag);
    }
  } finally {
    setActiveLocale('en');
  }
  assert.equal(day.name, dayName);
  assert.equal(validation(), english);
});

test('Wi-Fi save keys are configuration identifiers in every language, even with pseudo-localization', () => {
  try {
    for (const tag of [...complete, PSEUDO_LOCALE]) {
      setActiveLocale(tag);
      assert.equal(airtimeAutoOption('5g'), 'airtime_5g_auto');
      assert.equal(airtimeBandOption('5g', 'pace'), 'airtime_5g_pace');
      assert.equal(muruOption('5g', 'mimo_dl'), 'muru_5g_mimo_dl');
      assert.equal(twtOption('5g', 'flows'), 'twt_5g_flows');
    }
  } finally {
    setActiveLocale('en');
  }
});

test('the English DNS filter descriptions track the router’s built-in lists', () => {
  const path = new URL('../../../package/milkflint/milkflint-ui/files/features/dnsfilter/lists.json', import.meta.url);
  const catalog = JSON.parse(readFileSync(path, 'utf8')) as { lists: { id: string; description: string }[] };
  for (const list of catalog.lists) {
    assert.equal(formatText('dnsfilter', `catalog.${list.id}`, {}, 'en'), list.description, list.id);
  }
});

test('a label inside a sentence is in lower case, but German keeps its nouns’ capitals', async () => {
  await Promise.all([loadLocale('de'), loadLocale('fr')]);
  try {
    assert.equal(midSentence('Task 1'), 'task 1');
    setActiveLocale('fr');
    assert.equal(midSentence('Écoute'), 'écoute');
    setActiveLocale('de');
    assert.equal(midSentence('Aufgabe 1'), 'Aufgabe 1');
  } finally {
    setActiveLocale('en');
  }
});

test('a text after a link has a space before it, unless it starts with punctuation', () => {
  assert.equal(carryOn('page.'), ' page.');
  assert.equal(carryOn('.'), '.');
  assert.equal(carryOn(', um ihn auszuführen.'), ', um ihn auszuführen.');
  assert.equal(carryOn('，使其在后台运行。'), '，使其在后台运行。');
});
