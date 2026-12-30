// The browser's Intl formatters for the language shown, made once per
// language and options. Use these (or lib/format) for every number, date,
// time, list and sort a person reads: never a fixed 'en-GB', and never the
// browser's own language (undefined), which may not be the one shown.
import { activeLocale } from './core';
import { intlLocale } from './locales';

/**
 * The locale to hand Intl (or toLocaleString) for the language shown: 'en-GB'
 * for the interface's English, the language's tag otherwise.
 */
export function formatLocale(): string {
  return intlLocale(activeLocale());
}

const cache = new Map<string, unknown>();

function cached<T>(kind: string, options: object | undefined, make: (locale: string) => T): T {
  const locale = formatLocale();
  const key = `${kind}|${locale}|${JSON.stringify(options ?? {})}`;
  let f = cache.get(key) as T | undefined;
  if (f === undefined) {
    f = make(locale);
    cache.set(key, f);
  }
  return f;
}

export function numberFormat(options?: Intl.NumberFormatOptions): Intl.NumberFormat {
  return cached('n', options, (l) => new Intl.NumberFormat(l, options));
}

/** Dates and times: pass timeZone 'UTC' for the router's clock shown as it reads. */
export function dateTimeFormat(options?: Intl.DateTimeFormatOptions): Intl.DateTimeFormat {
  return cached('d', options, (l) => new Intl.DateTimeFormat(l, options));
}

/** "a, b and c" in the language shown. */
export function listFormat(options?: Intl.ListFormatOptions): Intl.ListFormat {
  return cached('l', options, (l) => new Intl.ListFormat(l, options));
}

/** Sorting names the way the language shown sorts them. */
export function collator(options?: Intl.CollatorOptions): Intl.Collator {
  return cached('c', options, (l) => new Intl.Collator(l, options));
}

export function relativeTimeFormat(options?: Intl.RelativeTimeFormatOptions): Intl.RelativeTimeFormat {
  return cached('r', options, (l) => new Intl.RelativeTimeFormat(l, options));
}

/** Languages that write sentences one after another with no space between (their full stop is 。). */
const NO_SPACE = new Set(['zh', 'ja']);

/**
 * Whole sentences shown one after another, each already a full text: joined
 * with a space, or with none in Chinese and Japanese. Never for pieces of
 * one sentence: that's one text with placeholders.
 */
export function joinSentences(sentences: readonly string[]): string {
  const language = new Intl.Locale(formatLocale()).language;
  return sentences.filter((s) => s !== '').join(NO_SPACE.has(language) ? '' : ' ');
}

export type DurationParts = Partial<Record<'days' | 'hours' | 'minutes' | 'seconds', number>>;

interface DurationFormat {
  format: (d: DurationParts) => string;
}
type DurationFormatConstructor = new (locale: string, options: object) => DurationFormat;

/**
 * A duration, narrowly ("1d 0h 5m" in English, "1 T, 0 Std. und 5 Min." in
 * German): each part given is shown, a 0 too. Intl.DurationFormat where the
 * browser has it (all since 2025); the English way where it hasn't.
 */
export function formatDurationParts(parts: DurationParts): string {
  const DF = (Intl as { DurationFormat?: DurationFormatConstructor }).DurationFormat;
  const keys = Object.keys(parts) as (keyof DurationParts)[];
  if (DF !== undefined) {
    const options = { style: 'narrow', ...Object.fromEntries(keys.map((k) => [`${k}Display`, 'always'])) };
    return cached('t', options, (l) => new DF(l, options)).format(parts);
  }
  const short = { days: 'd', hours: 'h', minutes: 'm', seconds: 's' } as const;
  return keys.map((k) => `${String(parts[k] ?? 0)}${short[k]}`).join(' ');
}

/**
 * A label used inside a sentence, in lower case: "Task 1" in "Delete task 1".
 * German keeps it as it is, since its nouns always start with a capital.
 */
export function midSentence(label: string): string {
  return activeLocale() === 'de' ? label : label.toLocaleLowerCase(formatLocale());
}

/**
 * The text that carries on after a link or a code word, with the space before
 * it, or none where the translation goes on with a comma or full stop.
 */
export function carryOn(text: string): string {
  return /^[.,;:!?)。，；：！？）]/.test(text) ? text : ` ${text}`;
}
