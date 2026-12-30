import { tx } from '@/i18n/core';
// Pieces the page's cards share: a block's mark, a line of state, networks
// to pick, and a link to the tailnet's admin console.
import { CheckIcon, CircleCheckIcon, ClockIcon, ExternalLinkIcon, type LucideIcon, TriangleAlertIcon } from 'lucide-react';
import type { ReactElement, ReactNode } from 'react';
import { CopyButton } from '@/components/copy-button';
import { cn } from '@/lib/utils';
import type { BrickState } from './bricks/brick';
import type { HomeNetwork } from './model';

/** A block's icon on a building brick, seen from the side: filled when the block is on. */
export function BrickMark({ icon: Icon, on }: { icon: LucideIcon; on: boolean }): ReactElement {
  const stud = cn('h-1 w-2 rounded-t-sm transition-colors duration-base', on ? 'bg-primary' : 'bg-input');
  return (
    <span className="flex shrink-0 flex-col items-center" aria-hidden="true">
      <span className="flex gap-1.5">
        <span className={stud} />
        <span className={stud} />
      </span>
      <span
        className={cn(
          'flex h-8 w-10 items-center justify-center rounded-sm transition-colors duration-base',
          on ? 'bg-primary text-primary-foreground' : 'bg-muted text-muted-foreground',
        )}
      >
        <Icon className="size-4" />
      </span>
    </span>
  );
}

const marks = {
  ok: { icon: CircleCheckIcon, className: 'text-success' },
  wait: { icon: ClockIcon, className: 'text-info' },
  problem: { icon: TriangleAlertIcon, className: 'text-warning' },
} as const;

/** How a block is doing, with what to do about it after it. */
export function StateLine({ state, children }: { state: BrickState; children?: ReactNode }): ReactElement {
  const { icon: Icon, className } = marks[state.tone];
  return (
    <div className="flex items-start gap-2 text-sm">
      <Icon className={cn('mt-0.5 size-4 shrink-0', className)} aria-hidden="true" />
      <p className="min-w-0 [overflow-wrap:anywhere]">
        {state.text} {children}
      </p>
    </div>
  );
}

/** A page elsewhere, in a tab of its own. */
export function OutLink({ href, children }: { href: string; children: ReactNode }): ReactElement {
  return (
    <a
      href={href}
      target="_blank"
      rel="noreferrer noopener"
      className="inline-flex items-center gap-1 font-medium link underline-offset-4"
    >
      {children}
      <ExternalLinkIcon className="size-3.5 shrink-0" aria-hidden="true" />
      <span className="sr-only">{tx('tailscale', 'parts.opensInANewTab')}</span>
    </a>
  );
}

/** Something to copy, in the typeface it's typed in. */
export function Copyable({ value, label }: { value: string; label: string }): ReactElement {
  return (
    <span className="inline-flex max-w-full items-center gap-1">
      <span className="min-w-0 font-mono text-xs break-all">{value}</span>
      <CopyButton value={value} label={label} size="sm" />
    </span>
  );
}

/** The router's networks, each on or off. */
export function NetworkPicks({
  label,
  networks,
  value,
  onChange,
  error,
}: {
  label: string;
  networks: readonly HomeNetwork[];
  value: readonly string[];
  onChange: (names: string[]) => void;
  error?: string | undefined;
}): ReactElement {
  return (
    <div className="flex flex-col gap-1.5">
      <p className="text-sm font-medium" aria-hidden="true">
        {label}
      </p>
      <div role="group" aria-label={label} className="flex flex-wrap gap-2">
        {networks.map((n) => {
          const on = value.includes(n.id);
          return (
            <button
              key={n.id}
              type="button"
              aria-pressed={on}
              onClick={() => {
                onChange(networks.filter((x) => (x.id === n.id ? !on : value.includes(x.id))).map((x) => x.id));
              }}
              className={cn(
                'inline-flex min-h-8 max-w-full cursor-pointer items-center gap-1.5 rounded-md border px-2.5 py-1 text-left text-sm transition-colors duration-fast',
                on ? 'border-primary bg-primary/5 font-medium' : 'border-rule text-muted-foreground hover:bg-accent',
              )}
            >
              <span
                aria-hidden="true"
                className={cn(
                  'flex size-4 shrink-0 items-center justify-center rounded-sm border',
                  on ? 'border-primary bg-primary text-primary-foreground' : 'border-input',
                )}
              >
                {on && <CheckIcon className="size-3" />}
              </span>
              <span className="min-w-0 truncate">{n.label}</span>
            </button>
          );
        })}
      </div>
      {error !== undefined && (
        <p role="alert" className="text-xs font-medium text-destructive">
          {error}
        </p>
      )}
    </div>
  );
}
