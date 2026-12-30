// ICU MessageFormat, the syntax of every text in src/locales: Unicode's
// standard for messages, read by translation tools (Weblate, Crowdin) and
// formatted here with the browser's own Intl data (CLDR plural rules, number
// and date formats), so each language counts and writes numbers its own way.
//
// What's supported, as ICU writes it:
//   {name}                         the value as given (no digit grouping: ports, channels)
//   {n, number}                    a number in the language's format; also {n, number, integer} / {n, number, percent}
//   {d, date, short}               a date (short | medium | long | full); {d, time, short} a time of day
//   {n, plural, =0 {…} one {# device} other {# devices}}   # is n in the language's format
//   {n, plural, offset:1 …}        # is n minus the offset; =N matches before it
//   {n, selectordinal, one {#st} two {#nd} few {#rd} other {#th}}
//   {kind, select, wifi {…} other {…}}
//   <b>…</b>                       a tag: rich text, drawn by the caller (<T> in ./react.tsx)
//   '{' '<' '#' ''                 quoting, as ICU's apostrophe mode: '' is one apostrophe;
//                                  an apostrophe before { } < # | starts a quoted run; any other
//                                  apostrophe (and every ’) is just text
//
// Pure: no DOM, no React, so the build's checks and node's tests use it too.

export type Node =
  | { kind: 'text'; value: string }
  | { kind: 'arg'; name: string }
  | { kind: 'number'; name: string; style: NumberStyle }
  | { kind: 'date' | 'time'; name: string; style: DateStyle }
  | { kind: 'plural'; name: string; ordinal: boolean; offset: number; options: Readonly<Record<string, readonly Node[]>> }
  | { kind: 'select'; name: string; options: Readonly<Record<string, readonly Node[]>> }
  | { kind: 'pound' }
  | { kind: 'tag'; name: string; children: readonly Node[] };

export type NumberStyle = 'decimal' | 'integer' | 'percent';
export type DateStyle = 'short' | 'medium' | 'long' | 'full';

/** What an argument is used as, for the checks and the generated types. */
export type ArgKind = 'text' | 'number' | 'date' | 'select' | 'tag';

export class MessageSyntaxError extends Error {
  readonly offset: number;
  constructor(message: string, offset: number) {
    super(`${message} (at character ${String(offset)})`);
    this.name = 'MessageSyntaxError';
    this.offset = offset;
  }
}

const NAME = /[A-Za-z_][A-Za-z0-9_]*/y;
const TAG_NAME = /[A-Za-z][A-Za-z0-9_-]*/y;
const SELECTOR = /=-?\d+(?:\.\d+)?|[A-Za-z_][A-Za-z0-9_-]*/y;
const SPACE = /\s*/y;

class Parser {
  private at = 0;
  private readonly src: string;
  constructor(src: string) {
    this.src = src;
  }

  parse(): Node[] {
    const nodes = this.message(0, undefined);
    if (this.at < this.src.length) this.fail(`unexpected "${this.src.charAt(this.at)}"`);
    return nodes;
  }

  private fail(why: string): never {
    throw new MessageSyntaxError(why, this.at);
  }

  private match(re: RegExp): string | undefined {
    re.lastIndex = this.at;
    const m = re.exec(this.src);
    if (m === null) return undefined;
    this.at += m[0].length;
    return m[0];
  }

  private space(): void {
    this.match(SPACE);
  }

  private expect(char: string): void {
    if (this.src.charAt(this.at) !== char) this.fail(`expected "${char}"`);
    this.at++;
  }

  /** A tag opens here: "<name>" (or "</name>" when closing), not a lone "<". */
  private tagAhead(closing: boolean): boolean {
    const start = this.at + (closing ? 2 : 1);
    if (this.src.charAt(this.at) !== '<' || (closing && this.src.charAt(this.at + 1) !== '/')) return false;
    TAG_NAME.lastIndex = start;
    const m = TAG_NAME.exec(this.src);
    return m !== null && this.src.charAt(start + m[0].length) === '>';
  }

