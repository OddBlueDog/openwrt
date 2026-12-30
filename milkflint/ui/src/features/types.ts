import type { QueryClient } from '@tanstack/react-query';
import type { LucideIcon } from 'lucide-react';
import type { ComponentType, LazyExoticComponent } from 'react';
import type { FeatureId } from './ids';

/** Menu groups, by task. A group with no pages is hidden. */
export type GroupId = 'devices' | 'wifi' | 'speed' | 'network' | 'security' | 'blocking' | 'vpn' | 'system' | 'advanced';

/** The menu's three bands: everyday tasks, things set up once, the router itself. */
export type Band = 'everyday' | 'setup' | 'router';

/** A group as groups.ts declares it; its title is in src/locales/<tag>/menu.json (group.<id>). */
export interface GroupDef {
  id: GroupId;
  icon: LucideIcon;
  /** Position in the menu, on the same scale as top-level pages' order. */
  order: number;
  band: Band;
}

/** A group with its title in the language shown. */
export interface Group extends GroupDef {
  readonly title: string;
}

/**
 * One page of the interface, as its feature.ts declares it. Its folder holds
 * the page, its API calls (api.ts) and this description; its router side, if
 * any, lives in source/feed/milkflint-ui/files/features/<id>/. Its title,
 * one-line description and search words are texts in
 * src/locales/<tag>/menu.json (page.<id>.title, .description, .keywords).
 */
export interface FeatureDef {
  id: FeatureId;
  icon: LucideIcon;
  /** Omitted: a top-level entry. */
  group?: GroupId;
  /** Position within its group (or in the menu, among top-level pages and groups). */
  order: number;
  /** Only for the main router: out of the menu in access point mode, where another router does it. */
  routerOnly?: true;
  /** Out of the menu (and its search) but still reachable at its route: a page folded into another. */
  inMenu?: false;
  page: LazyExoticComponent<ComponentType>;
  /**
   * Starts the page's first read (queryClient.prefetchQuery) while its code
   * loads, or when a link to it is hovered. Never awaited: a slow router
   * doesn't hold the page's own skeleton back.
   */
  prefetch?: (client: QueryClient) => void;
}

/** A page with its title and description in the language shown (features/index.ts). */
export interface Feature extends FeatureDef {
  readonly title: string;
  /** One line under the page title. */
  readonly description: string;
  /** Other words for what it does, for the menu's search: in the language shown, then in English. */
  readonly keywords: string;
}
