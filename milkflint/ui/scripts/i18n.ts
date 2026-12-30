// pnpm i18n: after changing src/locales, writes the texts' types
// (src/i18n/messages.generated.ts), puts every language's keys in English's
// order and drops the ones English no longer has, then checks every text and
// says how much of English each language has. `pnpm i18n --check` only checks
// (tests/i18n.test.ts runs the same checks).
//
// A translation must parse as ICU MessageFormat and take the same values as
// the English: the same arguments, used the same way (a number stays a
// number), the same tags, a select's same choices, and the plural forms its
// own language has (CLDR's, from Intl.PluralRules): Welsh needs zero, one,
// two, few, many and other; Japanese only other.
import { writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { locales, OFFERED_SHARE } from '../src/i18n/locales.ts';
import { type ArgKind, argumentsOf, type Node, parse, pluralsOf } from '../src/i18n/message-format.ts';
import { type Catalog, coverage, LOCALES_DIR, localeTags, readLocale, SOURCE } from './locales.ts';

export const GENERATED = fileURLToPath(new URL('../src/i18n/messages.generated.ts', import.meta.url));

/**
 * Plural forms a language may leave to "other": in Spanish, French, Italian
 * and Portuguese CLDR's "many" is only for whole millions ("1 million de"),
 * which no count here reaches.
 */
const OPTIONAL_FORMS: Readonly<Record<string, readonly string[]>> = {
  es: ['many'],
  fr: ['many'],
  it: ['many'],
  pt: ['many'],
  ca: ['many'],
};

function forms(tag: string, ordinal: boolean): { needed: string[]; allowed: Set<string> } {
  const all = new Intl.PluralRules(tag, { type: ordinal ? 'ordinal' : 'cardinal' }).resolvedOptions().pluralCategories;
  const optional = ordinal ? [] : (OPTIONAL_FORMS[new Intl.Locale(tag).language] ?? []);
  return { needed: all.filter((c) => !optional.includes(c)), allowed: new Set(all) };
}

function selectsOf(nodes: readonly Node[]): Map<string, string[]> {
  const out = new Map<string, string[]>();
  const walk = (list: readonly Node[]): void => {
    for (const n of list) {
      if (n.kind === 'select') out.set(n.name, Object.keys(n.options).sort());
      if (n.kind === 'plural' || n.kind === 'select') for (const o of Object.values(n.options)) walk(o);
      if (n.kind === 'tag') walk(n.children);
    }
  };
  walk(nodes);
  return out;
}

function checkPlurals(nodes: readonly Node[], tag: string, where: string, problems: string[]): void {
  for (const p of pluralsOf(nodes)) {
    const { needed, allowed } = forms(tag, p.ordinal);
    const given = p.selectors.filter((s) => !s.startsWith('='));
    const missing = needed.filter((c) => !given.includes(c));
    const extra = given.filter((c) => !allowed.has(c));
    if (missing.length > 0) problems.push(`${where}: {${p.name}} needs the plural forms ${missing.join(', ')} in ${tag}`);
    if (extra.length > 0) problems.push(`${where}: {${p.name}} has plural forms ${tag} doesn't use: ${extra.join(', ')}`);
  }
}

const kindName: Record<ArgKind, string> = {
  text: '{x}',
  number: 'a number ({x, number} or a plural)',
  date: 'a date or time',
  select: 'a select',
  tag: 'a tag <x>…</x>',
};

/** Every problem with the texts on disk, as lines to print; none when all is well. */
export function check(): string[] {
  const problems: string[] = [];
  const tags = localeTags();
  for (const t of tags) {
    if (!locales.some((l) => l.tag === t)) problems.push(`src/locales/${t}/: not a language in src/i18n/locales.ts`);
  }
  let source: Catalog;
  try {
    source = readLocale(SOURCE);
  } catch (e) {
    return [e instanceof Error ? e.message : String(e)];
  }
  const parsedSource = new Map<string, readonly Node[]>();
  for (const [ns, keys] of Object.entries(source)) {
    for (const [key, text] of Object.entries(keys)) {
      const where = `en/${ns}.json "${key}"`;
      try {
        const nodes = parse(text);
        parsedSource.set(`${ns}\0${key}`, nodes);
        checkPlurals(nodes, SOURCE, where, problems);
      } catch (e) {
        problems.push(`${where}: ${e instanceof Error ? e.message : String(e)}`);
      }
    }
  }
  for (const tag of tags.filter((t) => t !== SOURCE)) {
    let catalog: Catalog;
    try {
      catalog = readLocale(tag);
    } catch (e) {
      problems.push(e instanceof Error ? e.message : String(e));
      continue;
    }
    for (const [ns, keys] of Object.entries(catalog)) {
      if (source[ns] === undefined) {
        problems.push(`${tag}/${ns}.json: English has no ${ns}.json`);
        continue;
      }
      for (const [key, text] of Object.entries(keys)) {
        const where = `${tag}/${ns}.json "${key}"`;
        const english = parsedSource.get(`${ns}\0${key}`);
        if (source[ns][key] === undefined) {
          problems.push(`${where}: not in English (pnpm i18n drops it)`);
          continue;
        }
        if (english === undefined) continue; // the English is broken: said above
        let nodes: readonly Node[];
        try {
          nodes = parse(text);
        } catch (e) {
          problems.push(`${where}: ${e instanceof Error ? e.message : String(e)}`);
          continue;
        }
        const want = argumentsOf(english);
        const got = argumentsOf(nodes);
        for (const [name, kind] of want) {
          const k = got.get(name);
          if (k === undefined) problems.push(`${where}: {${name}} is missing`);
          else if (k !== kind) problems.push(`${where}: {${name}} should be ${kindName[kind]}, as in English`);
        }
        for (const name of got.keys()) {
          if (!want.has(name)) problems.push(`${where}: {${name}} isn't in English`);
        }
        const wantSelects = selectsOf(english);
        for (const [name, options] of selectsOf(nodes)) {
          const expected = wantSelects.get(name);
          if (expected !== undefined && expected.join() !== options.join())
            problems.push(`${where}: {${name}, select} should have the choices ${expected.join(', ')}`);
        }
        checkPlurals(nodes, tag, where, problems);
      }
    }
  }
  return problems;
}

// --- the generated types -----------------------------------------------------------

const ident = /^[A-Za-z_$][A-Za-z0-9_$]*$/;
const prop = (name: string): string => (ident.test(name) ? name : JSON.stringify(name));

/** src/i18n/messages.generated.ts as it should be for English's texts now. */
export function generatedTypes(): string {
  const source = readLocale(SOURCE);
  const lines = [
    "// Generated by `pnpm i18n` from src/locales/en: do not edit. Each text's",
    '// values and what each is used as (src/i18n/core.ts turns these into',
    '// types); tests/i18n.test.ts fails when this is out of date.',
    'export interface Messages {',
  ];
  for (const ns of Object.keys(source).sort()) {
    lines.push(`  ${prop(ns)}: {`);
    for (const [key, text] of Object.entries(source[ns] ?? {})) {
      let args: Map<string, ArgKind>;
      try {
        args = argumentsOf(parse(text));
      } catch {
        args = new Map();
      }
      const body =
        args.size === 0
          ? 'Record<never, never>'
          : `{ ${[...args].map(([name, kind]) => `${prop(name)}: '${kind}'`).join('; ')} }`;
      lines.push(`    ${prop(key)}: ${body};`);
    }
    lines.push('  };');
  }
  lines.push('}', '');
  return lines.join('\n');
}

/** Puts every language's keys in English's order and drops what English doesn't have. */
function normalise(): string[] {
  const changed: string[] = [];
  const source = readLocale(SOURCE);
  for (const tag of localeTags().filter((t) => t !== SOURCE)) {
    const catalog = readLocale(tag);
    for (const [ns, keys] of Object.entries(catalog)) {
      const english = source[ns];
      if (english === undefined) continue;
      const ordered: Record<string, string> = {};
      for (const key of Object.keys(english)) {
        const text = keys[key];
        if (text !== undefined) ordered[key] = text;
      }
      const before = `${JSON.stringify(keys, null, 2)}\n`;
      const after = `${JSON.stringify(ordered, null, 2)}\n`;
      if (before !== after) {
        writeFileSync(`${LOCALES_DIR}${tag}/${ns}.json`, after);
        changed.push(`${tag}/${ns}.json`);
      }
    }
  }
  return changed;
}

function report(): string[] {
  const source = readLocale(SOURCE);
  const keys = Object.values(source).reduce((n, ns) => n + Object.keys(ns).length, 0);
  const lines = [`${String(keys)} texts in English, in ${String(Object.keys(source).length)} namespaces.`];
  for (const l of locales.filter((x) => x.tag !== SOURCE)) {
    const share = ((): number => {
      try {
        return localeTags().includes(l.tag) ? coverage(source, readLocale(l.tag)) : 0;
      } catch {
        return 0;
      }
    })();
    const offered = share >= OFFERED_SHARE ? '' : '  not offered yet';
    lines.push(`  ${l.tag.padEnd(8)} ${l.english.padEnd(22)} ${(share * 100).toFixed(1).padStart(5)}%${offered}`);
  }
  return lines;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const only = process.argv.includes('--check');
  if (!only) {
    writeFileSync(GENERATED, generatedTypes());
    for (const f of normalise()) console.log(`tidied ${f}`);
  }
  for (const line of report()) console.log(line);
  const problems = check();
  for (const p of problems) console.error(p);
  if (problems.length > 0) {
    console.error(`${String(problems.length)} problem${problems.length === 1 ? '' : 's'} in src/locales.`);
    process.exitCode = 1;
  }
}
