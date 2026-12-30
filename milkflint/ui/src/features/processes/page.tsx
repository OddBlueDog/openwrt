import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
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

const titleText = (): string => tx('processes', 'page.processes');
const descriptionText = (): string => tx('processes', 'page.everyProgramAndKernelThreadRunningOn');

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
          title: tx('processes', 'page.sentToPID', { unix: meta.unix, name: row.name, pid: String(row.p.pid) }),
        });
      } catch (err) {
        const msg = isProcessesUnsupported(err)
          ? tx('processes', 'page.thisFirmwareCannotSendProcessSignalsYet')
          : errorMessage(err);
        setStatus({
          phase: 'failed',
          title: tx('processes', 'page.couldntSendTo', { unix: meta.unix, name: row.name }),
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
        sortLabel: tx('processes', 'page.processID'),
        className: 'w-16 text-right whitespace-nowrap text-muted-foreground tabular',
      },
      {
        label: tx('processes', 'page.process'),
        header: <span className="pl-6">{tx('processes', 'page.process')}</span>,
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
                  {p.kernel ? (
                    tx('processes', 'page.kernelThread')
                  ) : (
                    <span className="font-mono">{p.cmd === '' ? p.name : p.cmd}</span>
                  )}
                </span>
              </span>
            </button>
          );
        },
        sort: (r) => r.name,
        sortLabel: tx('processes', 'page.processName'),
        className: 'w-full max-w-0 py-0',
      },
      {
        label: tx('processes', 'page.owner'),
        cell: (r) => r.p.user,
        sort: (r) => r.p.user,
        className: 'whitespace-nowrap text-muted-foreground',
      },
      {
        label: tx('processes', 'page.state'),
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
        sortLabel: tx('processes', 'page.highestCPUFirst'),
        className: 'text-right whitespace-nowrap tabular',
      },
      {
        label: tx('processes', 'page.memory'),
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
        sortLabel: tx('processes', 'page.mostMemoryFirst'),
        className: 'text-right whitespace-nowrap tabular',
      },
      {
        label: tx('processes', 'page.signal'),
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
        {paused ? tx('processes', 'page.resume') : tx('processes', 'page.pause')}
      </Button>
      <Button type="button" variant="outline" size="sm" disabled={fetching} onClick={refresh}>
        <RefreshCwIcon className={cn(fetching && 'animate-spin')} aria-hidden />
        {tx('processes', 'page.refresh')}
      </Button>
    </>
  );

  if (snap === undefined) {
    return (
      <>
        <PageHeader title={titleText()} description={descriptionText()} actions={headerActions} />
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
    ? tx('processes', 'page.showingOfProcesses', { value: formatNumber(rows.length), value2: formatNumber(snap.rows.length) })
    : tx('processes', 'summary.processes', { count: snap.rows.length });

  const cpuDetails = [
    tx('dashboard', 'cpu.cores', { count: snap.cores }),
    tx('processes', 'summary.running', { count: summary?.running ?? 0 }),
    ...(summary !== undefined && summary.waiting > 0 ? [tx('processes', 'summary.waiting', { count: summary.waiting })] : []),
    ...(summary !== undefined && summary.zombies > 0 ? [tx('processes', 'summary.zombies', { count: summary.zombies })] : []),
  ].join(' · ');

  return (
    <>
      <PageHeader title={titleText()} description={descriptionText()} actions={headerActions} />
      <div className="flex flex-col gap-4">
        <ApplyStatus state={status} />

        <Answer columns={4} label={tx('processes', 'page.processSummary')}>
          <AnswerCell
            title={tx('processes', 'page.cPUInUse')}
            value={<Figure>{snap.cpu === undefined ? '—' : formatPercent(snap.cpu)}</Figure>}
          >
            {cpuDetails}
          </AnswerCell>
          <AnswerCell title={tx('processes', 'page.memoryInUse')} value={<Figure>{formatPercent(snap.memory)}</Figure>}>
            <span className="tabular">
              <T
                ns="processes"
                k="page.of"
                values={{ value: formatBytes(snap.memoryUsed), value2: formatBytes(snap.memoryTotal) }}
              />
            </span>
          </AnswerCell>
          <AnswerCell title={tx('processes', 'page.processes')} value={<Figure>{formatNumber(summary?.total ?? 0)}</Figure>}>
            {summary !== undefined && (
              <span className="tabular">
                <T
                  ns="processes"
                  k="page.programsKernelThreads"
                  values={{
                    value: formatNumber(summary.programs),
                    value2: formatNumber(summary.kernel),
                    value3: formatNumber(summary.threads),
                  }}
                />
              </span>
            )}
          </AnswerCell>
          <AnswerCell
            title={tx('processes', 'page.liveStatus')}
            value={
              <>
                <Badge variant={paused ? 'secondary' : 'success'}>
                  {paused ? tx('processes', 'page.paused') : tx('processes', 'page.live')}
                </Badge>
                <span className="text-xs text-muted-foreground tabular">
                  {paused ? tx('processes', 'page.notPolling') : <Freshness at={at} next={next} />}
                </span>
              </>
            }
          >
            {tx('processes', 'page.upFor')} <span className="tabular">{formatDuration(snap.uptime)}</span>
          </AnswerCell>
        </Answer>

        <Card className="pb-0">
          <CardHeading
            title={tx('processes', 'page.runningProcesses')}
            description={tx('processes', 'page.clickAnyProcessToSeeItsFull')}
            status={listStatus}
          />
          <div className="flex flex-col gap-3 border-b px-5 pb-4">
            <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
              <Segmented label={tx('processes', 'page.show')} value={view} options={PROCESS_VIEW_OPTIONS} onChange={setView} />
              <Select
                value={stateFilter}
                onValueChange={(v) => {
                  if (isStateFilter(v)) setStateFilter(v);
                }}
              >
                <SelectTrigger aria-label={tx('processes', 'page.filterByState')} className="w-44">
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
                  placeholder={tx('processes', 'page.findByNameCommandOwnerOrPID')}
                  aria-label={tx('processes', 'page.findAProcessByNameCommandOwner')}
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
            label={tx('processes', 'page.processes')}
            columns={columns}
            rows={rows}
            rowKey={(r) => r.key}
            empty={tx('processes', 'empty.NoProcessMatches')}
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
                          <T
                            ns="processes"
                            k="page.pID2"
                            values={{ value: p.kernel ? tx('processes', 'page.kernelThread') : p.user, pid: p.pid }}
                          />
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
                        {tx('processes', 'page.memory')}{' '}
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