  /**
   * Text and arguments up to the end, or the "}" closing a plural or select
   * option (depth > 0), or the closing tag of `tag`. `pluralDepth` says
   * whether "#" is the plural's number here.
   */
  private message(pluralDepth: number, tag: string | undefined, inOption = false): Node[] {
    const nodes: Node[] = [];
    let text = '';
    const flush = (): void => {
      if (text !== '') nodes.push({ kind: 'text', value: text });
      text = '';
    };
    while (this.at < this.src.length) {
      const c = this.src.charAt(this.at);
      if (c === '}') {
        if (!inOption) this.fail('unmatched "}"');
        break;
      }
      if (c === '{') {
        flush();
        nodes.push(this.argument(pluralDepth));
        continue;
      }
      if (c === '#' && pluralDepth > 0) {
        flush();
        nodes.push({ kind: 'pound' });
        this.at++;
        continue;
      }
      if (c === '<' && this.tagAhead(true)) {
        if (tag === undefined) this.fail('closing tag without an opening one');
        break;
      }
      if (c === '<' && this.tagAhead(false)) {
        flush();
        nodes.push(this.tag(pluralDepth));
        continue;
      }
      if (c === "'") {
        text += this.quoted(pluralDepth > 0);
        continue;
      }
      text += c;
      this.at++;
    }
    flush();
    return nodes;
  }

  /** At an apostrophe: what it stands for, the cursor past it (and past a quoted run). */
  private quoted(inPlural: boolean): string {
    const next = this.src.charAt(this.at + 1);
    if (next === "'") {
      this.at += 2;
      return "'";
    }
    const special = next === '{' || next === '}' || next === '<' || next === '|' || (inPlural && next === '#');
    if (!special) {
      this.at++;
      return "'";
    }
    // a quoted run: to the next lone apostrophe (or the end), '' inside is one apostrophe
    this.at++;
    let out = '';
    while (this.at < this.src.length) {
      const c = this.src.charAt(this.at);
      if (c === "'") {
        if (this.src.charAt(this.at + 1) === "'") {
          out += "'";
          this.at += 2;
          continue;
        }
        this.at++;
        return out;
      }
      out += c;
      this.at++;
    }
    return out;
  }

  private tag(pluralDepth: number): Node {
    this.expect('<');
    const name = this.match(TAG_NAME) ?? this.fail('expected a tag name');
    this.expect('>');
    const children = this.message(pluralDepth, name, false);
    if (!this.tagAhead(true)) this.fail(`<${name}> isn't closed`);
    this.at += 2;
    const closing = this.match(TAG_NAME);
    if (closing !== name) this.fail(`<${name}> closed by </${closing ?? ''}>`);
    this.expect('>');
    return { kind: 'tag', name, children };
  }

  private argument(pluralDepth: number): Node {
    this.expect('{');
    this.space();
    const name = this.match(NAME) ?? this.fail('expected an argument name');
    this.space();
    if (this.src.charAt(this.at) === '}') {
      this.at++;
      return { kind: 'arg', name };
    }
    this.expect(',');
    this.space();
    const type = this.match(NAME) ?? this.fail('expected an argument type');
    this.space();
    switch (type) {
      case 'number':
        return { kind: 'number', name, style: this.style(['integer', 'percent'], 'decimal') };
      case 'date':
      case 'time':
        return { kind: type, name, style: this.style(['short', 'medium', 'long', 'full'], 'medium') };
      case 'plural':
      case 'selectordinal':
        return this.plural(name, type === 'selectordinal', pluralDepth);
      case 'select':
        return this.select(name, pluralDepth);
      default:
        return this.fail(`unknown argument type "${type}"`);
    }
  }

  private style<S extends string, D extends string>(allowed: readonly S[], fallback: D): S | D {
    if (this.src.charAt(this.at) === '}') {
      this.at++;
      return fallback;
    }
    this.expect(',');
    this.space();
    const style = this.match(NAME) ?? this.fail('expected a style');
    if (!(allowed as readonly string[]).includes(style)) this.fail(`unknown style "${style}"`);
    this.space();
    this.expect('}');
    return style as S;
  }

