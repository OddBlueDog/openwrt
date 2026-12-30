// Custom themes: made on the Themes page from a built-in theme by changing
// some of its colours, and kept on the router with the theme in use. A
// custom theme stores only the colours it changed, as #rrggbb, so it takes
// everything else (type, shape, layout, Home's widgets, the colours it left
// alone) from its base.
//
// Plain data like the rest of src/theme: no browser APIs, so the tests run it.
import { mix, shiftLightness, toHex } from './color.ts';
import { COLOR_TOKENS, type ColorToken, type Scheme, type Theme } from './contract.ts';
import { schemesOf } from './css.ts';

export type SchemeName = 'light' | 'dark';
export type ColorChanges = Partial<Record<ColorToken, string>>;

export interface CustomTheme {
  /** custom-…, unique among custom themes */
  id: string;
  name: string;
  /** The built-in theme it starts from. */
  base: string;
  colors: Record<SchemeName, ColorChanges>;
}

/** What the router keeps: the theme every device shows, and the custom themes. */
export interface ThemeSettings {
  /** null: the default */
  theme: string | null;
  custom: CustomTheme[];
}

export const CUSTOM_PREFIX = 'custom-';
export const MAX_CUSTOM = 24;
export const NAME_MAX = 40;
export const HEX = /^#[0-9a-f]{6}$/i;
const CUSTOM_ID = /^custom-[a-z0-9-]{1,40}$/;
export const THEME_ID = /^[a-z][a-z0-9-]{0,47}$/;

/** Every colour a custom theme may change: all but the dimming behind dialogs, which isn't a surface. */
export const EDITABLE: readonly ColorToken[] = COLOR_TOKENS.filter((t) => t !== 'scrim');
const editable = new Set<string>(EDITABLE);

export function isCustomId(id: string): boolean {
  return CUSTOM_ID.test(id);
}

function changesFrom(raw: unknown): ColorChanges {
  const out: ColorChanges = {};
  if (typeof raw !== 'object' || raw === null || Array.isArray(raw)) return out;
  for (const [token, value] of Object.entries(raw)) {
    if (editable.has(token) && typeof value === 'string' && HEX.test(value)) out[token as ColorToken] = value.toLowerCase();
  }
  return out;
}

/**
 * The router's reply, as far as it makes sense: a custom theme with a bad id
 * or name is left out, and a colour that isn't #rrggbb is dropped, so nothing
 * odd reaches the CSS.
 */
export function parseSettings(raw: unknown): ThemeSettings {
  const o = typeof raw === 'object' && raw !== null ? (raw as Record<string, unknown>) : {};
  const theme = typeof o['theme'] === 'string' && THEME_ID.test(o['theme']) ? o['theme'] : null;
  const custom: CustomTheme[] = [];
  const seen = new Set<string>();
  for (const item of Array.isArray(o['custom']) ? o['custom'] : []) {
    if (typeof item !== 'object' || item === null) continue;
    const c = item as Record<string, unknown>;
    const id = c['id'];
    const name = typeof c['name'] === 'string' ? c['name'].trim() : '';
    const base = c['base'];
    if (typeof id !== 'string' || !CUSTOM_ID.test(id) || seen.has(id)) continue;
    if (name === '' || name.length > NAME_MAX || typeof base !== 'string' || !THEME_ID.test(base)) continue;
    const colors = typeof c['colors'] === 'object' && c['colors'] !== null ? (c['colors'] as Record<string, unknown>) : {};
    seen.add(id);
    custom.push({ id, name, base, colors: { light: changesFrom(colors['light']), dark: changesFrom(colors['dark']) } });
    if (custom.length === MAX_CUSTOM) break;
  }
  return { theme, custom };
}

/** A new custom theme's id, from its name, unlike any taken. */
export function newCustomId(name: string, taken: readonly string[]): string {
  const slug = name
    .toLowerCase()
    .normalize('NFKD')
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 32);
  const stem = slug === '' ? 'theme' : slug;
  let id = `${CUSTOM_PREFIX}${stem}`;
  for (let n = 2; taken.includes(id); n++) id = `${CUSTOM_PREFIX}${stem}-${String(n)}`;
  return id;
}

