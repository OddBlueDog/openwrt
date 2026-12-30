import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// Shared UI parts for the process list, used by both the Processes side sheet
// and the System -> Processes page so both stay in step with one look and one
// set of rules.
import { Link } from '@tanstack/react-router';
import { LoaderCircleIcon, TriangleAlertIcon } from 'lucide-react';
import type { ReactElement, ReactNode } from 'react';
import { Note } from '@/components/note';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { PROCESS_SIGNALS, type ProcessSignal } from '@/lib/api/processes';
import { formatBytes, formatDuration, formatNumber } from '@/lib/format';
import { pageLink } from '@/lib/router';
import { cn, errorMessage } from '@/lib/utils';
import {
  canSignalProcess,
  CLOCK_TICKS,
  formatShare,
  processConsequence,
  type ProcessRow,
  SIGNAL_INFO,
  type Snapshot,
  stateLabel,
  stateShort,
  stateTone,
} from './model';

function Detail({ label, children, wide = false }: { label: string; children: ReactNode; wide?: boolean }): ReactElement {
  return (
    <div className={cn('flex min-w-0 flex-col gap-0.5', wide && 'col-span-2 sm:col-span-3')}>
      <dt className="text-xs text-muted-foreground">{label}</dt>
      <dd className="min-w-0 text-sm">{children}</dd>
    </div>
  );
}

/** A row opened: what top's other columns and `ps -f` would say. */
export function ProcessDetails({ row, snap, id }: { row: ProcessRow; snap: Snapshot; id: string }): ReactElement {
  const { p } = row;
  const parent = p.ppid === 0 ? undefined : snap.names.get(p.ppid);
  const age = Math.max(0, snap.uptime - p.start / CLOCK_TICKS);
  return (
    <dl id={id} data-details className="grid grid-cols-2 gap-x-6 gap-y-3 sm:grid-cols-3">
      <Detail label={tx('components', 'processes.detail.command')} wide>
        {p.kernel ? (
          <span className="text-muted-foreground">{tx('components', 'processes.detail.noCommand')}</span>
        ) : (
          <span className="font-mono text-xs break-all whitespace-pre-wrap">{p.cmd === '' ? p.name : p.cmd}</span>
        )}
      </Detail>
      <Detail label={tx('components', 'processes.column.user')}>{p.user}</Detail>
      <Detail label={tx('components', 'processes.detail.pid')}>
        <span className="tabular">{p.pid}</span>
      </Detail>
      <Detail label={tx('components', 'processes.detail.startedBy')}>
        {p.ppid === 0 ? (
          <span className="text-muted-foreground">{tx('components', 'processes.detail.startedByKernel')}</span>
        ) : (
          <span className="tabular">
            {parent ?? tx('components', 'processes.detail.parentEnded')} <span className="text-muted-foreground">({p.ppid})</span>
          </span>
        )}
      </Detail>
      <Detail label={tx('components', 'processes.detail.state')}>{stateLabel(p.state)}</Detail>
      <Detail label={tx('components', 'processes.detail.threads')}>
        <span className="tabular">{formatNumber(p.threads)}</span>
      </Detail>
      <Detail label={tx('components', 'processes.column.memory')}>
        {p.kernel ? (
          <span className="text-muted-foreground">{tx('components', 'parts.noneKernelThread')}</span>
        ) : (
          <span className="tabular">
            {formatBytes(p.rss)} <span className="text-muted-foreground">({formatShare(row.memory)})</span>
          </span>
        )}
      </Detail>
      <Detail label={tx('components', 'processes.detail.started')}>
        <span className="tabular">
          {age < 1 ? tx('components', 'processes.detail.justNow') : tx('components', 'parts.ago', { value: formatDuration(age) })}
        </span>
      </Detail>
      <Detail label={tx('components', 'processes.detail.cpuTime')}>
        <span className="tabular">{formatDuration(p.ticks / CLOCK_TICKS)}</span>
      </Detail>
    </dl>
  );
}

/** State pill for notable states (running, waiting, stopped, zombie); sleeping and idle stay quiet text. */
export function ProcessStateBadge({ state }: { state: string }): ReactElement {
  const tone = stateTone(state);
  const text = stateShort(state);
  const full = stateLabel(state);
  if (tone === 'quiet') {
    return (
      <span title={full} className="text-xs whitespace-nowrap text-muted-foreground">
        {text}
      </span>
    );
  }
  return (
    <Badge variant={tone} title={full}>
      {text}
    </Badge>
  );
}

export interface PendingSignal {
  pid: number;
  signal: ProcessSignal;
}

