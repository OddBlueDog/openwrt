// System -> Processes: full-page process monitor and signal controls, matching
// and extending LuCI's Status -> Processes. Shares the live milkflint.processes
// query, snapshot diffing and detail components with ProcessesSheet so the
// router is read one way.
import { ChevronRightIcon, PauseIcon, PlayIcon, RefreshCwIcon, SearchIcon } from 'lucide-react';
import { type ReactElement, useCallback, useId, useMemo, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { type Column, DataTable } from '@/components/data-table';
import { Freshness } from '@/components/freshness';
import { PageHeader } from '@/components/layout/page-header';
import { Answer, AnswerCell, Figure } from '@/components/page-kit';
import { FormSkeleton, LoadError } from '@/components/page-states';
import {
  canSignalProcess,
  formatShare,
  needsSignalConfirmation,
  PROCESS_STATE_OPTIONS,
  PROCESS_VIEW_OPTIONS,
  type ProcessRow,
  type ProcessStateFilter,
  type ProcessView,
  shownRows,
  SIGNAL_INFO,
  stateShort,
  summarizeSnapshot,
} from '@/components/processes/model';
import {
  type PendingSignal,
  ProcessDetails,
  ProcessesFootnote,
  ProcessesRefreshWarning,
  ProcessesUnsupportedNote,
  ProcessSignalActions,
  ProcessStateBadge,
  SignalConfirmDialog,
  type SignalPrompt,
} from '@/components/processes/parts';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Segmented } from '@/components/ui/segmented';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import type { ApplyState } from '@/hooks/use-apply';
import { isProcessesUnsupported, type ProcessSignal } from '@/lib/api/processes';
import { formatBytes, formatDuration, formatNumber, formatPercent } from '@/lib/format';
import { cn, errorMessage } from '@/lib/utils';
import { useSendProcessSignal } from './queries';
import { useProcessesLive } from './use-processes';

const TITLE = 'Processes';
const DESCRIPTION = 'Every program and kernel thread running on the router, with live CPU, memory and signal controls.';

function isStateFilter(value: string): value is ProcessStateFilter {
  return PROCESS_STATE_OPTIONS.some((o) => o.value === value);
}

