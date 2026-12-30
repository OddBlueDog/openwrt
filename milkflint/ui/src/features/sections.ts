// Parts of a page the menu's search opens directly: a tab, or a card the page
// scrolls to, at #/<page>/<id>. Each page reads that id from its address
// (lib/router's tabFrom, or its own effect for a card). Their titles and
// other words for what they are: menu.json's section.<page>.<id>.title and
// .keywords.
import { activeLocale, searchWords, SOURCE_LOCALE, tx } from '@/i18n';
import type { FeatureId } from './ids';

export interface Section {
  page: FeatureId;
  /** What follows the page's id in the address. */
  id: string;
  readonly title: string;
  /** Other words for it: in the language shown, then in English. */
  readonly keywords: string;
}

const where = [
  // lan/page.tsx
  ['lan', 'addresses'],
  // wifi-scan/page.tsx
  ['wifi-scan', 'radar'],
  // logs/page.tsx
  ['logs', 'system'],
  ['logs', 'kernel'],
  ['logs', 'wifi'],
  ['logs', 'radar'],
  ['logs', 'debug'],
  ['logs', 'dns'],
  ['logs', 'banip'],
  ['logs', 'crash'],
  // banip/page.tsx
  ['banip', 'lists'],
  ['banip', 'activity'],
  // firewall/page.tsx
  ['firewall', 'zones'],
  // admin-password/page.tsx
  ['admin-password', 'https'],
  ['admin-password', 'ssh'],
  ['admin-password', 'ssh-keys'],
  ['admin-password', 'package-keys'],
  // startup/page.tsx
  ['startup', 'local'],
  // interfaces/page.tsx
  ['interfaces', 'devices'],
  // diagnostics/page.tsx
  ['diagnostics', 'traceroute'],
  ['diagnostics', 'nslookup'],
  ['diagnostics', 'neighbours'],
  // tuning/page.tsx
  ['tuning', 'diagnostics'],
] as const;

type Joined<T> = T extends readonly [infer P extends string, infer I extends string] ? `${P}.${I}` : never;
type SectionKey = Joined<(typeof where)[number]>;

export const sections: readonly Section[] = where.map(([page, id]) => {
  const key = `${page}.${id}` as SectionKey;
  return {
    page,
    id,
    get title() {
      return tx('menu', `section.${key}.title`);
    },
    get keywords() {
      const terms = searchWords('menu', `section.${key}.keywords`);
      return activeLocale() === SOURCE_LOCALE ? terms : `${terms} ${searchWords('menu', `section.${key}.title`)}`;
    },
  };
});
