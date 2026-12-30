// Who gets which filtering: a choice of its own for a Device control group
// or device (on its person section) or for everyone on a network (a
// dnsfilter_network section). The router reads the same options.
import { tx } from '@/i18n/core';
import type { Values } from '@/lib/api/owned';
import { bool, list, type Section, str } from '@/lib/api/uci';

export const FILTERINGS = ['everyone', 'security', 'off'] as const;
export type Filtering = (typeof FILTERINGS)[number];

export const YOUTUBE = ['off', 'moderate', 'strict'] as const;
export type YouTube = (typeof YOUTUBE)[number];

export interface Choice {
  /** what everyone gets, its security lists only, or nothing */
  filtering: Filtering;
  /** lists on top of everyone's */
  lists: string[];
  safeSearch: boolean;
  youtube: YouTube;
}

export const NO_CHOICE: Readonly<Choice> = { filtering: 'everyone', lists: [], safeSearch: false, youtube: 'off' };

/** The lists offered with a switch of their own. */
export const QUICK_LISTS = [
  { id: 'hagezi-nsfw', key: 'adult' },
  { id: 'hagezi-gambling-blocklist', key: 'gambling' },
  { id: 'hagezi-encrypted-dns-vpn-tor-proxy-bypass', key: 'bypass' },
] as const;

/** The choice alone, of something that holds one among other things. */
export const choiceOf = ({ filtering, lists, safeSearch, youtube }: Readonly<Choice>): Choice => ({
  filtering,
  lists: [...lists],
  safeSearch,
  youtube,
});

export function parseChoice(s: Section | undefined): Choice {
  const mode = str(s, 'dns_mode');
  const youtube = str(s, 'youtube');
  return {
    filtering: mode === 'security' || mode === 'off' ? mode : 'everyone',
    lists: list(s, 'dns_list'),
    safeSearch: bool(s, 'safesearch'),
    youtube: youtube === 'moderate' || youtube === 'strict' ? youtube : 'off',
  };
}

/** The choice as its section's options: what is the default is left out. */
export function choiceValues(c: Choice): Values {
  return {
    dns_mode: c.filtering === 'everyone' ? undefined : c.filtering,
    // nothing is added to nothing
    dns_list: c.filtering === 'off' || c.lists.length === 0 ? undefined : [...c.lists],
    safesearch: c.safeSearch ? '1' : undefined,
    youtube: c.youtube === 'off' ? undefined : c.youtube,
  };
}

/** Whether it differs from what everyone gets. */
export function chosen(c: Choice): boolean {
  return c.filtering !== 'everyone' || c.lists.length > 0 || c.safeSearch || c.youtube !== 'off';
}

/** The choice's filtering in a few words each (SafeSearch is said apart). */
export function filteringWords(c: Choice): string[] {
  const words: string[] = [];
  if (c.filtering !== 'everyone') words.push(tx('dnsfilter', `choice.mode.${c.filtering}`));
  if (c.filtering !== 'off') {
    for (const quick of QUICK_LISTS) {
      if (c.lists.includes(quick.id)) words.push(tx('dnsfilter', `choice.quick.${quick.key}`));
    }
  }
  if (c.youtube !== 'off') words.push(tx('dnsfilter', `choice.youtubeWords.${c.youtube}`));
  return words;
}

/** Whether Filtered Milk, which carries the choices out, is turned on. */
export const filterOn = (milkflint: readonly Section[]): boolean =>
  bool(
    milkflint.find((s) => s['.name'] === 'dnsfilter'),
    'enabled',
  );

// ---- Networks ----

/** A network's section: net_<its logical interface>. */
export const networkSection = (network: string): string => `net_${network.replace(/[^A-Za-z0-9_]/g, '_')}`;

export interface NetworkChoice extends Choice {
  section: string;
  /** the logical interface's name */
  network: string;
}

export function parseNetworkChoices(milkflint: readonly Section[]): NetworkChoice[] {
  return milkflint.flatMap((s) => {
    const network = str(s, 'network');
    return s['.type'] === 'dnsfilter_network' && network !== undefined
      ? [{ section: s['.name'], network, ...parseChoice(s) }]
      : [];
  });
}