export function ProcessesPage(): ReactElement {
  const [paused, setPaused] = useState(false);
  const [view, setView] = useState<ProcessView>('all');
  const [stateFilter, setStateFilter] = useState<ProcessStateFilter>('all');
  const [query, setQuery] = useState('');
  const [opened, setOpened] = useState<ReadonlySet<string>>(new Set());
  const [status, setStatus] = useState<ApplyState>({ phase: 'idle' });
  const [pending, setPending] = useState<PendingSignal>();
  const [prompt, setPrompt] = useState<SignalPrompt>();
  const ids = useId();

  const { snap, error, fetching, at, next, refresh } = useProcessesLive(paused);
  const { mutateAsync: sendSignal } = useSendProcessSignal();

  const toggleRow = useCallback((key: string): void => {
    setOpened((was) => {
      const nextSet = new Set(was);
      if (!nextSet.delete(key)) nextSet.add(key);
      return nextSet;
    });
  }, []);

  const deliver = useCallback(
    async ({ row, signal }: SignalPrompt): Promise<void> => {
      const meta = SIGNAL_INFO[signal];
      setPrompt(undefined);
      setPending({ pid: row.p.pid, signal });
      setStatus({ phase: 'applying' });
      try {
        await sendSignal({ pid: row.p.pid, signal, start: row.p.start });
        setStatus({
          phase: 'done',
          nothingChanged: false,
          title: `Sent ${meta.unix} to ${row.name} (PID ${String(row.p.pid)})`,
        });
      } catch (err) {
        const msg = isProcessesUnsupported(err)
          ? 'This firmware cannot send process signals yet: upgrade to a newer MilkFlint.'
          : errorMessage(err);
        setStatus({
          phase: 'failed',
          title: `Couldn’t send ${meta.unix} to ${row.name}`,
          message: msg,
        });
      } finally {
        setPending(undefined);
      }
    },
    [sendSignal],
  );

  const requestSignal = useCallback(
    (row: ProcessRow, signal: ProcessSignal): void => {
      if (needsSignalConfirmation(row.p, row.name, signal)) {
        setPrompt({ row, signal });
      } else {
        void deliver({ row, signal });
      }
    },
    [deliver],
  );

  const rows = useMemo(
    () => (snap === undefined ? [] : shownRows(snap.rows, view, query, stateFilter)),
    [snap, view, query, stateFilter],
  );
  const summary = useMemo(() => (snap === undefined ? undefined : summarizeSnapshot(snap)), [snap]);

  const columns = useMemo(
    (): readonly Column<ProcessRow>[] => [
      {
        label: 'PID',
        cell: (r) => r.p.pid,
        sort: (r) => r.p.pid,
        sortLabel: 'Process ID',
        className: 'w-16 text-right whitespace-nowrap text-muted-foreground tabular',
      },
      {
        label: 'Process',
        header: <span className="pl-6">Process</span>,
        cell: (r) => {
          const open = opened.has(r.key);
          const { p } = r;
          return (
            <button
              type="button"
              aria-expanded={open}
              aria-controls={open ? `${ids}-${r.key}` : undefined}
              onClick={() => {
                toggleRow(r.key);
              }}
              className="flex w-full min-w-0 cursor-pointer items-center gap-2 py-1.5 text-left"
            >
              <ChevronRightIcon
                aria-hidden
                className={cn('size-4 shrink-0 text-muted-foreground transition-transform duration-fast', open && 'rotate-90')}
              />
              <span className="flex min-w-0 flex-col">
                <span className="truncate font-medium">{r.name}</span>
                <span className="truncate text-xs text-muted-foreground">
                  {p.kernel ? 'Kernel thread' : <span className="font-mono">{p.cmd === '' ? p.name : p.cmd}</span>}
                </span>
              </span>
            </button>
          );
        },
        sort: (r) => r.name,
        sortLabel: 'Process name',
        className: 'w-full max-w-0 py-0',
      },
      {
        label: 'Owner',
        cell: (r) => r.p.user,
        sort: (r) => r.p.user,
        className: 'whitespace-nowrap text-muted-foreground',
      },
      {
        label: 'State',
        cell: (r) => <ProcessStateBadge state={r.p.state} />,
        sort: (r) => stateShort(r.p.state),
        className: 'whitespace-nowrap',
      },
      {
        label: 'CPU',
        cell: (r) =>
          r.cpu === undefined ? (
            <span className="text-muted-foreground">—</span>
          ) : (
            <span className={r.cpu === 0 ? 'text-muted-foreground' : 'font-medium'}>{formatShare(r.cpu)}</span>
          ),
        sort: (r) => r.cpu,
        sortDescFirst: true,
        sortLabel: 'Highest CPU first',
        className: 'text-right whitespace-nowrap tabular',
      },
      {
        label: 'Memory',
        cell: (r) =>
          r.p.kernel ? (
            <span className="text-muted-foreground">—</span>
          ) : (
            <span className="inline-flex flex-col items-end leading-tight">
              <span>{formatBytes(r.p.rss)}</span>
              <span className="text-xs text-muted-foreground">{formatShare(r.memory)}</span>
            </span>
          ),
        sort: (r) => r.p.rss,
        sortDescFirst: true,
        sortLabel: 'Most memory first',
        className: 'text-right whitespace-nowrap tabular',
      },
      {
        label: 'Signal',
        cell: (r) => <ProcessSignalActions row={r} pending={pending} onSignal={requestSignal} />,
        className: 'text-right whitespace-nowrap',
      },
    ],
    [ids, opened, pending, requestSignal, toggleRow],
  );

  const headerActions = (
    <>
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
        {paused ? 'Resume' : 'Pause'}
      </Button>
      <Button type="button" variant="outline" size="sm" disabled={fetching} onClick={refresh}>
        <RefreshCwIcon className={cn(fetching && 'animate-spin')} aria-hidden />
        Refresh
      </Button>
    </>
  );

  if (snap === undefined) {
    return (
      <>
        <PageHeader title={TITLE} description={DESCRIPTION} actions={headerActions} />
        {error === undefined ? (
          <FormSkeleton />
        ) : isProcessesUnsupported(error) ? (
          <Card className="p-5">
            <ProcessesUnsupportedNote />
          </Card>
        ) : (
          <LoadError error={error} retry={refresh} />
        )}
      </>
    );
  }

  const filtered = view !== 'all' || stateFilter !== 'all' || query.trim() !== '';
  const listStatus = filtered
    ? `Showing ${formatNumber(rows.length)} of ${formatNumber(snap.rows.length)} processes`
    : `${formatNumber(snap.rows.length)} processes`;

  const cpuDetails = [
    `${formatNumber(snap.cores)} ${snap.cores === 1 ? 'core' : 'cores'}`,
    `${formatNumber(summary?.running ?? 0)} running`,
    ...(summary !== undefined && summary.waiting > 0 ? [`${formatNumber(summary.waiting)} waiting`] : []),
    ...(summary !== undefined && summary.zombies > 0 ? [`${formatNumber(summary.zombies)} zombie`] : []),
  ].join(' · ');

  return (
    <>
      <PageHeader title={TITLE} description={DESCRIPTION} actions={headerActions} />
      <div className="flex flex-col gap-4">
        <ApplyStatus state={status} />

        <Answer columns={4} label="Process summary">
          <AnswerCell title="CPU in use" value={<Figure>{snap.cpu === undefined ? '—' : formatPercent(snap.cpu)}</Figure>}>
            {cpuDetails}
          </AnswerCell>
          <AnswerCell title="Memory in use" value={<Figure>{formatPercent(snap.memory)}</Figure>}>
            <span className="tabular">
              {formatBytes(snap.memoryUsed)} of {formatBytes(snap.memoryTotal)}
            </span>
          </AnswerCell>
          <AnswerCell title="Processes" value={<Figure>{formatNumber(summary?.total ?? 0)}</Figure>}>
            {summary !== undefined && (
              <span className="tabular">
                {formatNumber(summary.programs)} programs · {formatNumber(summary.kernel)} kernel ·{' '}
                {formatNumber(summary.threads)} threads
              </span>
            )}
          </AnswerCell>
          <AnswerCell
            title="Live status"
            value={
              <>
                <Badge variant={paused ? 'secondary' : 'success'}>{paused ? 'Paused' : 'Live'}</Badge>
                <span className="text-xs text-muted-foreground tabular">
                  {paused ? 'Not polling' : <Freshness at={at} next={next} />}
                </span>
              </>
            }
          >
            Up for <span className="tabular">{formatDuration(snap.uptime)}</span>
          </AnswerCell>
        </Answer>

        <Card className="pb-0">
          <CardHeading
            title="Running processes"
            description="Click any process to see its full command, parent, threads, age and total CPU time."
            status={listStatus}
          />
          <div className="flex flex-col gap-3 border-b px-5 pb-4">
            <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
              <Segmented label="Show" value={view} options={PROCESS_VIEW_OPTIONS} onChange={setView} />
              <Select
                value={stateFilter}
                onValueChange={(v) => {
                  if (isStateFilter(v)) setStateFilter(v);
                }}
              >
                <SelectTrigger aria-label="Filter by state" className="w-44">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {PROCESS_STATE_OPTIONS.map((o) => (
                    <SelectItem key={o.value} value={o.value}>
                      {o.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
              <div className="relative w-full sm:w-auto sm:min-w-52 sm:flex-1">
                <SearchIcon
                  className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-muted-foreground"
                  aria-hidden
                />
                <Input
                  type="search"
                  value={query}
                  placeholder="Find by name, command, owner or PID"
                  aria-label="Find a process by name, command, owner or process ID"
                  className="pl-9"
                  onChange={(e) => {
                    setQuery(e.target.value);
                  }}
                />
              </div>
            </div>
            {error !== undefined && <ProcessesRefreshWarning error={error} />}
          </div>

          <DataTable
            label="Processes"
            columns={columns}
            rows={rows}
            rowKey={(r) => r.key}
            empty="No process matches."
            initialSort={{ id: 'CPU', desc: true }}
            framed={false}
            inset
            wide="lg"
            rowProps={(r) => (opened.has(r.key) ? { className: 'bg-muted/50 hover:bg-muted/50' } : {})}
            detail={(r) => opened.has(r.key) && <ProcessDetails row={r} snap={snap} id={`${ids}-${r.key}`} />}
            className="[&_tr:has(>td>[data-details])]:bg-muted/50"
            card={(r) => {
              const open = opened.has(r.key);
              const { p } = r;
              return (
                <div className={cn('flex flex-col gap-2.5 px-5 py-3 text-sm', open && 'bg-muted/50')}>
                  <div className="flex items-start justify-between gap-3">
                    <button
                      type="button"
                      aria-expanded={open}
                      aria-controls={open ? `${ids}-card-${r.key}` : undefined}
                      onClick={() => {
                        toggleRow(r.key);
                      }}
                      className="flex min-w-0 flex-1 cursor-pointer items-start gap-2 text-left"
                    >
                      <ChevronRightIcon
                        aria-hidden
                        className={cn(
                          'mt-0.5 size-4 shrink-0 text-muted-foreground transition-transform duration-fast',
                          open && 'rotate-90',
                        )}
                      />
                      <span className="flex min-w-0 flex-col">
                        <span className="truncate font-medium">{r.name}</span>
                        <span className="text-xs text-muted-foreground tabular">
                          {p.kernel ? 'Kernel thread' : p.user} · PID {p.pid}
                        </span>
                      </span>
                    </button>
                    <ProcessStateBadge state={p.state} />
                  </div>
                  <div className="flex flex-wrap items-center justify-between gap-2 pl-6">
                    <span className="flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-muted-foreground tabular">
                      <span>
                        CPU{' '}
                        <strong className={cn('font-medium', r.cpu === 0 ? 'text-muted-foreground' : 'text-foreground')}>
                          {r.cpu === undefined ? '—' : formatShare(r.cpu)}
                        </strong>
                      </span>
                      <span>
                        Memory{' '}
                        <strong className="font-medium text-foreground">
                          {p.kernel ? '—' : `${formatBytes(p.rss)} (${formatShare(r.memory)})`}
                        </strong>
                      </span>
                    </span>
                    {canSignalProcess(p) && <ProcessSignalActions row={r} pending={pending} onSignal={requestSignal} />}
                  </div>
                  {open && (
                    <div className="border-t pt-3 pl-6">
                      <ProcessDetails row={r} snap={snap} id={`${ids}-card-${r.key}`} />
                    </div>
                  )}
                </div>
              );
            }}
          />

          <ProcessesFootnote cores={snap.cores} className="border-t px-5 py-3" />
        </Card>
      </div>

      <SignalConfirmDialog
        prompt={prompt}
        busy={pending !== undefined}
        onCancel={() => {
          setPrompt(undefined);
        }}
        onConfirm={(nextPrompt) => {
          void deliver(nextPrompt);
        }}
      />
    </>
  );
}
