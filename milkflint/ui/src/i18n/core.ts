// The texts in memory and the language they're shown in. A text is looked for
// in the active language, then its fallbacks, then English (lookupChain), so
// a language that hasn't translated something yet shows the English instead.
// A translation that doesn't parse is skipped the same way (the checks in
// scripts/i18n.ts keep any from being shipped).
//
// Typed by the generated src/i18n/messages.generated.ts: a key that isn't in
// English, or a missing or wrong value, doesn't compile.
import { coverage, english, loaders } from 'virtual:milkflint-locales';
import { intlLocale, type LocaleInfo, locales, type LocaleTag, lookupChain, OFFERED_SHARE, SOURCE_LOCALE } from './locales';
import { type FormatParts, formatParts, formatToString, type Node, parse, type Value } from './message-format';
import type { Messages } from './messages.generated';

type Catalog = Readonly<Record<string, Readonly<Record<string, string>>>>;

export type Namespace = Extract<keyof Messages, string>;
export type Key<N extends Namespace> = Extract<keyof Messages[N], string>;

/** A tag's renderer in rich text: what to draw around its content. */
export type TagRenderer<T = unknown> = (children: T[]) => T;

type ValueOf<Kind> = Kind extends 'number'
  ? number
  : Kind extends 'date'
    ? Date | number
    : Kind extends 'select'
      ? string
      : Kind extends 'tag'
        ? TagRenderer
        : string | number;

type Kinds<N extends Namespace, K extends Key<N>> = Messages[N][K];

/** The values a text takes as plain text: its arguments; a tag shows its content. */
export type TextValues<N extends Namespace, K extends Key<N>> = {
  [P in keyof Kinds<N, K> as Kinds<N, K>[P] extends 'tag' ? never : P]: ValueOf<Kinds<N, K>[P]>;
};

/** No second argument for a text without values; the values otherwise. */
export type ValuesArg<V> = keyof V extends never ? [] : [values: V];

const catalogs = new Map<LocaleTag, Catalog>([[SOURCE_LOCALE, english]]);

const loading = new Map<LocaleTag, Promise<void>>();

function loadOne(tag: LocaleTag): Promise<void> {
  if (catalogs.has(tag)) return Promise.resolve();
  const loader = loaders[tag];
  if (loader === undefined) return Promise.resolve();
  let p = loading.get(tag);
  if (p === undefined) {
    p = loader().then(
      (m) => {
        catalogs.set(tag, m.default);
      },
      (e: unknown) => {
        // tried again next time it's asked for
        loading.delete(tag);
        throw e;
      },
    );
    loading.set(tag, p);
  }
  return p;
}

/** Loads a language's texts and its fallbacks'. Rejects if a chunk can't be fetched. */
export async function loadLocale(tag: LocaleTag): Promise<void> {
  await Promise.all(lookupChain(tag).map(loadOne));
}

/** How much of English a language has, 0 to 1, as built. */
export function translatedShare(tag: LocaleTag): number {
  return coverage[tag] ?? 0;
}

/** The languages to choose from, and that Automatic picks from: those with nearly all of English (OFFERED_SHARE). */
export const offeredLocales: readonly LocaleInfo[] = locales.filter((l) => translatedShare(l.tag) >= OFFERED_SHARE);

export function isLoaded(tag: LocaleTag): boolean {
  return lookupChain(tag).every((t) => catalogs.has(t) || loaders[t] === undefined);
}

let active: LocaleTag = SOURCE_LOCALE;

/** The language texts are shown in, and Intl formats numbers and dates for. */
export function activeLocale(): LocaleTag {
  return active;
}

/** Only for ./language.ts, which keeps the setting and tells the page. */
export function setActiveLocale(tag: LocaleTag): void {
  active = tag;
}

const parsed = new Map<string, readonly Node[] | null>();

/** Adds a language's texts, as its loader does; the tests use it for a made-up language. */
export function addTexts(tag: LocaleTag, catalog: Catalog): void {
  catalogs.set(tag, catalog);
  for (const id of parsed.keys()) if (id.startsWith(`${tag}\u0000`)) parsed.delete(id);
}

function compiled(tag: LocaleTag, ns: string, key: string): readonly Node[] | undefined {
  const text = catalogs.get(tag)?.[ns]?.[key];
  if (text === undefined) return undefined;
  const id = `${tag}\u0000${ns}\u0000${key}`;
  let nodes = parsed.get(id);
  if (nodes === undefined) {
    try {
      nodes = parse(text);
    } catch {
      nodes = null;
    }
    parsed.set(id, nodes);
  }
  return nodes ?? undefined;
}

/**
 * The pseudo-language, for development (src/i18n/language.ts turns it on):
 * every English text accented, a third longer and in ⟦ ⟧, so text that
 * isn't from src/locales stands out in plain English, and a layout that
 * can't take longer words shows it.
 */
export const PSEUDO_LOCALE = 'en-XA';

// each letter, then the accented one it becomes
const PAIRS = 'aåeéiîoöuüyýAÅEÉIÎOÖUÜYÝcçCÇnñNÑsšSŠzžZŽ';
const ACCENTED = new Map<string, string>();
for (let i = 0; i < PAIRS.length; i += 2) ACCENTED.set(PAIRS.charAt(i), PAIRS.charAt(i + 1));

