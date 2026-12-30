import { T } from '@/i18n/react';
import { tx, useT } from '@/i18n';
// What's running on the router, as top shows it: each process's user, name,
// share of the processor and memory, in a side sheet opened from Home's CPU
// card and About's Processor card. Shares its live query (processesQueries),
// snapshot model and detail view with the System -> Processes page so the
// router is read one way.
import { Link } from '@tanstack/react-router';
import { ChevronRightIcon, ListIcon, PauseIcon, PlayIcon, SearchIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, type ReactNode, useMemo, useId, useState } from 'react';
import { type Column, DataTable } from '@/components/data-table';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Segmented } from '@/components/ui/segmented';
import { Sheet, SheetContent, SheetDescription, SheetTitle } from '@/components/ui/sheet';
import { Skeleton } from '@/components/ui/skeleton';
import { useProcessesLive } from '@/features/processes/use-processes';
import { isProcessesUnsupported } from '@/lib/api/processes';
import { formatBytes, formatNumber, formatPercent } from '@/lib/format';
import { pageLink } from '@/lib/router';
import { cn, errorMessage } from '@/lib/utils';
import { formatShare, PROCESS_VIEW_OPTIONS, type ProcessRow, type ProcessView, shownRows, summarizeSnapshot } from './model';
import { ProcessDetails, ProcessesFootnote, ProcessesRefreshWarning, ProcessesUnsupportedNote } from './parts';

/** One of the figures above the list: a label over its value. */
function Figure({ label, children }: { label: string; children: ReactNode }): ReactElement {
  return (
    <div className="flex flex-col">
      <dt className="text-xs text-muted-foreground">{label}</dt>
      <dd className="text-base font-semibold tabular">{children}</dd>
    </div>
  );
}

/** The sheet's compact columns: figures sort busiest first, words A to Z; a name opens its row. */
function sheetColumns(opened: ReadonlySet<string>, ids: string, onToggle: (key: string) => void): Column<ProcessRow>[] {
  return [
    {
      label: tx('components', 'processes.column.name'),
      // in line with the names, past the arrows
      header: <span className="pl-6">{tx('components', 'processes.column.name')}</span>,
      cell: (r) => {
        const open = opened.has(r.key);
        const { p } = r;
        return (
          <button
            type="button"
            aria-expanded={open}
            aria-controls={open ? `${ids}-${r.key}` : undefined}
            onClick={() => {
              onToggle(r.key);
            }}
            className="flex w-full min-w-0 cursor-pointer items-center gap-2 py-2 text-left"
          >
            <ChevronRightIcon
              aria-hidden
              className={cn('size-4 shrink-0 text-muted-foreground transition-transform duration-fast', open && 'rotate-90')}
            />
            <span className="flex min-w-0 flex-col">
              <span className="truncate font-medium">{r.name}</span>
              {/* wide: the command line; a phone, which has no User or PID column: those */}
              <span className="hidden truncate text-xs text-muted-foreground sm:block">
                {p.kernel ? (
                  tx('components', 'processes.kernelThread')
                ) : (
                  <span className="font-mono">{p.cmd === '' ? p.name : p.cmd}</span>
                )}
              </span>
              <span className="truncate text-xs text-muted-foreground tabular sm:hidden">
                {p.kernel ? tx('components', 'processes.kernelThread') : p.user} · {p.pid}
              </span>
            </span>
          </button>
        );
      },
      sort: (r) => r.name,
      className: 'w-full max-w-0 py-0',
    },
    {
      label: tx('components', 'processes.column.user'),
      cell: (r) => r.p.user,
      sort: (r) => r.p.user,
      className: 'hidden whitespace-nowrap text-muted-foreground sm:table-cell',
    },
    {
      label: 'PID',
      cell: (r) => r.p.pid,
      sort: (r) => r.p.pid,
      className: 'hidden text-right whitespace-nowrap text-muted-foreground tabular sm:table-cell',
    },
    {
      label: 'CPU',
      // not yet measured: last, with a dash
      cell: (r) =>
        r.cpu === undefined ? (
          <span className="text-muted-foreground">—</span>
        ) : (
          <span className={r.cpu === 0 ? 'text-muted-foreground' : 'font-medium'}>{formatShare(r.cpu)}</span>
        ),
      sort: (r) => r.cpu,
      sortDescFirst: true,
      className: 'text-right whitespace-nowrap tabular',
    },
    {
      label: tx('components', 'processes.column.memory'),
      cell: (r) => (r.p.kernel ? <span className="text-muted-foreground">—</span> : formatBytes(r.p.rss)),
      sort: (r) => r.p.rss,
      sortDescFirst: true,
      className: 'text-right whitespace-nowrap tabular',
    },
  ];
}

