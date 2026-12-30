// The texts on disk (src/locales/<tag>/<namespace>.json), for the build's
// virtual module (vite.config.ts), node's tests (tests/resolve.ts) and the
// checks (scripts/i18n.ts). Each file is flat JSON: { "key": "ICU message" }.
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

export const LOCALES_DIR = fileURLToPath(new URL('../src/locales/', import.meta.url));
export const SOURCE = 'en';

export type Namespace = Readonly<Record<string, string>>;
export type Catalog = Readonly<Record<string, Namespace>>;

/** Every language with a folder, the source language first. */
export function localeTags(): string[] {
  const tags = readdirSync(LOCALES_DIR).filter((d) => statSync(`${LOCALES_DIR}${d}`).isDirectory());
  return [SOURCE, ...tags.filter((t) => t !== SOURCE).sort()];
}

/** A language's namespaces, by file name. */
export function namespaceFiles(tag: string): string[] {
  const dir = `${LOCALES_DIR}${tag}/`;
  return readdirSync(dir)
    .filter((f) => f.endsWith('.json'))
    .map((f) => f.slice(0, -'.json'.length))
    .sort();
}

/** One namespace file; throws with its path when it isn't a flat object of strings. */
export function readNamespace(tag: string, ns: string): Namespace {
  const path = `${LOCALES_DIR}${tag}/${ns}.json`;
  let data: unknown;
  try {
    data = JSON.parse(readFileSync(path, 'utf8'));
  } catch (e) {
    throw new Error(`${path}: ${e instanceof Error ? e.message : String(e)}`, { cause: e });
  }
  if (typeof data !== 'object' || data === null || Array.isArray(data)) throw new Error(`${path}: not a JSON object`);
  for (const [key, value] of Object.entries(data)) {
    if (typeof value !== 'string') throw new Error(`${path}: "${key}" isn't a string`);
  }
  return data as Namespace;
}

export function readLocale(tag: string): Catalog {
  return Object.fromEntries(namespaceFiles(tag).map((ns) => [ns, readNamespace(tag, ns)]));
}

/** How many of the source language's texts a language has: 0 to 1. */
export function coverage(source: Catalog, catalog: Catalog): number {
  let total = 0;
  let have = 0;
  for (const [ns, keys] of Object.entries(source)) {
    for (const key of Object.keys(keys)) {
      total++;
      if (typeof catalog[ns]?.[key] === 'string') have++;
    }
  }
  return total === 0 ? 1 : have / total;
}

/**
 * The code of `virtual:milkflint-locales` (src/i18n/virtual.d.ts says what it
 * exports): English inline, as the app's own text was before; every other
 * language as `virtual:milkflint-locale/<tag>`, a chunk of its own loaded
 * when it's picked. `inline`: every language inline (node's tests).
 */
export function indexModule({ inline }: { inline: boolean }): string {
  const tags = localeTags();
  const source = readLocale(SOURCE);
  const loaders = tags
    .filter((t) => t !== SOURCE)
    .map((t) => {
      const load = inline
        ? `() => Promise.resolve({ default: ${JSON.stringify(readLocale(t))} })`
        : `() => import(${JSON.stringify(`virtual:milkflint-locale/${t}`)})`;
      return `  ${JSON.stringify(t)}: ${load},`;
    });
  const shares = tags.map((t) => `  ${JSON.stringify(t)}: ${String(t === SOURCE ? 1 : coverage(source, readLocale(t)))},`);
  return [
    `export const english = ${JSON.stringify(source)};`,
    `export const loaders = {\n${loaders.join('\n')}\n};`,
    `export const coverage = {\n${shares.join('\n')}\n};`,
  ].join('\n');
}

export function localeModule(tag: string): string {
  return `export default ${JSON.stringify(readLocale(tag))};`;
}