function pseudo(nodes: readonly Node[]): Node[] {
  return nodes.map((n): Node => {
    switch (n.kind) {
      case 'text': {
        const vowels = n.value.match(/[aeiou]/gi)?.length ?? 0;
        const accented = n.value.replace(/[a-zA-Z]/g, (c) => ACCENTED.get(c) ?? c);
        return { kind: 'text', value: accented + '~'.repeat(Math.ceil(vowels / 3)) };
      }
      case 'plural':
      case 'select':
        return { ...n, options: Object.fromEntries(Object.entries(n.options).map(([k, v]) => [k, pseudo(v)])) };
      case 'tag':
        return { ...n, children: pseudo(n.children) };
      case 'arg':
      case 'number':
      case 'date':
      case 'time':
      case 'pound':
        return n;
    }
  });
}

const pseudoCache = new Map<string, readonly Node[]>();

function find(ns: string, key: string, locale: LocaleTag): { nodes: readonly Node[]; locale: LocaleTag } | undefined {
  if (locale === PSEUDO_LOCALE) {
    const english = compiled(SOURCE_LOCALE, ns, key);
    if (english === undefined) return undefined;
    const id = `${ns}\u0000${key}`;
    let nodes = pseudoCache.get(id);
    if (nodes === undefined) {
      nodes = [{ kind: 'text', value: '⟦' }, ...pseudo(english), { kind: 'text', value: '⟧' }];
      pseudoCache.set(id, nodes);
    }
    return { nodes, locale: SOURCE_LOCALE };
  }
  for (const tag of lookupChain(locale)) {
    const nodes = compiled(tag, ns, key);
    if (nodes !== undefined) return { nodes, locale: tag };
  }
  return undefined;
}

/**
 * A text as plain text, in `locale` (the active language unless given). Each
 * text is formatted in the language it's written in, so an English fallback
 * keeps English numbers and plurals. A key with no text anywhere shows as
 * itself.
 */
export function formatText(
  ns: string,
  key: string,
  values: Readonly<Record<string, Value>> = {},
  locale: LocaleTag = active,
): string {
  const m = find(ns, key, locale);
  return m === undefined ? key : formatToString(m.nodes, values, intlLocale(m.locale));
}

/** A text part by part, for rich text (./react.tsx). */
export function formatTextParts<T>(ns: string, key: string, values: Readonly<Record<string, Value>>, out: FormatParts<T>): T[] {
  const m = find(ns, key, active);
  return m === undefined ? [out.text(key)] : formatParts(m.nodes, values, intlLocale(m.locale), out);
}

/** Whether English has this text (for keys made at run time, such as a page's optional search words). */
export function hasText(ns: string, key: string): boolean {
  return find(ns, key, SOURCE_LOCALE) !== undefined;
}

/** The language a text would be shown in: the active one, or the fallback it comes from. */
export function textLocale(ns: string, key: string): LocaleTag | undefined {
  return find(ns, key, active)?.locale;
}

// --- the typed functions the interface uses ----------------------------------

/** A namespace's texts as a function: t('key') or t('key', { values }). */
export type Translate<N extends Namespace> = <K extends Key<N>>(key: K, ...values: ValuesArg<TextValues<N, K>>) => string;

/**
 * A namespace's texts, read when called: outside components (helpers, models)
 * as inside them. The page is drawn afresh when the language changes
 * (./react.tsx), so text read while drawing is always in the language shown.
 */
export function translator<N extends Namespace>(ns: N): Translate<N> {
  return (key, ...values) => formatText(ns, key, values[0]);
}

/** One text, read now: tx('common', 'save'). */
export function tx<N extends Namespace, K extends Key<N>>(ns: N, key: K, ...values: ValuesArg<TextValues<N, K>>): string {
  return formatText(ns, key, values[0]);
}

/**
 * A text for the menu's search: in the language shown and, where that isn't
 * English, in English too, so a word in either finds it.
 */
export function searchWords<N extends Namespace, K extends Key<N>>(
  ns: N,
  key: K,
  ...values: ValuesArg<TextValues<N, K>>
): string {
  const v = values[0] as Readonly<Record<string, Value>> | undefined;
  const shown = formatText(ns, key, v);
  const english = formatText(ns, key, v, SOURCE_LOCALE);
  return shown === english ? shown : `${shown} ${english}`;
}

/**
 * A text to show later, in whatever language is shown then: for errors and
 * results made away from the page (api modules, models). show() reads it.
 */
export interface Message {
  readonly ns: string;
  readonly key: string;
  readonly values: Readonly<Record<string, Value>>;
}

export function msg<N extends Namespace, K extends Key<N>>(ns: N, key: K, ...values: ValuesArg<TextValues<N, K>>): Message {
  return { ns, key, values: (values[0] as Readonly<Record<string, Value>> | undefined) ?? {} };
}

export function show(m: Message): string {
  return formatText(m.ns, m.key, m.values);
}

export function isMessage(v: unknown): v is Message {
  return (
    typeof v === 'object' &&
    v !== null &&
    typeof (v as Message).ns === 'string' &&
    typeof (v as Message).key === 'string' &&
    typeof (v as Message).values === 'object'
  );
}

/**
 * An error whose message people read: shown in the language in use
 * (lib/utils errorMessage), kept in English as `.message` for logs.
 */
export class LocalizedError extends Error {
  readonly text: Message;
  constructor(text: Message, options?: ErrorOptions) {
    super(formatText(text.ns, text.key, text.values, SOURCE_LOCALE), options);
    this.name = 'LocalizedError';
    this.text = text;
  }
}
