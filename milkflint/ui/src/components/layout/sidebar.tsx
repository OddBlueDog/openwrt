import { Link } from '@tanstack/react-router';
import { ArrowRightIcon, ChevronDownIcon, LogOutIcon } from 'lucide-react';
import { type ComponentProps, type ReactElement, useEffect, useId, useState } from 'react';
import { menuBands, menuFor, type MenuGroup } from '@/features';
import type { Feature, GroupId } from '@/features/types';
import { type Board, firmwareName } from '@/lib/api/system';
import { pageLink, type Route } from '@/lib/router';
import { useRouterMode } from '@/lib/router-mode';
import { logout } from '@/lib/session';
import { cn } from '@/lib/utils';
import { PageSearch } from './page-search';
import { GlanceButton } from './glance/glance';
import { Snowfall, Snowman } from './snowman';
import { ThemeToggle } from './theme-toggle';
import { useDecorativeIcons } from '@/lib/presentation';
import { MILK, STONE, STONE_RIM } from '@/lib/logo';
import { useT } from '@/i18n';
import { LanguagePicker } from './language-picker';

/**
 * MilkFlint's mark: a flint, chipped to a point, half full of milk
 * (docs/logo.svg). With `snow` (the menu's, in December) the milk settles
 * lower, as the snow a small snowman stands on.
 */
export function Logo({ snow = false, className, ...props }: ComponentProps<'svg'> & { snow?: boolean }): ReactElement {
  const clip = useId();
  return (
    <svg viewBox="0 0 64 64" aria-hidden="true" className={cn('size-8', className)} {...props}>
      <clipPath id={clip}>
        <path d={STONE} />
      </clipPath>
      <path d={STONE} strokeWidth={STONE_RIM} strokeLinejoin="round" className="fill-brand-stone stroke-brand-stone" />
      <g clipPath={`url(#${clip})`}>
        {snow && <Snowfall />}
        {/* 11 of the logo's 64 units, whatever size it's drawn */}
        <path
          d={MILK}
          className={cn('fill-brand-milk', snow && 'translate-y-[11px] transition-[translate] duration-slow ease-standard')}
        />
        {snow && <Snowman />}
      </g>
    </svg>
  );
}

// the product's name, the same in every language: the letters around the
// dotless i its spark sits on
const MARK = { before: 'MilkFl', i: '\u0131', after: 'nt' } as const;

/**
 * MilkFlint's stylized wordmark: tight bold tracking with an orange spark over
 * the i in Flint, the same orange in every theme. The dotless i and the spark
 * share one grid cell on the baseline, and the spark is lifted by the font's
 * x-height (ex) plus a tittle's gap, so it sits just above the stem whatever
 * font the theme uses. The cell keeps the i's whole advance (normal tracking,
 * the tightening moved to its margin), as the stem sits in the middle of it.
 */
export function Wordmark({ className }: { className?: string }): ReactElement {
  return (
    <span className={cn('inline-flex items-baseline leading-none font-bold tracking-[-0.042em]', className)}>
      <span className="sr-only">MilkFlint</span>
      <span aria-hidden="true" className="inline-flex items-baseline">
        {MARK.before}
        <span className="me-[-0.042em] inline-grid items-baseline justify-items-center tracking-normal">
          <span className="[grid-area:1/1]">{MARK.i}</span>
          <span className="size-[0.19em] -translate-y-[calc(1ex+0.05em)] rounded-full bg-brand-spark [grid-area:1/1]" />
        </span>
        {MARK.after}
      </span>
    </span>
  );
}

/**
 * The product's name and the router's, as the rail and the top bar show them:
 * its hostname, or its model while the hostname is the firmware's own name
 * (the one it comes with), which would say the name twice.
 */
