// Finding a page by name, by its group, or by another word for what it does;
// and a part of a page (a tab such as the radar log, a card such as HTTPS) the
// same way, which opens that part. In the language shown, and in English too
// (a page's keywords carry its English words), in any script: case and
// accents don't matter ("reseau" finds "Réseau"), and a word in a script
// without spaces (Chinese, Japanese) is found inside a title.
import { activeLocale, searchWords } from '@/i18n';
import { collator } from '@/i18n/intl';
import { href } from '@/lib/router';
import { type Section, sections as allSections } from './sections';
import type { Feature, Group } from './types';

export interface PageMatch {
  feature: Feature;
  group: Group | undefined;
  /** The part of the page it opens, for a tab or card; undefined for the page itself. */
  section: Section | undefined;
  /** Where it goes: #/logs, #/logs/radar */
  href: string;
}

/** Lower case in the language shown, without accents. */
const fold = (text: string): string =>
  text.toLocaleLowerCase(activeLocale()).normalize('NFD').replace(/\p{M}/gu, '').normalize('NFC');

/** Folded, a hyphen inside a word dropped: "Wi-Fi" is found as "wifi" too. */
const flat = (text: string): string => fold(text).replace(/([\p{L}\p{N}])-(?=[\p{L}\p{N}])/gu, '$1');

const SPLIT = /[^\p{L}\p{N}.]+/u;

/** A text's words, both ways for a hyphenated one: "wi-fi" gives "wi", "fi" and "wifi". */
const words = (text: string): string[] => {
  const lower = fold(text);
  return [...new Set([...lower.split(SPLIT), ...flat(lower).split(SPLIT)].filter(Boolean))];
};

/** What a query's words are matched against: a title, then words that count less and less. */
interface Target {
  title: string;
  /** where it sits: a page's group; for a section, its page's title and group (3) */
  near: readonly string[];
  /** other words for it: a page's or a section's keywords (2) */
  other: readonly string[];
  /** a page's description (1) */
  weak: readonly string[];
}

/**
 * How well every term matches: a title that starts with it (8), a word of the title (5),
 * where it sits (3), another word for it (2), its description or anywhere in its title (1);
 * undefined if a term matches nothing. A section also needs a term of its own (in its title
 * or keywords): its page's name alone lists the page, not its every tab.
 */
function scoreOf(terms: readonly string[], target: Target, needOwn: boolean): number | undefined {
  const title = flat(target.title);
  const titleWords = words(target.title);
  const starts = (list: readonly string[], t: string): boolean => list.some((w) => w.startsWith(t));
  let score = 0;
  let own = false;
  for (const t of terms) {
    if (title.startsWith(t)) {
      score += 8;
      own = true;
    } else if (starts(titleWords, t)) {
      score += 5;
      own = true;
    } else if (starts(target.near, t)) score += 3;
    else if (starts(target.other, t)) {
      score += 2;
      own = true;
    } else if (starts(target.weak, t)) score += 1;
    else if (title.includes(t)) {
      score += 1;
      own = true;
    } else return undefined;
  }
  return needOwn && !own ? undefined : score;
}

/**
 * Pages and parts of pages matching every word of the query, best first (scoreOf), then by
 * title. Parts only of the pages given (the menu's, so none of a page access point mode
 * leaves out).
 */
export function searchPages(
  query: string,
  pages: readonly Feature[],
  groupOf: (f: Feature) => Group | undefined,
  limit = 8,
  sections: readonly Section[] = allSections,
): PageMatch[] {
  const terms = words(flat(query));
  if (terms.length === 0) return [];
  const scored: { match: PageMatch; title: string; score: number }[] = [];
  for (const feature of pages) {
    const group = groupOf(feature);
    const groupWords = group === undefined ? [] : words(searchWords('menu', `group.${group.id}`));
    const page = scoreOf(
      terms,
      {
        title: feature.title,
        near: groupWords,
        other: words(feature.keywords),
        weak: words(feature.description),
      },
      false,
    );
    if (page !== undefined)
      scored.push({ match: { feature, group, section: undefined, href: href(feature.id) }, title: feature.title, score: page });
    for (const section of sections) {
      if (section.page !== feature.id) continue;
      const score = scoreOf(
        terms,
        {
          title: section.title,
          near: [...words(searchWords('menu', `page.${feature.id}.title`)), ...groupWords],
          other: words(section.keywords),
          weak: [],
        },
        true,
      );
      if (score !== undefined)
        scored.push({
          match: { feature, group, section, href: href(feature.id, section.id) },
          title: section.title,
          score,
        });
    }
  }
  return scored
    .sort((a, b) => {
      if (b.score !== a.score) return b.score - a.score;
      const cmp = collator().compare(a.title, b.title);
      if (cmp !== 0) return cmp;
      // a page comes before a card or tab with the same name
      return (a.match.section === undefined ? 0 : 1) - (b.match.section === undefined ? 0 : 1);
    })
    .slice(0, limit)
    .map((s) => s.match);
}
