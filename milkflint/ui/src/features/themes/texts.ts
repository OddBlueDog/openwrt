// The Themes page's names for things src/theme keeps as plain data (it's
// read by the build too, so it has no texts of its own): the built-in
// themes' names and descriptions, and the colour roles the editor lists.
// All in themes.json.
import { formatText, hasText } from '@/i18n/core';
import type { ColorToken, Theme } from '@/theme/contract';
import { formatLocale } from '@/i18n/intl';

const text = (key: string): string => formatText('themes', key);

/** A theme's name: a built-in one's in the language shown, a custom one's as its maker wrote it. */
export function themeName(theme: Theme): string {
  const key = `builtin.${theme.id}.name`;
  return hasText('themes', key) ? text(key) : theme.name;
}

export function themeDescription(theme: Theme): string | undefined {
  const key = `builtin.${theme.id}.description`;
  return hasText('themes', key) ? text(key) : theme.description;
}

/** A colour role's name ("Panels", "Text on the accent"). */
export function tokenLabel(token: ColorToken): string {
  return text(`token.${token}`);
}

/**
 * A role's name inside a sentence ("Text on panels"): lower case where the
 * language writes common nouns that way, as it is in German.
 */
export function tokenLabelInSentence(token: ColorToken): string {
  const locale = formatLocale();
  return new Intl.Locale(locale).language === 'de' ? tokenLabel(token) : tokenLabel(token).toLocaleLowerCase(locale);
}

/** A main-tab colour's name and what it colours. */
export function mainLabel(token: ColorToken): string {
  return text(`main.${token}.label`);
}

export function mainHint(token: ColorToken): string {
  return text(`main.${token}.hint`);
}

/** A group of the editor's full list. */
export function tokenGroupTitle(id: string): string {
  return text(`tokenGroup.${id}`);
}