function withChanges(scheme: Scheme, changes: ColorChanges): Scheme {
  // a raised-contrast colour from the base would undo a change, so it's kept only for colours left alone
  const more = Object.fromEntries(Object.entries(scheme.more ?? {}).filter(([token]) => !(token in changes)));
  const color = { ...scheme.color, ...changes };
  return Object.keys(more).length > 0 ? { color, elevation: scheme.elevation, more } : { color, elevation: scheme.elevation };
}

/** The base theme to use: the one named, or the first built-in if it's gone. */
export function baseOf(custom: Pick<CustomTheme, 'base'>, builtIn: readonly Theme[]): Theme {
  const theme = builtIn.find((t) => t.id === custom.base) ?? builtIn[0];
  if (theme === undefined) throw new Error('no built-in theme');
  return theme;
}

/** The custom theme as a whole theme: its base with its colours changed. */
export function resolveCustom(custom: CustomTheme, builtIn: readonly Theme[]): Theme {
  const base = baseOf(custom, builtIn);
  const { light, dark } = schemesOf(base);
  return {
    ...base,
    id: custom.id,
    name: custom.name,
    description: `Your own, from ${base.name}.`,
    hidden: false,
    schemes: { light: withChanges(light, custom.colors.light), dark: withChanges(dark, custom.colors.dark) },
  };
}

/** One scheme's colours with the changes made so far. */
export function colorsOf(base: Theme, scheme: SchemeName, changes: ColorChanges): Record<ColorToken, string> {
  return { ...schemesOf(base)[scheme].color, ...changes };
}

// The editor's main colours. Each sets its own role and the ones that go
// with it, so a theme changed in a few picks still hangs together: a new
// accent brings its hover, tints, focus rings and the "how much" ramp.
type Derive = (value: string, scheme: SchemeName, colors: Readonly<Record<ColorToken, string>>) => ColorChanges;

/** A colour the editor's main tab offers; its name and hint are texts (themes.json main.<token>.label, .hint). */
export interface MainColor {
  token: ColorToken;
  derive: Derive;
}

const light = (s: SchemeName): boolean => s === 'light';

const accent: Derive = (v, s, c) => {
  const subtle = mix(v, c.card, light(s) ? 0.9 : 0.78);
  const subtleText = shiftLightness(v, light(s) ? -0.14 : 0.15);
  return {
    primary: v,
    'primary-hover': shiftLightness(v, light(s) ? -0.06 : 0.05),
    'primary-subtle': subtle,
    'primary-subtle-foreground': subtleText,
    ring: v,
    'sidebar-ring': v,
    'sidebar-primary': mix(v, c.sidebar, light(s) ? 0.9 : 0.78),
    'sidebar-primary-foreground': subtleText,
    selection: mix(v, c.card, light(s) ? 0.8 : 0.62),
    // from barely there to deep, on the panel's side of the scale first
    'ramp-1': mix(v, c.card, 0.8),
    'ramp-2': mix(v, c.card, 0.6),
    'ramp-3': mix(v, c.card, 0.3),
    'ramp-4': v,
    'ramp-5': shiftLightness(v, light(s) ? -0.14 : 0.15),
  };
};

const status =
  (token: 'success' | 'warning' | 'destructive' | 'info'): Derive =>
  (v, s, c) => ({ [token]: v, [`${token}-subtle`]: mix(v, c.card, light(s) ? 0.9 : 0.8) });

