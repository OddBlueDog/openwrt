import {
  type ComponentProps,
  type ComponentType,
  createContext,
  lazy,
  type ReactElement,
  type ReactNode,
  Suspense,
  use,
  useCallback,
  useId,
  useLayoutEffect,
  useRef,
  useState,
} from 'react';
import { Dialog, DialogContent, DialogDescription, DialogTitle, DialogTrigger } from '@/components/ui/dialog';
import { useT } from '@/i18n';
import { cn } from '@/lib/utils';
import { Mark } from './mark';
import { glassFrost, glassOpacity, glassStyle } from './opacity';
import { Arrow } from './pane';
import { aim, swallow } from './pour';
import { useOverview } from './queries';
import { usePanes } from './use-panes';
import './glass.css';

const load = () => import('./panel');
const Later = lazy(load);
type PanelType = ComponentType<ComponentProps<typeof Later>>;
/** The panel once it's loaded: drawn with the glass, so both start together (`lazy` always comes a moment after). */
let loaded: PanelType | undefined;
const preload = (): void => {
  void load().then((m) => {
    loaded = m.default;
  });
};
const Glance = createContext<
  (ReturnType<typeof useOverview> & { active: string | undefined; select: (id?: string) => void }) | null
>(null);

export function GlanceProvider({ children }: { children: ReactNode }): ReactElement {
  const [active, select] = useState<string>();
  const live = useOverview(active !== undefined);
  return <Glance value={{ ...live, active, select }}>{children}</Glance>;
}

const dot = { good: 'bg-success', warning: 'bg-warning', bad: 'bg-destructive', unknown: 'bg-muted-foreground' };

/** Says when what's beside it is on the page. */
function Arrived({ then }: { then: () => void }): null {
  useLayoutEffect(then, [then]);
  return null;
}

export function GlanceButton({
  children,
  onNavigate,
}: {
  children: ReactElement;
  onNavigate?: (() => void) | undefined;
}): ReactElement {
  const id = useId();
  const glance = use(Glance);
  const t = useT('shell');
  const open = glance?.active === id;
  const panes = usePanes(open);
  const opacity = glassOpacity.use();
  const frosted = glassFrost.use();
  const [tuning, tune] = useState(false);
  // one for as long as it's open: another would start afresh
  const [Panel, setPanel] = useState<PanelType>(() => Later);
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const since = useRef(0);
  const pour = useCallback(() => {
    const logo = trigger.current?.querySelector('svg');
    if (panel.current && logo) aim(panel.current, logo, performance.now() - since.current);
  }, []);
  const opened = useCallback(
    (node: HTMLDivElement | null) => {
      panel.current = node;
      since.current = performance.now();
      pour();
    },
    [pour],
  );
  if (!glance) return children;
  const { summary, select, refresh } = glance;
  const headline = t(`glance.${summary.headline}`);
  const name = t('glance.title');
  const label = name + ' · ' + headline;
  const close = (): void => {
    since.current = performance.now();
    pour();
    const logo = trigger.current?.querySelector('svg');
    if (logo) swallow(logo);
    panes.close();
    select();
  };
  return (
    <Dialog
      // the page behind stays in use: it scrolls, and a click there closes this and does what it does.
      // Over the phone's menu, which locks the page itself, only a dialog that does the same can scroll
      modal={onNavigate !== undefined}
      open={open}
      onOpenChange={(show) => {
        if (!show) {
          close();
          return;
        }
        setPanel(() => loaded ?? Later);
        tune(false);
        select(id);
        refresh();
      }}
    >
      <DialogTrigger
        ref={trigger}
        data-slot="glance-trigger"
        data-health={summary.health}
        title={open ? undefined : label}
        aria-label={label}
        onPointerEnter={preload}
        onFocus={preload}
        className="relative -my-1.5 flex size-11 shrink-0 cursor-pointer items-center justify-center rounded-lg hover:bg-sidebar-accent"
      >
        {children}
        <span
          aria-hidden="true"
          className={cn(
            'absolute right-1.5 bottom-1.5 size-2.5 rounded-full ring-2 ring-sidebar transition-colors duration-base',
            dot[summary.health],
          )}
        />
      </DialogTrigger>
      <DialogContent
        ref={opened}
        className="mf-glance mf-glass block max-w-[calc(100%-1rem)] translate-x-0 translate-y-0 border-0 p-0 text-card-foreground shadow-none data-[state=open]:animate-none sm:max-w-[25rem] lg:max-w-[46rem]"
        style={glassStyle(opacity)}
        data-frost={frosted ? undefined : 'off'}
        overlayClassName="bg-transparent"
        showClose={false}
        // out of the settings and the details first, then out of the panel
        onEscapeKeyDown={(e) => {
          if (!tuning && panes.open === undefined) return;
          e.preventDefault();
          if (tuning) {
            panel.current?.querySelector<HTMLElement>('.mf-glance-settings')?.focus();
            tune(false);
          } else panes.close();
        }}
        // the page's own scrollbar isn't a click elsewhere
        onPointerDownOutside={(e) => {
          if (e.detail.originalEvent.target === document.documentElement) e.preventDefault();
        }}
      >
        <DialogTitle className="sr-only">{name}</DialogTitle>
        <DialogDescription className="sr-only">{headline}</DialogDescription>
        <div className="mf-glance-content overflow-x-hidden overflow-y-auto rounded-[inherit]">
          <Suspense fallback={<p className="p-5">{t('glance.checking')}</p>}>
            <Panel
              summary={summary}
              headline={headline}
              refresh={refresh}
              navigate={() => {
                close();
                onNavigate?.();
              }}
              panes={panes}
              tuning={tuning}
              tune={tune}
            />
            <Arrived then={pour} />
          </Suspense>
        </div>
        <Arrow className="mf-glance-point" />
        <Mark className="mf-glance-flyer" />
      </DialogContent>
    </Dialog>
  );
}
