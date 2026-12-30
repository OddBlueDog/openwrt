import * as DialogPrimitive from '@radix-ui/react-dialog';
import { componentQueries } from '@/components/queries';
import type { ClockOffsets } from '@/features/time/api';
import { timeQueries } from '@/features/time/queries';
import { useLive } from '@/lib/query/use-live';
import { MenuIcon } from 'lucide-react';
import { lazy, type ReactElement, type ReactNode, Suspense, useEffect, useRef, useState } from 'react';
import type { Route } from '@/lib/router';
import { refreshRouterMode } from '@/lib/router-mode';
import { inSnowSeason } from '@/lib/snow-season';
import { useTheme } from '@/lib/theme';
import { cn } from '@/lib/utils';
import { DEMO, DemoBar } from './demo-bar';
import { SetupReminder } from './setup-reminder';
import { GlanceButton, GlanceProvider } from './glance/glance';
import { Logo, Sidebar } from './sidebar';
import { useStickyOffset } from './sticky-offset';
import { TopBar } from './top-bar';
import { syncThemes } from '@/lib/theme';
import { syncLanguage, useT } from '@/i18n';

// the demo's Download button, in its own file: left out of the router's build
// (the mode written out, so the router's build folds it away and drops the file)
const DemoDownload = import.meta.env.MODE === 'demo' ? lazy(() => import('@/demo/download')) : null;

/** How often the logo asks what day it is on the router. */
function nextDateCheck(clock: ClockOffsets | undefined): number {
  const tenMinutes = 600_000;
  if (clock === undefined) return tenMinutes;
  const day = 86_400_000;
  const local = Date.now() + clock.drift + clock.zone;
  return Math.min(tenMinutes, day - (local % day));
}

/**
 * The frame around every page. Where the menu sits is the theme's to say: a
 * rail at the side (left or right) or a bar along the top, on wide screens.
 * On a phone it's always a bar naming the page, with the menu in a drawer.
 */
export function AppShell({ route, title, children }: { route: Route; title: string; children: ReactNode }): ReactElement {
  const board = useLive(componentQueries.board()).data;
  // the router's date, for the logo: read again now and then, as midnight passes or its clock is put right
  const { data: clock, at } = useLive(timeQueries.clock(nextDateCheck));
  const snow = clock !== undefined && at !== undefined && inSnowSeason(at + clock.drift + clock.zone);
  const [menuOpen, setMenuOpen] = useState(false);
  const phoneBar = useRef<HTMLElement>(null);
  useStickyOffset(phoneBar, 'top');
  const { layout } = useTheme().theme;
  const side = layout.shell === 'side';
  const right = side && layout.railSide === 'right';
  const t = useT('shell');

  useEffect(() => {
    void refreshRouterMode();
    // the theme every device shows, and the custom themes, from the router
    void syncThemes();
    // the language every device shows, and LuCI's packs
    void syncLanguage();
  }, []);

  return (
    <div
      className={cn(
        'min-h-dvh',
        side && 'lg:grid',
        side && (right ? 'lg:grid-cols-[minmax(0,1fr)_var(--mf-nav-width)]' : 'lg:grid-cols-[var(--mf-nav-width)_minmax(0,1fr)]'),
      )}
    >
      <GlanceProvider>
        {side ? (
          // above the page: the language menu opens past the sidebar's edge
          <aside
            className={cn(
              'sticky top-0 z-30 hidden h-dvh border-sidebar-border lg:block',
              right ? 'order-last border-l' : 'border-r',
            )}
          >
            <Sidebar active={route} board={board} snow={snow} />
          </aside>
        ) : (
          <div className="hidden lg:block">
            <TopBar active={route} board={board} snow={snow} />
          </div>
        )}

        <DialogPrimitive.Root open={menuOpen} onOpenChange={setMenuOpen}>
          <header
            ref={phoneBar}
            data-slot="sidebar"
            className="sticky top-0 z-30 flex h-14 items-center gap-2 border-b border-sidebar-border bg-sidebar px-2 text-sidebar-foreground lg:hidden"
          >
            <DialogPrimitive.Trigger
              className="flex size-11 cursor-pointer items-center justify-center rounded-lg hover:bg-sidebar-accent"
              aria-label={t('menu.open')}
            >
              <MenuIcon className="size-5" />
            </DialogPrimitive.Trigger>
            <GlanceButton>
              <Logo snow={snow} className="size-7 shrink-0" />
            </GlanceButton>
            <span className="min-w-0 truncate text-base font-semibold">{title}</span>
          </header>
          <DialogPrimitive.Portal>
            <DialogPrimitive.Overlay className="fixed inset-0 z-40 bg-scrim data-[state=open]:animate-[mf-fade-in_var(--mf-duration-base)_var(--mf-ease-standard)] lg:hidden" />
            <DialogPrimitive.Content className="fixed inset-y-0 left-0 z-50 w-80 max-w-[88vw] border-r border-sidebar-border shadow-lg outline-none data-[state=open]:animate-[mf-drawer-in_var(--mf-duration-slow)_var(--mf-ease-enter)] lg:hidden">
              <DialogPrimitive.Title className="sr-only">{t('menu.title')}</DialogPrimitive.Title>
              <DialogPrimitive.Description className="sr-only">{t('menu.description')}</DialogPrimitive.Description>
              <Sidebar
                active={route}
                board={board}
                snow={snow}
                onNavigate={() => {
                  setMenuOpen(false);
                }}
              />
            </DialogPrimitive.Content>
          </DialogPrimitive.Portal>
        </DialogPrimitive.Root>
      </GlanceProvider>

      <main className="mx-auto w-full max-w-(--mf-content-max) px-4 pt-5 pb-[calc(--spacing(24)+var(--mf-sticky-bottom,0px))] sm:px-6 lg:px-(--mf-gutter) lg:pt-8">
        {DEMO && <DemoBar />}
        {children}
        {route !== 'dashboard' && (
          <SetupReminder
            route={route}
            className={cn(side && (right ? 'lg:right-(--mf-nav-width)' : 'lg:left-(--mf-nav-width)'))}
          />
        )}
      </main>
      {DemoDownload !== null && (
        <Suspense fallback={null}>
          <DemoDownload version={board?.release?.version} />
        </Suspense>
      )}
    </div>
  );
}
