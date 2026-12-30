import { tx } from '@/i18n/core';
// Rarely changed settings, folded away under "More settings".
import { ChevronDownIcon } from 'lucide-react';
import { type ReactElement, type ReactNode, useId, useState } from 'react';
import { cn } from '@/lib/utils';

export type Disclosure = readonly [open: boolean, setOpen: (open: boolean) => void];

/**
 * Rarely changed settings, folded away under "More settings"; `summary`
 * says which of them aren't at their usual value, so nothing unusual hides
 * behind the fold, and `forceOpen` (a field inside needs fixing) opens it.
 * In a card its rows (which pad themselves) get a line between them; in a
 * sheet (`layout="stacked"`) its fields are spaced like the sheet's others.
 */
export function MoreSettings({
  title = tx('components', 'moreSettings.title'),
  summary,
  forceOpen = false,
  disclosure,
  layout = 'row',
  className,
  children,
}: {
  /** what the fold holds, when it isn't the usual "More settings" */
  title?: string;
  summary: string | undefined;
  forceOpen?: boolean;
  /** Let a shortcut elsewhere on the page open this panel. */
  disclosure?: Disclosure | undefined;
  /** 'row' around a settings card's rows (the default), 'stacked' around a sheet's fields. */
  layout?: 'row' | 'stacked';
  /** Where it sits in its parent (a grid cell, the foot of a card) */
  className?: string;
  children: ReactNode;
}): ReactElement {
  const local = useState(false);
  const [chosen, setOpen] = disclosure ?? local;
  const open = chosen || forceOpen;
  const panel = useId();
  return (
    <div className={cn('border-t', className)}>
      <button
        type="button"
        aria-expanded={open}
        aria-controls={panel}
        onClick={() => {
          setOpen(!chosen);
        }}
        className="flex min-h-11 w-full cursor-pointer items-center gap-2 rounded-sm py-2 text-left text-sm font-medium hover:text-primary"
      >
        <ChevronDownIcon
          className={cn('size-4 shrink-0 text-muted-foreground transition-transform duration-fast', open && 'rotate-180')}
          aria-hidden
        />
        {title}
        {summary !== undefined && (
          <span className="min-w-0 flex-1 text-right text-xs font-normal text-pretty text-muted-foreground">{summary}</span>
        )}
      </button>
      <div id={panel} hidden={!open} className={layout === 'stacked' ? 'flex flex-col gap-5 pt-3 pb-1' : 'divide-y border-t'}>
        {children}
      </div>
    </div>
  );
}
