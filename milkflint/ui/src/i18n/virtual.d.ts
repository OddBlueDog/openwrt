// What the build's virtual:milkflint-locales module exports (written by
// scripts/locales.ts from src/locales; vite.config.ts serves it).
declare module 'virtual:milkflint-locales' {
  /** Every namespace's texts in a language: namespace -> key -> ICU message. */
  type Catalog = Readonly<Record<string, Readonly<Record<string, string>>>>;
  /** The source language, always there. */
  export const english: Catalog;
  /** Every other language, loaded when it's picked. */
  export const loaders: Readonly<Record<string, () => Promise<{ default: Catalog }>>>;
  /** How much of English each language has, 0 to 1, as built. */
  export const coverage: Readonly<Record<string, number>>;
}
