// The interface's languages: README.md in this folder says how texts are
// written, used and translated, and how to add a language.
export {
  activeLocale,
  hasText,
  isMessage,
  LocalizedError,
  type Key,
  type Message,
  msg,
  type Namespace,
  offeredLocales,
  searchWords,
  show,
  type Translate,
  translatedShare,
  translator,
  tx,
} from './core';
export { Flag } from './flags';
export { formatLocale } from './intl';
export type { FlagId } from './flag-ids';
export { type LanguageState, resolveSetting, setLanguage, startLanguage, syncLanguage, useLanguage } from './language';
export { type LanguageSetting, type LocaleInfo, localeInfo, type LocaleTag, SOURCE_LOCALE } from './locales';
export { type Chunks, I18nRoot, T } from './react';
export { useT } from './use-t';
