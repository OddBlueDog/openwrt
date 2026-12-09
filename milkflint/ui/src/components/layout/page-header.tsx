import type { ReactElement, ReactNode } from 'react';
import { AskButton, AskPanel } from '@/components/on-request';
import { shown, useAsk, useOnRequest } from '@/lib/presentation';
import { cn } from '@/lib/utils';

export function PageHeader({
  title,
  mark,
  tag,
  description,
  status,
  actions,
}: {
  title: string;
  /** Decoration after the title, on its line and at its size (Filtered Milk's drop): hidden from screen readers. */
  mark?: ReactNode;
  /** A tag beside the title (Alpha): under it on a phone, where there isn't room, rather than squeezing it. */
  tag?: ReactNode;
  /** What the page is for: behind a "?" when the theme keeps explanations on request. */
  description?: ReactNode;
  /** Live state about the page (a device, the router): shown in every theme. */
  status?: ReactNode;
  actions?: ReactNode;
}): ReactElement {
  const onRequest = useOnRequest() && description !== undefined;
  const ask = useAsk();
  return (
    <header className="flex flex-wrap items-start justify-between gap-x-6 gap-y-3 pb-6">
      <div className="min-w-0">
        <div className={cn('flex items-center gap-2.5', tag !== undefined && 'flex-wrap gap-y-1')}>
          <h1 className="text-2xl font-semibold tracking-tight text-balance">
            {title}
            {mark}
          </h1>
          {onRequest && <AskButton about={title} open={ask.open} onToggle={ask.toggle} controls={ask.panelId} />}
          {tag}
        </div>
        {description !== undefined && !onRequest && (
          <p className="mt-1 max-w-prose text-sm text-muted-foreground">{description}</p>
        )}
        {shown(status) && <div className="mt-1 max-w-prose text-sm text-muted-foreground">{status}</div>}
        {onRequest && (
          <AskPanel id={ask.panelId} open={ask.open} className="mt-2 text-sm">
            {description}
          </AskPanel>
        )}
      </div>
      {/* top right beside the title, below it on a phone */}
      {actions !== undefined && <div className="flex max-w-full shrink-0 flex-wrap items-center gap-2">{actions}</div>}
    </header>
  );
}