  private options(pluralDepth: number): Record<string, readonly Node[]> {
    const options: Record<string, readonly Node[]> = {};
    for (;;) {
      this.space();
      if (this.src.charAt(this.at) === '}') {
        this.at++;
        break;
      }
      const selector = this.match(SELECTOR) ?? this.fail('expected a selector');
      if (Object.hasOwn(options, selector)) this.fail(`"${selector}" given twice`);
      this.space();
      this.expect('{');
      options[selector] = this.message(pluralDepth, undefined, true);
      this.expect('}');
    }
    if (!Object.hasOwn(options, 'other')) this.fail('an "other" option is needed');
    return options;
  }

  private plural(name: string, ordinal: boolean, pluralDepth: number): Node {
    this.expect(',');
    this.space();
    let offset = 0;
    if (this.src.startsWith('offset:', this.at)) {
      this.at += 'offset:'.length;
      this.space();
      const n = this.match(/\d+/y) ?? this.fail('expected an offset');
      offset = Number(n);
    }
    return { kind: 'plural', name, ordinal, offset, options: this.options(pluralDepth + 1) };
  }

  private select(name: string, pluralDepth: number): Node {
    this.expect(',');
    return { kind: 'select', name, options: this.options(pluralDepth) };
  }
}

/** A message's parts; throws MessageSyntaxError for one that isn't valid ICU. */
export function parse(message: string): readonly Node[] {
  return new Parser(message).parse();
}

/** Every argument a message takes, and what it's used as. */
export function argumentsOf(nodes: readonly Node[]): Map<string, ArgKind> {
  const found = new Map<string, ArgKind>();
  const add = (name: string, kind: ArgKind): void => {
    const had = found.get(name);
    // a name used as a number somewhere and as plain text elsewhere: a number
    if (had === undefined || had === 'text') found.set(name, kind);
  };
  const walk = (list: readonly Node[]): void => {
    for (const n of list) {
      switch (n.kind) {
        case 'arg':
          add(n.name, 'text');
          break;
        case 'number':
          add(n.name, 'number');
          break;
        case 'date':
        case 'time':
          add(n.name, 'date');
          break;
        case 'plural':
          add(n.name, 'number');
          for (const o of Object.values(n.options)) walk(o);
          break;
        case 'select':
          add(n.name, 'select');
          for (const o of Object.values(n.options)) walk(o);
          break;
        case 'tag':
          add(n.name, 'tag');
          walk(n.children);
          break;
        case 'text':
        case 'pound':
          break;
      }
    }
  };
  walk(nodes);
  return found;
}

/** The plural options a message gives for each plural argument: n -> {cardinal|ordinal, selectors}. */
export function pluralsOf(nodes: readonly Node[]): { name: string; ordinal: boolean; selectors: string[] }[] {
  const out: { name: string; ordinal: boolean; selectors: string[] }[] = [];
  const walk = (list: readonly Node[]): void => {
    for (const n of list) {
      if (n.kind === 'plural') out.push({ name: n.name, ordinal: n.ordinal, selectors: Object.keys(n.options) });
      if (n.kind === 'plural' || n.kind === 'select') for (const o of Object.values(n.options)) walk(o);
      if (n.kind === 'tag') walk(n.children);
    }
  };
  walk(nodes);
  return out;
}

// --- formatting ---------------------------------------------------------------

/** A value a message can be given. Tags take a function that draws their content. */
export type Value = string | number | bigint | boolean | Date | null | undefined | object;

const numberFormats = new Map<string, Intl.NumberFormat>();
const dateFormats = new Map<string, Intl.DateTimeFormat>();
const pluralRules = new Map<string, Intl.PluralRules>();

function numberFormat(locale: string, style: NumberStyle): Intl.NumberFormat {
  const key = `${locale}|${style}`;
  let f = numberFormats.get(key);
  if (f === undefined) {
    const options: Intl.NumberFormatOptions =
      style === 'integer' ? { maximumFractionDigits: 0 } : style === 'percent' ? { style: 'percent' } : {};
    f = new Intl.NumberFormat(locale, options);
    numberFormats.set(key, f);
  }
  return f;
}

function dateFormat(locale: string, kind: 'date' | 'time', style: DateStyle): Intl.DateTimeFormat {
  const key = `${locale}|${kind}|${style}`;
  let f = dateFormats.get(key);
  if (f === undefined) {
    f = new Intl.DateTimeFormat(locale, kind === 'date' ? { dateStyle: style } : { timeStyle: style });
    dateFormats.set(key, f);
  }
  return f;
}

