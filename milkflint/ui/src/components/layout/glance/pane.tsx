// What MilkGlance's panes are made of: the frame, a device with its addresses,
// and the way on to the page.
import { ChevronRightIcon, XIcon } from 'lucide-react';
import type { ReactElement, ReactNode, Ref } from 'react';
import { Link } from '@tanstack/react-router';
import { SignalBars } from '@/components/charts/signal-bars';
import { CopyValue } from '@/components/copy-button';
import { deviceLabel } from '@/features/clients/model';
import { tx, useT } from '@/i18n';
import { pageLink, type Route } from '@/lib/router';
import { cn } from '@/lib/utils';
import type { PaneDevice } from './model';

/** The point on a glass's edge that says what it belongs to. */
export function Arrow({ className }: { className: string }): ReactElement {
  return (
    <svg className={cn('mf-glance-arrow', className)} viewBox="0 0 18 9" aria-hidden="true">
      <path d="M0 9 7.6 1.4Q9 0 10.4 1.4L18 9Z" />
      <path d="M0 9 7.6 1.4Q9 0 10.4 1.4L18 9" />
    </svg>
  );
}

/** A pane's frame, over the panel's right half; as a card, down to the figure it points at. */
export function Pane({
  id,
  title,
  card,
  onClose,
  children,
  ref,
}: {
  id: string;
  title: string;
  card: boolean;
  onClose: () => void;
  children: ReactNode;
  ref: Ref<HTMLElement>;
}): ReactElement {
  return (
    <section
      ref={ref}
      id={id}
      tabIndex={-1}
      aria-label={title}
      data-slot="glance-pane"
      className={cn('mf-glance-pane mf-glass isolate flex flex-col rounded-lg text-card-foreground', card && 'mf-glance-card')}
    >
      <header className="flex min-h-11 shrink-0 items-center justify-between gap-2 pl-4">
        <h2 className="text-sm font-semibold">{title}</h2>
        <button
          type="button"
          onClick={onClose}
          aria-label={tx('common', 'close')}
          className="mr-1 grid size-9 cursor-pointer place-items-center rounded-full text-muted-foreground hover:bg-accent hover:text-foreground"
        >
          <XIcon aria-hidden className="size-4" />
        </button>
      </header>
      {children}
      {card && <Arrow className="mf-glance-tip" />}
    </section>
  );
}

/** A pane's way on to its page. */
export function ViewMore({ to, navigate }: { to: Route; navigate: () => void }): ReactElement {
  const t = useT('shell');
  return (
    <div className="mf-glance-more shrink-0 px-4 py-3">
      <Link
        {...pageLink(to)}
        onClick={navigate}
        className="flex min-h-10 items-center justify-center gap-1 rounded-md border bg-accent text-sm font-medium transition-colors duration-fast hover:border-input pointer-coarse:min-h-11"
      >
        {t('glance.more')}
        <ChevronRightIcon aria-hidden className="size-4 text-muted-foreground" />
      </Link>
    </div>
  );
}

/** One device: its name, its signal on the Wi-Fi, and its addresses, each copied with a click. */
export function DeviceEntry({ device: { name, ip, mac, signal } }: { device: PaneDevice }): ReactElement {
  return (
    <li className="py-1.5">
      <div className="flex items-center justify-between gap-3">
        <span className="min-w-0 truncate text-sm font-medium" title={name}>
          {deviceLabel(name)}
        </span>
        {signal !== undefined && (
          <span className="flex shrink-0 items-center gap-1.5 text-xs text-muted-foreground tabular">
            <SignalBars dbm={signal} />
            {tx('components', 'signal.dbm', { dbm: String(signal) })}
          </span>
        )}
      </div>
      <div className="-mx-1.5 flex flex-wrap justify-between gap-x-1">
        {ip !== undefined && <CopyValue value={ip} label={`IP ${ip}`} />}
        {mac !== undefined && <CopyValue value={mac} label={`MAC ${mac}`} />}
      </div>
    </li>
  );
}

/** A figure and what it is, copied with a click unless there's nothing to copy. */
export function Fact({ label, value, copy = true }: { label: string; value: string; copy?: boolean }): ReactElement {
  return (
    <div className="flex min-h-7 items-center justify-between gap-3 text-xs pointer-coarse:min-h-11">
      <dt className="shrink-0 text-muted-foreground">{label}</dt>
      <dd className="-mr-1.5 min-w-0">
        {copy ? <CopyValue value={value} label={`${label} ${value}`} /> : <span className="mr-1.5 wrap-anywhere">{value}</span>}
      </dd>
    </div>
  );
}
