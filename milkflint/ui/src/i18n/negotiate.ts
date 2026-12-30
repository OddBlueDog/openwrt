// Which of the interface's languages a browser asks for: the first of its
// languages (navigator.languages, most wanted first) that one of ours is a
// language of, as BCP 47 matching does it. Region and script pick between two
// of ours in the same language. For example, zh-TW and zh-HK use zh-Hant.
// With only one, it's that one: pt-PT gets pt-BR.

import { type LocaleTag, SOURCE_LOCALE } from './locales';

interface Parts {
  language: string;
  script: string | undefined;
  region: string | undefined;
}

function parts(tag: string): Parts | undefined {
  try {
    const l = new Intl.Locale(tag).maximize();
    return { language: l.language, script: l.script, region: l.region };
  } catch {
    // not a language tag
    return undefined;
  }
}

/** The best of `supported` for `requested` (most wanted first); the source language if none fits. */
export function negotiate(requested: readonly string[], supported: readonly LocaleTag[]): LocaleTag {
  const ours = supported.flatMap((tag) => {
    const p = parts(tag);
    return p === undefined ? [] : [{ tag, ...p }];
  });
  for (const r of requested) {
    const want = parts(r);
    if (want === undefined) continue;
    const same = ours.filter((o) => o.language === want.language);
    if (same.length === 0) continue;
    const best =
      same.find((o) => o.script === want.script && o.region === want.region) ??
      same.find((o) => o.script === want.script) ??
      same[0];
    if (best !== undefined) return best.tag;
  }
  return supported.includes(SOURCE_LOCALE) ? SOURCE_LOCALE : (supported[0] ?? SOURCE_LOCALE);
}
