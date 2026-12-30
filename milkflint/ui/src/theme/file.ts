// A custom theme as a file, to move it to another router or share it: what
// the Themes page exports, and the one reader of what it imports.
//
//   { "format": "milkflint-theme", "version": 1,
//     "theme": { "name": "Sea", "base": "honey-milk",
//                "colors": { "light": { "primary": "#0a5f8e" }, "dark": {} } } }
//
// A file may come from anyone, so the reader takes only what a custom theme
// may hold (custom.ts) and builds the theme afresh from it, or says what is
// wrong with its name, base or colours. Other keys are left out. There's no
// id in the file: the router it's added to gives it one, so a file can't name
// a theme to replace.
//
// No browser APIs, so the tests run it. The build doesn't read this one, so
// unlike the rest of src/theme it may use texts: what it says is themes.json's.
import { tx } from '@/i18n/core';
import type { ColorToken, Theme } from './contract.ts';
import {
  type ColorChanges,
  type CustomTheme,
  EDITABLE,
  HEX,
  MAX_CUSTOM,
  NAME_MAX,
  newCustomId,
  type SchemeName,
  THEME_ID,
} from './custom.ts';

const FORMAT = 'milkflint-theme';
const VERSION = 1;
/** Far more than a theme with every colour changed takes. */
export const MAX_FILE_BYTES = 64 * 1024;
export const tooBig = (): string => tx('themes', 'files.tooBig');

const BAD_IN_NAME = /[\p{Cc}\p{Cs}]/u;
const editable = new Set<string>(EDITABLE);

/** A theme read from a file: not yet one of the router's, so it has no id. */
export type ThemeDraft = Omit<CustomTheme, 'id'>;
export type Result<T> = { ok: true; value: T } | { ok: false; error: string };

const fail = (error: string): { ok: false; error: string } => ({ ok: false, error });

function record(v: unknown): Record<string, unknown> | undefined {
  return typeof v === 'object' && v !== null && !Array.isArray(v) ? (v as Record<string, unknown>) : undefined;
}

/** A name or value from the file, short enough to say back. */
function quoted(v: unknown): string {
  const text = typeof v === 'string' ? v : JSON.stringify(v);
  return `“${text.length > 40 ? `${text.slice(0, 40)}…` : text}”`;
}

export function exportTheme({ name, base, colors }: CustomTheme): string {
  const theme: ThemeDraft = { name, base, colors: { light: colors.light, dark: colors.dark } };
  return `${JSON.stringify({ format: FORMAT, version: VERSION, theme }, null, 2)}\n`;
}

/** The file's name, from the theme's id: milkflint-theme-sea.json. */
export function exportName({ id }: Pick<CustomTheme, 'id'>): string {
  return `milkflint-theme-${id.replace(/^custom-/, '')}.json`;
}

function readColors(raw: unknown, scheme: SchemeName): Result<ColorChanges> {
  // a theme that changes nothing in one scheme may leave it out
  if (raw === undefined) return { ok: true, value: {} };
  const colors = record(raw);
  if (colors === undefined) return fail(tx('themes', 'files.coloursNotAList', { scheme }));
  const out: ColorChanges = {};
  for (const [token, value] of Object.entries(colors)) {
    if (!editable.has(token)) return fail(tx('themes', 'files.notAThemeColour', { token: quoted(token) }));
    if (typeof value !== 'string' || !HEX.test(value))
      return fail(tx('themes', 'files.badColour', { scheme, token: quoted(token), value: quoted(value) }));
    out[token as ColorToken] = value.toLowerCase();
  }
  return { ok: true, value: out };
}

/** The theme in a file's text, or what's wrong with it in a sentence. */
export function readThemeFile(text: string, builtIn: readonly Theme[]): Result<ThemeDraft> {
  // characters, never more than its bytes; the page checks those before it reads the file
  if (text.length > MAX_FILE_BYTES) return fail(tooBig());
  let json: unknown;
  try {
    json = JSON.parse(text);
  } catch {
    return fail(tx('themes', 'files.notJSON'));
  }
  const file = record(json);
  if (file?.['format'] !== FORMAT) return fail(tx('themes', 'files.notATheme'));
  if (file['version'] !== VERSION) return fail(tx('themes', 'files.newerFormat'));
  const theme = record(file['theme']);
  const colors = record(theme?.['colors']);
  if (theme === undefined || colors === undefined) return fail(tx('themes', 'files.noTheme'));

  const name = typeof theme['name'] === 'string' ? theme['name'].trim() : '';
  if (name === '' || name.length > NAME_MAX || BAD_IN_NAME.test(name))
    return fail(tx('themes', 'files.badName', { max: String(NAME_MAX) }));

  const base = theme['base'];
  if (typeof base !== 'string' || !THEME_ID.test(base)) return fail(tx('themes', 'files.noBase'));
  if (!builtIn.some((t) => t.id === base)) return fail(tx('themes', 'files.unknownBase', { base: quoted(base) }));

  const light = readColors(colors['light'], 'light');
  if (!light.ok) return light;
  const dark = readColors(colors['dark'], 'dark');
  if (!dark.ok) return dark;
  return { ok: true, value: { name, base, colors: { light: light.value, dark: dark.value } } };
}

function sameColors(a: ColorChanges, b: ColorChanges): boolean {
  return EDITABLE.every((t) => a[t] === b[t]);
}

/**
 * The draft as one more of the router's custom themes, with an id none of
 * them has. Refused when the router is full, or has this very theme already.
 */
export function placeTheme(draft: ThemeDraft, existing: readonly CustomTheme[]): Result<CustomTheme> {
  const same = existing.some(
    (c) =>
      c.name === draft.name &&
      c.base === draft.base &&
      sameColors(c.colors.light, draft.colors.light) &&
      sameColors(c.colors.dark, draft.colors.dark),
  );
  if (same) return fail(tx('themes', 'files.alreadyHere', { name: draft.name }));
  if (existing.length >= MAX_CUSTOM) return fail(tx('themes', 'files.full', { max: String(MAX_CUSTOM) }));
  return {
    ok: true,
    value: {
      ...draft,
      id: newCustomId(
        draft.name,
        existing.map((c) => c.id),
      ),
    },
  };
}