export function Brand({
  board,
  snow,
  onNavigate,
}: {
  board: Board | undefined;
  snow: boolean;
  onNavigate?: (() => void) | undefined;
}): ReactElement {
  const t = useT('shell');
  const product = board?.release?.distribution ?? 'MilkFlint';
  const named = board !== undefined && board.hostname.toLowerCase() !== product.toLowerCase() ? board.hostname : undefined;
  return (
    <div className="-ml-1.5 flex min-w-0 items-center gap-1.5">
      <GlanceButton onNavigate={onNavigate}>
        <Logo snow={snow} className="size-8 shrink-0" />
      </GlanceButton>
      <Link {...pageLink('dashboard')} onClick={onNavigate} className="flex min-w-0 flex-col gap-0.5 rounded-lg">
        <Wordmark className="text-sm" />
        <span className="block truncate text-xs text-sidebar-muted-foreground">{named ?? board?.model ?? t('brand.router')}</span>
      </Link>
    </div>
  );
}

const itemClass =
  'flex h-9 shrink-0 cursor-pointer items-center gap-3 rounded-lg px-2.5 text-sm font-medium text-sidebar-foreground transition-colors duration-fast hover:bg-sidebar-accent hover:text-sidebar-accent-foreground';

export function NavLink({
  feature,
  active,
  nested = false,
  onNavigate,
}: {
  feature: Feature;
  active: boolean;
  nested?: boolean;
  onNavigate: (() => void) | undefined;
}): ReactElement {
  const Icon = feature.icon;
  const icons = useDecorativeIcons();
  return (
    <Link
      {...pageLink(feature.id)}
      onClick={onNavigate}
      aria-current={active ? 'page' : undefined}
      className={cn(
        itemClass,
        nested && 'h-8 pl-9 font-normal',
        active &&
          'bg-sidebar-primary font-semibold text-sidebar-primary-foreground hover:bg-sidebar-primary hover:text-sidebar-primary-foreground',
      )}
    >
      {!nested && icons && (
        <Icon className={cn('size-4 text-sidebar-muted-foreground', active && 'text-sidebar-primary-foreground')} />
      )}
      <span className="truncate">{feature.title}</span>
    </Link>
  );
}

/** LuCI in this tab, in place of MilkFlint (as LuCI's link back does): no second tab of the router left open. */
export function LuciLink({ className }: { className?: string }): ReactElement {
  const t = useT('shell');
  return (
    <a href="/cgi-bin/luci/" className={cn(itemClass, className)}>
      <span className="flex-1">{t('luci.open')}</span>
      <ArrowRightIcon className="size-3.5 text-sidebar-muted-foreground" />
    </a>
  );
}

/**
 * Which group is open: one at a time, so the rail fits a laptop screen. The
 * current page's group starts open; opening another closes it.
 */
function useOpenGroup(activeGroup: GroupId | undefined): [(id: GroupId) => boolean, (id: GroupId) => void] {
  const [open, setOpen] = useState<GroupId | undefined>(activeGroup);
  const [seen, setSeen] = useState(activeGroup);
  // a page in another group: that group opens
  if (seen !== activeGroup) {
    setSeen(activeGroup);
    setOpen(activeGroup);
  }
  return [
    (id) => open === id,
    (id) => {
      setOpen((o) => (o === id ? undefined : id));
    },
  ];
}

/** True while the element has more below than it shows, so the rail can say so. */
function useMoreBelow(): [(el: HTMLElement | null) => void, boolean] {
  const [el, setEl] = useState<HTMLElement | null>(null);
  const [more, setMore] = useState(false);
  useEffect(() => {
    if (el === null) return;
    const check = (): void => {
      setMore(el.scrollTop + el.clientHeight < el.scrollHeight - 2);
    };
    check();
    el.addEventListener('scroll', check, { passive: true });
    const ro = new ResizeObserver(check);
    ro.observe(el);
    for (const child of el.children) ro.observe(child);
    return () => {
      el.removeEventListener('scroll', check);
      ro.disconnect();
    };
  }, [el]);
  return [setEl, more];
}

