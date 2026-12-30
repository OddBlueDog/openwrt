import { tx } from '@/i18n/core';
// The DNS pages' top lists (AdGuard Home's figures, Filtered Milk's on
// Home): each name and its count over a bar against the first's, side by
// side where there's room. On a page the first five until asked for the
// rest; in a Home widget every row given, the ones that don't fit going
// (fit.ts), so the two read alike.
import { type ReactElement, type ReactNode, useState } from 'react';
import { Button } from '@/components/ui/button';
import { deviceLabel } from '@/features/clients/model';
import { formatNumber } from '@/lib/format';
import { cn } from '@/lib/utils';

/** Rows shown before "Show all". */
const SHORT = 5;

/** The lists, side by side: in a widget from a narrower width, as it has less room. */
export function RankedLists({ widget, children }: { widget: boolean; children: ReactNode }): ReactElement {
  return (
    <div className="@container">
      <div className={cn('grid gap-6 @3xl:gap-8', widget ? '@lg:grid-cols-3' : '@3xl:grid-cols-3')}>{children}</div>
    </div>
  );
}

/** A top list: each name and its count over a bar against the first's, the first five until asked for the rest. */
export function Ranked({
  title,
  rows,
  color,
  empty,
  nameOf,
  widget,
}: {
  title: string;
  rows: readonly { name: string; count: number }[];
  /** the bar's colour: the chart's for what it counts */
  color: string;
  empty: string;
  /** for devices: the name the router knows an address by */
  nameOf?: (address: string) => string | undefined;
  /** on Home: every row, the ones that don't fit going last first (the same row of each list together) */
  widget: boolean;
}): ReactElement {
  const [all, setAll] = useState(false);
  const top = Math.max(1, rows[0]?.count ?? 1);
  const shown = all || widget ? rows : rows.slice(0, SHORT);
  return (
    <section className="flex min-w-0 flex-col gap-2" aria-label={title}>
      <h3 className="text-sm font-medium">{title}</h3>
      {rows.length === 0 ? (
        <p className="text-sm text-muted-foreground">{empty}</p>
      ) : (
        <ol className="flex flex-col gap-3">
          {shown.map((r, i) => {
            const name = nameOf?.(r.name);
            return (
              // the first row stays; the rest go from the last (the higher rank first), a row of each list at a time
              <li key={r.name} className="flex flex-col gap-1.5" data-fit={widget && i > 0 ? String(i) : undefined}>
                <span className="flex items-baseline justify-between gap-3 text-sm">
                  {nameOf === undefined ? (
                    <span className="min-w-0 truncate" title={r.name}>
                      {r.name}
                    </span>
                  ) : (
                    <span className="flex min-w-0 flex-col gap-0.5">
                      <span className={cn('truncate', name === undefined && 'text-muted-foreground')}>{deviceLabel(name)}</span>
                      <span className="font-mono text-xs break-all text-muted-foreground">{r.name}</span>
                    </span>
                  )}
                  <span className="shrink-0 text-muted-foreground tabular">
                    {formatNumber(r.count)}
                    <span className="sr-only"> {tx('components', 'rankedList.lookups')}</span>
                  </span>
                </span>
                <span className="h-1 overflow-hidden rounded-full bg-muted" aria-hidden="true">
                  <span
                    className={cn('block h-full rounded-full', color)}
                    style={{ width: `${String((r.count / top) * 100)}%` }}
                  />
                </span>
              </li>
            );
          })}
        </ol>
      )}
      {!widget && rows.length > SHORT && (
        <Button
          variant="link"
          size="sm"
          className="h-auto self-start px-0"
          aria-expanded={all}
          onClick={() => {
            setAll((x) => !x);
          }}
        >
          {all
            ? tx('components', 'rankedList.showTheFirstFive')
            : tx('components', 'rankedList.showAll', { length: String(rows.length) })}
        </Button>
      )}
    </section>
  );
}