export const MAIN_COLORS: readonly MainColor[] = [
  { token: 'primary', derive: accent },
  { token: 'background', derive: (v) => ({ background: v }) },
  { token: 'card', derive: (v) => ({ card: v, popover: v }) },
  {
    token: 'muted',
    derive: (v) => ({ muted: v, secondary: v, accent: v }),
  },
  {
    token: 'foreground',
    derive: (v) => ({
      foreground: v,
      'card-foreground': v,
      'popover-foreground': v,
      'secondary-foreground': v,
      'accent-foreground': v,
      'sidebar-accent-foreground': v,
    }),
  },
  {
    token: 'muted-foreground',
    derive: (v) => ({ 'muted-foreground': v, 'chart-axis': v, 'sidebar-muted-foreground': v }),
  },
  { token: 'sidebar', derive: (v) => ({ sidebar: v }) },
  {
    token: 'sidebar-foreground',
    derive: (v) => ({ 'sidebar-foreground': v }),
  },
  {
    token: 'border',
    derive: (v) => ({ border: v, 'sidebar-border': v, 'chart-grid': v }),
  },
  { token: 'input', derive: (v) => ({ input: v }) },
];

export const STATUS_COLORS: readonly MainColor[] = [
  { token: 'success', derive: status('success') },
  { token: 'warning', derive: status('warning') },
  { token: 'destructive', derive: status('destructive') },
  { token: 'info', derive: status('info') },
];

/* Each colour role's name, for the editor's full list and its contrast report: themes.json token.<role>. */

/** The full list in groups, in the order a person thinks of them. */
/** The editor's full list, in groups (titles: themes.json tokenGroup.<id>). */
export const TOKEN_GROUPS: readonly { id: string; tokens: readonly ColorToken[] }[] = [
  {
    id: 'surfaces-and-text',
    tokens: [
      'background',
      'foreground',
      'card',
      'card-foreground',
      'popover',
      'popover-foreground',
      'muted',
      'muted-foreground',
      'secondary',
      'secondary-foreground',
      'accent',
      'accent-foreground',
      'selection',
    ],
  },
  {
    id: 'accent',
    tokens: ['primary', 'primary-hover', 'primary-foreground', 'primary-subtle', 'primary-subtle-foreground', 'ring'],
  },
  {
    id: 'states',
    tokens: [
      'success',
      'success-foreground',
      'success-subtle',
      'warning',
      'warning-foreground',
      'warning-subtle',
      'destructive',
      'destructive-foreground',
      'destructive-subtle',
      'info',
      'info-foreground',
      'info-subtle',
    ],
  },
  { id: 'lines', tokens: ['border', 'rule', 'input'] },
  {
    id: 'menu',
    tokens: [
      'sidebar',
      'sidebar-foreground',
      'sidebar-muted-foreground',
      'sidebar-accent',
      'sidebar-accent-foreground',
      'sidebar-primary',
      'sidebar-primary-foreground',
      'sidebar-border',
      'sidebar-ring',
    ],
  },
  {
    id: 'charts',
    tokens: [
      'chart-1',
      'chart-2',
      'chart-3',
      'chart-4',
      'chart-5',
      'chart-6',
      'chart-grid',
      'chart-axis',
      'ramp-1',
      'ramp-2',
      'ramp-3',
      'ramp-4',
      'ramp-5',
    ],
  },
  { id: 'logo', tokens: ['brand-stone', 'brand-milk'] },
];

/**
 * The changes after picking `value` for a main colour: its own role and the
 * ones that go with it, worked out from the scheme as it stands. Values that
 * end up the same as the base drop out, so "changed" stays honest.
 */
export function pickMain(main: MainColor, value: string, scheme: SchemeName, base: Theme, changes: ColorChanges): ColorChanges {
  const now = colorsOf(base, scheme, changes);
  const next: ColorChanges = { ...changes, ...main.derive(value, scheme, now) };
  return withoutUnchanged(base, scheme, next);
}

/** One role set directly (the full list). */
export function pickOne(token: ColorToken, value: string, scheme: SchemeName, base: Theme, changes: ColorChanges): ColorChanges {
  return withoutUnchanged(base, scheme, { ...changes, [token]: value });
}

function withoutUnchanged(base: Theme, scheme: SchemeName, changes: ColorChanges): ColorChanges {
  const original = schemesOf(base)[scheme].color;
  return Object.fromEntries(
    Object.entries(changes).filter(([token, value]) => toHex(original[token as ColorToken]) !== value.toLowerCase()),
  );
}
