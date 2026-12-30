import { type KeyboardEvent, type ReactElement, type ReactNode, useRef } from 'react';
import { cn } from '@/lib/utils';

export interface TabItem<T extends string> {
  id: T;
  label: ReactNode;
  /** A second line with the current setting, separate from the tab's name. */
  summary?: { icon: ReactNode; text: string };
}

/**
 * Tabs as an underlined row or a row of summaries. The selected tab is in
 * the tab order, the arrow keys (and Home, End) move between tabs and select
 * them. Pair each tab with a TabPanel of the same id and prefix.
 */
export function Tabs<T extends string>({
  label,
  prefix,
  items,
  value,
  onChange,
  className,
}: {
  /** What the tabs choose between, for screen readers. */
  label: string;
  /** Unique on the page: the tabs' and panels' ids start with it. */
  prefix: string;
  items: readonly TabItem<T>[];
  value: T;
  onChange: (id: T) => void;
  className?: string;
}): ReactElement {
  const refs = useRef(new Map<T, HTMLButtonElement>());
  const summaries = items.some((item) => item.summary !== undefined);
  const move = (e: KeyboardEvent<HTMLButtonElement>, index: number): void => {
    const last = items.length - 1;
    const to =
      e.key === 'ArrowRight'
        ? index === last
          ? 0
          : index + 1
        : e.key === 'ArrowLeft'
          ? index === 0
            ? last
            : index - 1
          : e.key === 'Home'
            ? 0
            : e.key === 'End'
              ? last
              : undefined;
    const next = to === undefined ? undefined : items[to];
    if (next === undefined) return;
    e.preventDefault();
    onChange(next.id);
    refs.current.get(next.id)?.focus();
  };
  return (
    <div
      role="tablist"
      aria-label={label}
      className={cn(
        'w-full',
        summaries ? 'grid auto-cols-fr grid-flow-col gap-1.5 sm:gap-2' : 'flex gap-6 overflow-x-auto border-b',
        className,
      )}
    >
      {items.map((t, i) => (
        <button
          key={t.id}
          ref={(el) => {
            if (el === null) refs.current.delete(t.id);
            else refs.current.set(t.id, el);
          }}
          id={`${prefix}-tab-${t.id}`}
          type="button"
          role="tab"
          aria-selected={value === t.id}
          aria-controls={`${prefix}-panel-${t.id}`}
          aria-describedby={t.summary === undefined ? undefined : `${prefix}-summary-${t.id}`}
          tabIndex={value === t.id ? 0 : -1}
          onClick={() => {
            onChange(t.id);
          }}
          onKeyDown={(e) => {
            move(e, i);
          }}
          className={cn(
            'cursor-pointer text-sm transition-colors duration-fast',
            summaries
              ? 'relative flex min-w-0 flex-col items-center justify-center gap-1 rounded-lg border bg-card px-1 py-2 text-xs font-medium hover:border-primary/60 aria-selected:border-primary aria-selected:ring-1 aria-selected:ring-primary sm:flex-row sm:justify-start sm:gap-2 sm:px-2.5 sm:py-2.5 sm:text-left sm:text-sm'
              : '-mb-px shrink-0 border-b-2 pb-2.5 whitespace-nowrap',
            !summaries &&
              (value === t.id
                ? 'border-primary font-medium text-foreground'
                : 'border-transparent text-muted-foreground hover:text-foreground'),
          )}
        >
          {t.summary === undefined ? (
            t.label
          ) : (
            <>
              {t.summary.icon}
              <span className="flex w-full min-w-0 flex-col gap-0.5 wrap-anywhere">
                {t.label}
                <span
                  id={`${prefix}-summary-${t.id}`}
                  aria-hidden="true"
                  title={t.summary.text}
                  className="truncate text-xs font-normal text-muted-foreground tabular first-letter:uppercase"
                >
                  {t.summary.text}
                </span>
              </span>
            </>
          )}
        </button>
      ))}
    </div>
  );
}

/** A tab's content. It stays mounted while hidden, so edits on it survive a look at another tab. */
export function TabPanel({
  prefix,
  id,
  value,
  children,
  className,
}: {
  prefix: string;
  id: string;
  value: string;
  children: ReactNode;
  className?: string;
}): ReactElement {
  return (
    <div
      id={`${prefix}-panel-${id}`}
      role="tabpanel"
      aria-labelledby={`${prefix}-tab-${id}`}
      hidden={value !== id}
      className={className}
    >
      {children}
    </div>
  );
}