function Body({ onClose }: { onClose: () => void }): ReactElement {
  const [paused, setPaused] = useState(false);
  const [view, setView] = useState<ProcessView>('all');
  const [query, setQuery] = useState('');
  const [opened, setOpened] = useState<ReadonlySet<string>>(new Set());
  const { snap, error, refresh } = useProcessesLive(paused);
  const ids = useId();

  const rows = useMemo(() => (snap === undefined ? [] : shownRows(snap.rows, view, query)), [snap, view, query]);
  const summary = useMemo(() => (snap === undefined ? undefined : summarizeSnapshot(snap)), [snap]);
  const columns = useMemo(
    () =>
      sheetColumns(opened, ids, (key) => {
        setOpened((was) => {
          const next = new Set(was);
          if (!next.delete(key)) next.add(key);
          return next;
        });
      }),
    [opened, ids],
  );

  return (
    <>
      <div className="flex flex-col gap-1 border-b px-5 py-4 pr-12">
        <div className="flex flex-wrap items-baseline justify-between gap-2">
          <SheetTitle>{tx('components', 'processes.title')}</SheetTitle>
          <Link
            {...pageLink('processes')}
            onClick={onClose}
            className="inline-flex items-center gap-0.5 text-sm font-medium link"
          >
            {tx('components', 'processesSheet.fullPage')}
            <ChevronRightIcon className="size-4" aria-hidden />
          </Link>
        </div>
        <SheetDescription>{tx('components', 'processes.description')}</SheetDescription>
      </div>

      <div className="flex flex-col gap-3 border-b px-5 py-3">
        {/* the same overall figures as Home's, then top's count */}
        <dl className="flex flex-wrap gap-x-6 gap-y-2">
          <Figure label={tx('components', 'processes.figure.cpu')}>
            {snap?.cpu === undefined ? '—' : formatPercent(snap.cpu)}
          </Figure>
          <Figure label={tx('components', 'processes.figure.memory')}>
            {snap === undefined ? '—' : formatPercent(snap.memory)}
          </Figure>
          <Figure label={tx('components', 'processes.title')}>
            {summary === undefined ? (
              '—'
            ) : (
              <>
                {formatNumber(summary.total)}
                <span className="ml-1.5 hidden text-sm font-normal text-muted-foreground sm:inline">
                  <T
                    ns="components"
                    k="processesSheet.programsKernelThreads"
                    values={{ value: formatNumber(summary.programs), value2: formatNumber(summary.kernel) }}
                  />
                </span>
              </>
            )}
          </Figure>
        </dl>
        {/* wide: one row; a phone: the kind and Pause, then the search under them */}
        <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2">
          <Segmented label={tx('components', 'processes.show')} value={view} options={PROCESS_VIEW_OPTIONS} onChange={setView} />
          <div className="flex items-center gap-3 sm:order-last">
            <span aria-live="polite" className="text-sm text-muted-foreground">
              {paused ? tx('components', 'processes.paused') : ''}
            </span>
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={snap === undefined}
              onClick={() => {
                setPaused((p) => !p);
              }}
            >
              {paused ? <PlayIcon aria-hidden /> : <PauseIcon aria-hidden />}
              {paused ? tx('components', 'processes.resume') : tx('components', 'processes.pause')}
            </Button>
          </div>
          <div className="relative w-full sm:w-auto sm:min-w-40 sm:flex-1">
            <SearchIcon
              className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-muted-foreground"
              aria-hidden
            />
            <Input
              type="search"
              value={query}
              placeholder={tx('components', 'processes.find.placeholder')}
              aria-label={tx('components', 'processes.find.label')}
              className="pl-9"
              onChange={(e) => {
                setQuery(e.target.value);
              }}
            />
          </div>
        </div>
        {error !== undefined && snap !== undefined && <ProcessesRefreshWarning error={error} />}
      </div>

      <div className="flex-1 overflow-y-auto">
        {snap === undefined ? (
          error === undefined ? (
            <div role="status" className="flex flex-col gap-3 px-5 py-4">
              <span className="sr-only">{tx('components', 'processes.reading')}</span>
              {Array.from({ length: 8 }, (_, i) => (
                <Skeleton key={i} className="h-9" />
              ))}
            </div>
          ) : isProcessesUnsupported(error) ? (
            <ProcessesUnsupportedNote className="px-5 py-4" />
          ) : (
            <Note
              tone="destructive"
              icon={<TriangleAlertIcon />}
              title={tx('components', 'processes.readFailed')}
              className="px-5 py-4"
            >
              {errorMessage(error)}
              <Button variant="outline" size="sm" onClick={refresh} className="mt-2 flex">
                {tx('common', 'tryAgain')}
              </Button>
            </Note>
          )
        ) : (
          <DataTable
            label={tx('components', 'processes.title')}
            columns={columns}
            rows={rows}
            rowKey={(r) => r.key}
            empty={tx('components', 'processes.noMatch')}
            initialSort={{ id: 'CPU', desc: true }}
            framed={false}
            cards={false}
            stickyHeader
            rowProps={(r) => (opened.has(r.key) ? { className: 'bg-muted/50 hover:bg-muted/50' } : {})}
            detail={(r) => opened.has(r.key) && <ProcessDetails row={r} snap={snap} id={`${ids}-${r.key}`} />}
            // an opened row's details share its shade
            className="[&_tr:has(>td>[data-details])]:bg-muted/50"
          />
        )}
      </div>

      {snap !== undefined && <ProcessesFootnote cores={snap.cores} className="border-t px-5 py-3" />}
    </>
  );
}