function GroupSection({
  group,
  active,
  expanded,
  onToggle,
  onNavigate,
}: {
  group: MenuGroup;
  active: Route;
  expanded: boolean;
  onToggle: () => void;
  onNavigate: (() => void) | undefined;
}): ReactElement {
  const Icon = group.icon;
  const icons = useDecorativeIcons();
  const panel = useId();
  const current = group.features.some((f) => f.id === active);
  return (
    <div className="shrink-0">
      <button
        type="button"
        aria-expanded={expanded}
        aria-controls={panel}
        onClick={onToggle}
        className={cn(itemClass, 'w-full', current && 'text-sidebar-accent-foreground')}
      >
        {icons && <Icon className="size-4 text-sidebar-muted-foreground" />}
        <span className="flex-1 text-start">{group.title}</span>
        <ChevronDownIcon
          className={cn('size-4 text-sidebar-muted-foreground transition-transform duration-fast', expanded && 'rotate-180')}
        />
      </button>
      <div id={panel} hidden={!expanded} className="mt-0.5 flex flex-col gap-0.5 pb-1">
        {group.features.map((f) => (
          <NavLink key={f.id} feature={f} active={active === f.id} nested onNavigate={onNavigate} />
        ))}
      </div>
    </div>
  );
}

/** The menu as a rail: the product, a search, the pages in three bands, and the footer. */
export function Sidebar({
  active,
  board,
  snow,
  onNavigate,
}: {
  active: Route;
  board: Board | undefined;
  /** The logo has its snowman (app-shell.tsx says when). */
  snow: boolean;
  onNavigate?: () => void;
}): ReactElement {
  const bands = menuBands(menuFor(useRouterMode()));
  const activeGroup = bands
    .flatMap((b) => b.entries)
    .find((e) => e.kind === 'group' && e.group.features.some((f) => f.id === active));
  const [isOpen, toggle] = useOpenGroup(activeGroup?.kind === 'group' ? activeGroup.group.id : undefined);
  const [navRef, moreBelow] = useMoreBelow();
  const t = useT('shell');

  return (
    <div data-slot="sidebar" className="flex h-full flex-col bg-sidebar text-sidebar-foreground">
      <div className="flex flex-col gap-4 px-3 pt-4 pb-3">
        <div className="px-1.5">
          <Brand board={board} snow={snow} onNavigate={onNavigate} />
        </div>
        <PageSearch {...(onNavigate !== undefined ? { onNavigate } : {})} />
      </div>

      <div className="relative flex min-h-0 flex-1 flex-col">
        <nav ref={navRef} aria-label={t('nav.main')} className="flex min-h-0 flex-1 flex-col overflow-y-auto px-3 pb-3">
          {bands.map(({ band, entries }, i) => (
            <div key={band} className={cn('flex flex-col gap-0.5', i > 0 && 'mt-3 border-t border-sidebar-border pt-3')}>
              {entries.map((entry) =>
                entry.kind === 'page' ? (
                  <NavLink
                    key={entry.feature.id}
                    feature={entry.feature}
                    active={active === entry.feature.id}
                    onNavigate={onNavigate}
                  />
                ) : (
                  <GroupSection
                    key={entry.group.id}
                    group={entry.group}
                    active={active}
                    expanded={isOpen(entry.group.id)}
                    onToggle={() => {
                      toggle(entry.group.id);
                    }}
                    onNavigate={onNavigate}
                  />
                ),
              )}
            </div>
          ))}
        </nav>
        {/* more of the menu below: a fade and a hairline say so */}
        {moreBelow && (
          <div
            aria-hidden="true"
            className="pointer-events-none absolute inset-x-0 bottom-0 h-8 bg-linear-to-t from-sidebar to-transparent"
          />
        )}
      </div>

      <div
        className={cn(
          'flex flex-col gap-2 border-t px-3 pt-2.5 pb-3',
          moreBelow ? 'border-sidebar-ring/40' : 'border-sidebar-border',
        )}
      >
        <div className="flex items-center gap-1">
          <LuciLink className="flex-1" />
          <LanguagePicker className="w-auto shrink-0" />
          <button
            type="button"
            onClick={() => void logout()}
            aria-label={t('logout')}
            title={t('logout')}
            className={cn(itemClass, 'px-2.5')}
          >
            <LogOutIcon className="size-4 text-sidebar-muted-foreground" />
          </button>
        </div>
        <ThemeToggle />
        <p className="px-1 text-xs text-sidebar-muted-foreground">{firmwareName(board?.release) ?? 'MilkFlint'}</p>
      </div>
    </div>
  );
}