/** LuCI's Hang Up / Terminate / Kill controls for a user-space process. */
export function ProcessSignalActions({
  row,
  pending,
  onSignal,
}: {
  row: ProcessRow;
  pending: PendingSignal | undefined;
  onSignal: (row: ProcessRow, signal: ProcessSignal) => void;
}): ReactElement {
  if (!canSignalProcess(row.p)) {
    const why = row.p.kernel
      ? tx('components', 'parts.kernelThreadsCannotBeSignalled')
      : tx('components', 'parts.initPID1CannotBeSignalled');
    return (
      <span title={why} className="text-xs text-muted-foreground">
        —
      </span>
    );
  }
  const busy = pending !== undefined;
  return (
    <div className="flex flex-wrap justify-end gap-1">
      {PROCESS_SIGNALS.map((signal) => {
        const meta = SIGNAL_INFO[signal];
        const spinning = pending?.pid === row.p.pid && pending.signal === signal;
        return (
          <Button
            key={signal}
            type="button"
            variant="outline"
            size="sm"
            className={cn('h-7 px-2 text-xs', meta.destructive && 'hover:border-destructive/50 hover:text-destructive')}
            disabled={busy}
            title={`${meta.label} (${meta.unix}): ${meta.description}`}
            aria-label={tx('components', 'parts.pID', { label: meta.label, name: row.name, pid: String(row.p.pid) })}
            onClick={() => {
              onSignal(row, signal);
            }}
          >
            {spinning && <LoaderCircleIcon className="animate-spin" aria-hidden />}
            {meta.short}
          </Button>
        );
      })}
    </div>
  );
}

export interface SignalPrompt {
  row: ProcessRow;
  signal: ProcessSignal;
}

/** Confirmation dialog for SIGKILL and any signal aimed at a core router daemon. */
export function SignalConfirmDialog({
  prompt,
  busy,
  onCancel,
  onConfirm,
}: {
  prompt: SignalPrompt | undefined;
  busy: boolean;
  onCancel: () => void;
  onConfirm: (prompt: SignalPrompt) => void;
}): ReactElement {
  const meta = prompt === undefined ? undefined : SIGNAL_INFO[prompt.signal];
  const why = prompt === undefined ? undefined : processConsequence(prompt.row.name);
  const cmd = prompt === undefined ? '' : prompt.row.p.cmd === '' ? prompt.row.name : prompt.row.p.cmd;

  return (
    <Dialog
      open={prompt !== undefined}
      onOpenChange={(open) => {
        if (!open && !busy) onCancel();
      }}
    >
      <DialogContent>
        <DialogHeader>
          <DialogTitle>
            {meta?.label ?? tx('components', 'parts.signal')} {prompt?.row.name ?? ''}{' '}
            {prompt !== undefined && (
              <span className="font-normal text-muted-foreground tabular">
                <T ns="components" k="parts.pID2" values={{ pid: prompt.row.p.pid }} />
              </span>
            )}
            ?
          </DialogTitle>
          <DialogDescription>
            {meta !== undefined && (
              <>
                {tx('components', 'parts.sends')} <span className="font-mono text-xs">{meta.unix}</span>. {meta.description}
              </>
            )}
            {why !== undefined && <> {why}</>}
          </DialogDescription>
        </DialogHeader>
        {cmd !== '' && <p className="rounded-md bg-muted px-3 py-2 font-mono text-xs break-all text-foreground">{cmd}</p>}
        <DialogFooter>
          <Button type="button" variant="ghost" disabled={busy} onClick={onCancel}>
            {tx('common', 'cancel')}
          </Button>
          <Button
            type="button"
            variant={meta?.destructive === true || why !== undefined ? 'destructive' : 'default'}
            disabled={busy}
            onClick={() => {
              if (prompt !== undefined) onConfirm(prompt);
            }}
          >
            {busy && <LoaderCircleIcon className="animate-spin" aria-hidden />}
            {meta !== undefined ? tx('components', 'parts.send', { unix: meta.unix }) : tx('components', 'parts.sendSignal')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** Shown when a newer UI is talking to an older router image without milkflint.processes. */
export function ProcessesUnsupportedNote({ className }: { className?: string }): ReactElement {
  return (
    <Note tone="info" icon={<TriangleAlertIcon />} {...(className === undefined ? {} : { className })}>
      {tx('components', 'parts.thisRoutersFirmwareCantListItsProcesses')}{' '}
      <Link {...pageLink('upgrade')} className="font-medium link">
        {tx('components', 'parts.upgrade')}
      </Link>
    </Note>
  );
}

/** Transient refresh error while keeping the last snapshot on screen. */
export function ProcessesRefreshWarning({ error }: { error: unknown }): ReactElement {
  return (
    <Note tone="warning" icon={<TriangleAlertIcon />}>
      <T ns="components" k="parts.couldntReadTheListAgainShowingThe" values={{ value: errorMessage(error) }} />
    </Note>
  );
}

/** Shared footnote explaining multi-core CPU shares and resident memory. */
export function ProcessesFootnote({ cores, className }: { cores: number; className?: string }): ReactElement {
  return (
    <p className={cn('text-xs text-muted-foreground', className)}>
      <T
        ns="components"
        k="parts.memoryIsResidentRAMHeldByEach"
        values={{
          value:
            cores > 1
              ? tx('components', 'parts.cPUIsAShareOfAllCores', { value: formatNumber(cores), value2: formatShare(1 / cores) })
              : '',
        }}
      />
    </p>
  );
}
