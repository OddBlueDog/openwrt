// The interface's language: the router's one setting, like the theme. Every
// device shows the language picked on the Language page, or, on "Automatic"
// (the default), each device its own browser's language when the interface
// has it. LuCI is set to match where it has the same language
// (lib/api/language.ts).
//
// This browser keeps a copy of the setting and of the language it came to,
// so the sign-in page and the first paint (index.html sets <html lang>) are
// in the right language before the router has answered.
import { useSyncExternalStore } from 'react';
import { getLanguage, type LuciLanguages, saveLanguage } from '@/lib/api/language';
import { activeLocale, loadLocale, offeredLocales, PSEUDO_LOCALE, setActiveLocale } from './core';
import { intlLocale, type LanguageSetting, type LocaleInfo, localeInfo, type LocaleTag, SOURCE_LOCALE } from './locales';
import { negotiate } from './negotiate';

// the keys index.html reads too
const SETTING_KEY = 'milkflint.language';
const LOCALE_KEY = 'milkflint.locale';

function load(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}
function keep(key: string, value: string | null): void {
  try {
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch {
    // not kept, but still used for this page
  }
}

const tags = offeredLocales.map((l) => l.tag);

/**
 * A setting as it's used here: a language that isn't offered counts as
 * Automatic. The router keeps what it was set to, so the language is back
 * once it's offered again.
 */
function validSetting(v: string | null): LanguageSetting {
  return v !== null && tags.includes(v) ? v : 'auto';
}

/** The browser's languages, most wanted first. */
function browserLanguages(): readonly string[] {
  if (typeof navigator === 'undefined') return [];
  return navigator.languages.length > 0 ? navigator.languages : [navigator.language];
}

/**
 * Development only: localStorage 'milkflint.pseudo' = '1' shows the
 * pseudo-language (core.ts), whatever the setting.
 */
// import.meta.env is Vite's: node's tests run without it
const env = import.meta.env as ImportMetaEnv | undefined;
const pseudo = (env?.DEV ?? false) && load('milkflint.pseudo') === '1';

/** The language a setting comes to on this device. */
export function resolveSetting(setting: LanguageSetting): LocaleTag {
  if (pseudo) return PSEUDO_LOCALE;
  return setting === 'auto' ? negotiate(browserLanguages(), tags) : (tags.find((tag) => tag === setting) ?? SOURCE_LOCALE);
}

let setting: LanguageSetting = validSetting(load(SETTING_KEY));
let saves = 0;
let luci: LuciLanguages | undefined;
let snapshot: LanguageState | undefined;
const listeners = new Set<() => void>();

export interface LanguageState {
  /** The router's setting. */
  setting: LanguageSetting;
  /** The language shown. */
  locale: LocaleInfo;
  /** LuCI's language and packs, once the router has said. */
  luci: LuciLanguages | undefined;
}

function info(tag: LocaleTag): LocaleInfo {
  const found = localeInfo(tag === PSEUDO_LOCALE ? SOURCE_LOCALE : tag) ?? localeInfo(SOURCE_LOCALE);
  if (found === undefined) throw new Error('the source language is missing from src/i18n/locales.ts');
  return found;
}

function notify(): void {
  snapshot = undefined;
  for (const l of listeners) l();
}

/** Shows `tag` (once its texts are in): <html lang> and dir, this browser's copy, and a redraw. */
async function show(tag: LocaleTag): Promise<void> {
  try {
    await loadLocale(tag);
  } catch {
    // the chunk couldn't be fetched (the router went away): stay as it is
    return;
  }
  // A later choice or browser language change may have won while fetching.
  if (tag !== resolveSetting(setting)) return;
  const changed = tag !== activeLocale();
  setActiveLocale(tag);
  keep(LOCALE_KEY, tag === SOURCE_LOCALE ? null : tag);
  if (typeof document !== 'undefined') {
    document.documentElement.lang = intlLocale(tag);
    document.documentElement.dir = info(tag).dir;
  }
  if (changed) notify();
}

/** Before the first paint (main.tsx waits for it): this browser's copy of the setting, its texts loaded. */
export async function startLanguage(): Promise<void> {
  await show(resolveSetting(setting));
  if (typeof window !== 'undefined') {
    // the device's languages changed: "Automatic" follows
    window.addEventListener('languagechange', () => {
      if (setting === 'auto') void show(resolveSetting('auto'));
    });
  }
}

function adopt(next: LanguageSetting, nextLuci: LuciLanguages | undefined): Promise<void> {
  setting = validSetting(next);
  luci = nextLuci;
  keep(SETTING_KEY, setting === 'auto' ? null : setting);
  notify();
  return show(resolveSetting(setting));
}

/** What the router keeps, read once signed in; an older router without it keeps this browser's copy. */
export async function syncLanguage(): Promise<void> {
  const before = saves;
  try {
    const r = await getLanguage();
    if (saves === before) await adopt(r.language, r.luci);
  } catch {
    // not there (an older router), or not signed in yet
  }
}

/**
 * The language every device shows: its texts loaded first, then saved on the
 * router (LuCI set to match), then shown. Saved before it's shown, as the
 * page is drawn afresh in the new language: a failure is thrown to a page
 * that's still there to say so.
 */
export async function setLanguage(next: LanguageSetting): Promise<void> {
  await loadLocale(resolveSetting(next));
  const codes = next === 'auto' ? [] : (localeInfo(next)?.luci ?? []);
  const lang = await saveLanguage(next, codes);
  saves++;
  await adopt(next, luci === undefined ? undefined : { ...luci, lang });
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function current(): LanguageState {
  snapshot ??= { setting, locale: info(activeLocale()), luci };
  return snapshot;
}

export function useLanguage(): LanguageState {
  return useSyncExternalStore(subscribe, current, current);
}
