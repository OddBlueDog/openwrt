// The texts in React: <T> for text with links or bold in it (useT, in
// ./use-t.ts, for plain text), and I18nRoot, which draws the interface afresh when the language
// changes, so everything (titles read through getters, text made by helpers,
// memoised labels) is read again in the new language.
import { Fragment, type ReactElement, type ReactNode } from 'react';
import { formatTextParts, type Key, type Namespace } from './core';
import { useLanguage } from './language';
import type { Messages } from './messages.generated';
import type { Value } from './message-format';

/** Everything below it is drawn afresh, from scratch, in each language. */
export function I18nRoot({ children }: { children: ReactNode }): ReactElement {
  const { locale } = useLanguage();
  return <Fragment key={locale.tag}>{children}</Fragment>;
}

type Kinds<N extends Namespace, K extends Key<N>> = Messages[N][K];

/** A tag's content, drawn: <b>…</b> in a text takes b: (chunks) => <strong>{chunks}</strong>. */
export type Chunks = (chunks: ReactNode) => ReactNode;

type RichValue<Kind> = Kind extends 'tag'
  ? Chunks
  : Kind extends 'number'
    ? number
    : Kind extends 'date'
      ? Date | number
      : Kind extends 'select'
        ? string
        : ReactNode;

/** The values a text takes in <T>: its arguments (which may be elements) and a function for each tag. */
export type RichValues<N extends Namespace, K extends Key<N>> = { [P in keyof Kinds<N, K>]: RichValue<Kinds<N, K>[P]> };

type RichProps<N extends Namespace, K extends Key<N>> = { ns: N; k: K } & (keyof Kinds<N, K> extends never
  ? { values?: undefined }
  : { values: RichValues<N, K> });

function keyed(parts: readonly ReactNode[]): ReactNode {
  return parts.map((p, i) => <Fragment key={i}>{p}</Fragment>);
}

/**
 * A text with elements in it: <T ns="dns" k="intro" values={{ link: (c) => <a href="…">{c}</a> }} />.
 * A tag left without a function shows its content as plain text.
 */
export function T<N extends Namespace, K extends Key<N>>(props: RichProps<N, K>): ReactElement {
  useLanguage();
  const values = (props.values ?? {}) as Readonly<Record<string, Value>>;
  const parts = formatTextParts<ReactNode>(props.ns, props.k, values, {
    text: (s) => s,
    value: (v) => v as ReactNode,
    tag: (_name, children, given) => (typeof given === 'function' ? (given as Chunks)(keyed(children)) : keyed(children)),
  });
  return <>{keyed(parts)}</>;
}
