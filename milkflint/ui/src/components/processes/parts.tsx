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
      <Detail label="Command" wide>
        {p.kernel ? (
          <span className="text-muted-foreground">None: a kernel thread runs inside the kernel itself.</span>
        ) : (
          <span className="font-mono text-xs break-all whitespace-pre-wrap">{p.cmd === '' ? p.name : p.cmd}</span>
        )}
      </Detail>
      <Detail label="User">{p.user}</Detail>
      <Detail label="Process ID">
        <span className="tabular">{p.pid}</span>
      </Detail>
      <Detail label="Started by">
        {p.ppid === 0 ? (
          <span className="text-muted-foreground">The kernel, at boot</span>
        ) : (
          <span className="tabular">
            {parent ?? 'A process that has ended'} <span className="text-muted-foreground">({p.ppid})</span>
          </span>
        )}
      </Detail>
      <Detail label="State">{stateLabel(p.state)}</Detail>
      <Detail label="Threads">
        <span className="tabular">{formatNumber(p.threads)}</span>
      </Detail>
      <Detail label="Memory">
        {p.kernel ? (
          <span className="text-muted-foreground">None (kernel thread)</span>
        ) : (
          <span className="tabular">
            {formatBytes(p.rss)} <span className="text-muted-foreground">({formatShare(row.memory)})</span>
          </span>
        )}
      </Detail>
      <Detail label="Started">
        <span className="tabular">{age < 1 ? 'Just now' : `${formatDuration(age)} ago`}</span>
      </Detail>
      <Detail label="CPU time so far">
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
    const why = row.p.kernel ? 'Kernel threads cannot be signalled' : 'Init (PID 1) cannot be signalled';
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
            aria-label={`${meta.label} ${row.name} (PID ${String(row.p.pid)})`}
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
            {meta?.label ?? 'Signal'} {prompt?.row.name ?? ''}{' '}
            {prompt !== undefined && <span className="font-normal text-muted-foreground tabular">(PID {prompt.row.p.pid})</span>}?
          </DialogTitle>
          <DialogDescription>
            {meta !== undefined && (
              <>
                Sends <span className="font-mono text-xs">{meta.unix}</span>. {meta.description}
              </>
            )}
            {why !== undefined && <> {why}</>}
          </DialogDescription>
        </DialogHeader>
        {cmd !== '' && <p className="rounded-md bg-muted px-3 py-2 font-mono text-xs break-all text-foreground">{cmd}</p>}
        <DialogFooter>
          <Button type="button" variant="ghost" disabled={busy} onClick={onCancel}>
            Cancel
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
            {meta !== undefined ? `Send ${meta.unix}` : 'Send signal'}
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
      This router’s firmware can’t list its processes yet: it comes with a newer MilkFlint.{' '}
      <Link {...pageLink('upgrade')} className="font-medium link">
        Upgrade
      </Link>
    </Note>
  );
}

/** Transient refresh error while keeping the last snapshot on screen. */
export function ProcessesRefreshWarning({ error }: { error: unknown }): ReactElement {
  return (
    <Note tone="warning" icon={<TriangleAlertIcon />}>
      Couldn’t read the list again ({errorMessage(error)}); showing the last one and trying again.
    </Note>
  );
}

/** Shared footnote explaining multi-core CPU shares and resident memory. */
export function ProcessesFootnote({ cores, className }: { cores: number; className?: string }): ReactElement {
  return (
    <p className={cn('text-xs text-muted-foreground', className)}>
      {cores > 1
        ? `CPU is a share of all ${formatNumber(cores)} cores, so one core fully busy shows as ${formatShare(1 / cores)}. `
        : ''}
      Memory is resident RAM held by each process; kernel threads hold none of their own. Passwords on command lines are blanked
      on the router.
    </p>
  );
}