/** The process list in a side sheet; mounted (and reading the router) only while open. */
export function ProcessesSheet({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }): ReactElement {
  return (
    <Sheet open={open} onOpenChange={onOpenChange}>
      <SheetContent className="sm:max-w-3xl">
        {open && (
          <Body
            onClose={() => {
              onOpenChange(false);
            }}
          />
        )}
      </SheetContent>
    </Sheet>
  );
}

/**
 * Opens the process list: a link-like "Processes ›" in a Home widget's
 * heading, or an outline button in a page card's.
 */
export function ProcessesButton({ look }: { look: 'widget' | 'card' }): ReactElement {
  const t = useT('components');
  const [open, setOpen] = useState(false);
  const show = (): void => {
    setOpen(true);
  };
  return (
    <>
      {look === 'widget' ? (
        <button
          type="button"
          onClick={show}
          className="inline-flex min-h-6 cursor-pointer items-center gap-0.5 text-sm font-medium link"
        >
          {t('processes.title')}
          <ChevronRightIcon className="size-4" aria-hidden="true" />
        </button>
      ) : (
        <Button type="button" variant="outline" size="sm" onClick={show}>
          <ListIcon aria-hidden />
          {t('processes.title')}
        </Button>
      )}
      <ProcessesSheet open={open} onOpenChange={setOpen} />
    </>
  );
}