function pluralRule(locale: string, ordinal: boolean): Intl.PluralRules {
  const key = `${locale}|${ordinal ? 'o' : 'c'}`;
  let r = pluralRules.get(key);
  if (r === undefined) {
    r = new Intl.PluralRules(locale, { type: ordinal ? 'ordinal' : 'cardinal' });
    pluralRules.set(key, r);
  }
  return r;
}

/** A plural argument's value as a number; NaN for anything else. */
function asNumber(v: Value): number {
  if (typeof v === 'number') return v;
  if (typeof v === 'bigint') return Number(v);
  if (typeof v === 'string' && v.trim() !== '') return Number(v);
  return Number.NaN;
}

function asText(v: Value): string {
  if (v === null || v === undefined) return '';
  if (v instanceof Date) return v.toISOString();
  if (typeof v === 'object') return '';
  return String(v);
}

/** Which option a plural picks: an exact =N first, then the language's category, then other. */
function pluralOption(node: Extract<Node, { kind: 'plural' }>, value: number, locale: string): readonly Node[] {
  const exact = node.options[`=${String(value)}`];
  if (exact !== undefined) return exact;
  const category = Number.isFinite(value) ? pluralRule(locale, node.ordinal).select(value - node.offset) : 'other';
  return node.options[category] ?? node.options['other'] ?? [];
}

export interface FormatParts<T> {
  /** Text as it comes. */
  text: (s: string) => T;
  /** A value given for {name} (a React element, say, in <T>). */
  value: (v: Value) => T;
  /** A tag's content, drawn by what was given for it; undefined when nothing was. */
  tag: (name: string, children: T[], given: Value) => T;
}

/**
 * Formats a parsed message for `locale`, part by part (so <T> can put React
 * elements in it). A missing argument shows as "{name}", so a slip in a
 * translation shows rather than throws.
 */
export function formatParts<T>(
  nodes: readonly Node[],
  values: Readonly<Record<string, Value>>,
  locale: string,
  out: FormatParts<T>,
): T[] {
  const result: T[] = [];
  const walk = (list: readonly Node[], pound: string | undefined): void => {
    for (const n of list) {
      const has = (name: string): boolean => Object.hasOwn(values, name) && values[name] !== undefined;
      switch (n.kind) {
        case 'text':
          result.push(out.text(n.value));
          break;
        case 'pound':
          result.push(out.text(pound ?? '#'));
          break;
        case 'arg':
          result.push(has(n.name) ? out.value(values[n.name]) : out.text(`{${n.name}}`));
          break;
        case 'number': {
          const v = asNumber(values[n.name]);
          result.push(Number.isNaN(v) ? out.text(`{${n.name}}`) : out.text(numberFormat(locale, n.style).format(v)));
          break;
        }
        case 'date':
        case 'time': {
          const raw = values[n.name];
          const d = raw instanceof Date ? raw : typeof raw === 'number' ? new Date(raw) : undefined;
          result.push(
            d === undefined || Number.isNaN(d.getTime())
              ? out.text(`{${n.name}}`)
              : out.text(dateFormat(locale, n.kind, n.style).format(d)),
          );
          break;
        }
        case 'plural': {
          const v = asNumber(values[n.name]);
          const shown = Number.isNaN(v) ? `{${n.name}}` : numberFormat(locale, 'decimal').format(v - n.offset);
          walk(pluralOption(n, v, locale), shown);
          break;
        }
        case 'select': {
          const key = asText(values[n.name]);
          walk(n.options[key] ?? n.options['other'] ?? [], pound);
          break;
        }
        case 'tag': {
          const start = result.length;
          walk(n.children, pound);
          const children = result.splice(start);
          result.push(out.tag(n.name, children, values[n.name]));
          break;
        }
      }
    }
  };
  walk(nodes, undefined);
  return result;
}

const asString: FormatParts<string> = {
  text: (s) => s,
  value: asText,
  // as plain text a tag is just its content
  tag: (_name, children) => children.join(''),
};

/** Formats a parsed message as plain text: tags become their content. */
export function formatToString(nodes: readonly Node[], values: Readonly<Record<string, Value>>, locale: string): string {
  return formatParts(nodes, values, locale, asString).join('');
}
