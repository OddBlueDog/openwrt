// The interface's languages. To add one: an entry here, a folder of its texts
// at src/locales/<tag>/ (copy src/locales/en/ and translate the values), and
// its flag in ./flags.tsx if it needs a new one. Anything a language's folder
// doesn't have yet shows in English (or in its `fallback` first).
// README.md in this folder has the whole recipe.

import type { FlagId } from './flag-ids.ts';

export interface LocaleInfo {
  /** Its BCP 47 tag: the folder name under src/locales, <html lang>, and what Intl formats with. */
  tag: string;
  /** Its name in itself, as the picker lists it. */
  name: string;
  /** Its name in English (for this file's readers, and where the browser can't name it). */
  english: string;
  flag: FlagId;
  dir: 'ltr' | 'rtl';
  /**
   * The locale numbers, dates and lists are written in, where the tag alone
   * would pick another: the interface's English is British, but Intl reads
   * 'en' as American ("May 3", "A, B, and C").
   */
  intl?: string;
  /**
   * LuCI's names for the same language, as its language packs add them to
   * /etc/config/luci's `languages` section: the pack luci-i18n-base-<name>
   * adds <name> with - written as _ (pt-br as pt_br, zh-cn as zh_cn, as
   * luci.mk's LUCI_LC_ALIAS has them). The first one installed is the one
   * LuCI is set to. Empty: LuCI has none, so it stays on its own choice (auto).
   */
  luci: readonly string[];
  /** Where a missing text comes from before English: a close language's tags, in order. */
  fallback?: readonly string[];
}

/** The source language: every text is written in it first, and it fills every gap. */
export const SOURCE_LOCALE = 'en';

export const locales: readonly LocaleInfo[] = [
  // British English, as the interface is written
  { tag: 'en', name: 'English', english: 'English', flag: 'gb', dir: 'ltr', intl: 'en-GB', luci: ['en'] },
  { tag: 'es', name: 'Español', english: 'Spanish', flag: 'es', dir: 'ltr', luci: ['es'] },
  { tag: 'tr', name: 'Türkçe', english: 'Turkish', flag: 'tr', dir: 'ltr', luci: ['tr'] },
  { tag: 'fr', name: 'Français', english: 'French', flag: 'fr', dir: 'ltr', luci: ['fr'] },
  { tag: 'de', name: 'Deutsch', english: 'German', flag: 'de', dir: 'ltr', luci: ['de'] },
  {
    tag: 'zh-Hans',
    name: '简体中文',
    english: 'Chinese (Simplified)',
    flag: 'cn',
    dir: 'ltr',
    luci: ['zh_cn'],
  },
  {
    tag: 'zh-Hant',
    name: '繁體中文',
    english: 'Chinese (Traditional)',
    flag: 'tw',
    dir: 'ltr',
    luci: ['zh_tw'],
  },
  { tag: 'ja', name: '日本語', english: 'Japanese', flag: 'jp', dir: 'ltr', luci: ['ja'] },
  { tag: 'it', name: 'Italiano', english: 'Italian', flag: 'it', dir: 'ltr', luci: ['it'] },
  { tag: 'ko', name: '한국어', english: 'Korean', flag: 'kr', dir: 'ltr', luci: ['ko'] },
  { tag: 'ru', name: 'Русский', english: 'Russian', flag: 'ru', dir: 'ltr', luci: ['ru'] },
  // Brazil's Portuguese; a Portugal variant would be pt-PT with fallback ['pt-BR']
  {
    tag: 'pt-BR',
    name: 'Português (Brasil)',
    english: 'Portuguese (Brazil)',
    flag: 'br',
    dir: 'ltr',
    luci: ['pt_br'],
  },
  { tag: 'cy', name: 'Cymraeg', english: 'Welsh', flag: 'wales', dir: 'ltr', luci: [] },
  { tag: 'gd', name: 'Gàidhlig', english: 'Scottish Gaelic', flag: 'scotland', dir: 'ltr', luci: [] },
];

/**
 * How much of English a language needs before it's offered (./core.ts's
 * offeredLocales): one with less stays here, and its texts in src/locales,
 * until its translation catches up.
 */
export const OFFERED_SHARE = 0.99;

export type LocaleTag = string;

/** The setting: a language's tag, or 'auto' for each device's browser language. */
export type LanguageSetting = string;

export function localeInfo(tag: LocaleTag): LocaleInfo | undefined {
  return locales.find((l) => l.tag === tag);
}

/** The locale Intl writes a language's numbers, dates and lists in. */
export function intlLocale(tag: LocaleTag): string {
  return localeInfo(tag)?.intl ?? tag;
}

/** The languages a missing text is looked for in, in order: the language, its fallbacks, English. */
export function lookupChain(tag: LocaleTag): readonly LocaleTag[] {
  const chain: LocaleTag[] = [];
  const add = (t: LocaleTag): void => {
    if (!chain.includes(t)) chain.push(t);
  };
  add(tag);
  for (const f of localeInfo(tag)?.fallback ?? []) add(f);
  add(SOURCE_LOCALE);
  return chain;
}
