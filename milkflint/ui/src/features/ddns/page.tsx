// Dynamic DNS: keep one or more hostnames pointing at this router's internet
// address (OpenWrt's ddns-scripts, /etc/config/ddns). Off by default: nothing
// runs in the background until at least one hostname is added and turned on.
import { useSuspenseQuery } from '@tanstack/react-query';
import { ChevronRightIcon, PlusIcon, ShieldAlertIcon } from 'lucide-react';
import { type ReactElement, useCallback, useMemo, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { type Column, DataTable } from '@/components/data-table';
import { PageHeader } from '@/components/layout/page-header';
import { PageBoundary } from '@/components/page-boundary';
import { Answer, AnswerCell, GoLink } from '@/components/page-kit';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Switch } from '@/components/ui/switch';
import { useApply } from '@/hooks/use-apply';
import type { Change } from '@/lib/api/uci';
import { formatDuration } from '@/lib/format';
import { useLive } from '@/lib/query/use-live';
import { pageLink } from '@/lib/router';
import { cn } from '@/lib/utils';
import type { DdnsData } from './api';
import { DdnsSheet } from './ddns-sheet';
import {
  type DdnsEntry,
  type DdnsProvider,
  type DdnsStatus,
  entryState,
  PROVIDERS,
  providerLabel,
  toDeleteChanges,
  toToggleChanges,
} from './model';
import { ddnsQueries, useSyncDdns } from './queries';

const plural = (n: number, one: string, many: string): string => `${String(n)} ${n === 1 ? one : many}`;

function StatusBadge({ entry, status }: { entry: DdnsEntry; status: DdnsStatus | undefined }): ReactElement {
  const s = entryState(entry, status);
  const variant =
    s.tone === 'ok'
      ? 'success'
      : s.tone === 'error'
        ? 'destructive'
        : s.tone === 'stopped'
          ? 'warning'
          : s.tone === 'waiting'
            ? 'outline'
            : 'secondary';
  return (
    <div className="flex flex-col gap-0.5">
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
        <Badge variant={variant}>{s.label}</Badge>
        {s.ip !== undefined && s.tone !== 'off' && <span className="font-mono text-xs text-muted-foreground">{s.ip}</span>}
        {s.ageSeconds !== undefined && s.tone === 'ok' && (
          <span className="text-xs text-muted-foreground tabular">
            {s.ageSeconds < 60 ? 'just now' : `${formatDuration(s.ageSeconds)} ago`}
          </span>
        )}
      </div>
      {s.error !== undefined && (
        <span className="max-w-xs truncate font-mono text-xs text-destructive" title={s.error}>
          {s.error}
        </span>
      )}
    </div>
  );
}

function NotInFirmware(): ReactElement {
  return (
    <Alert variant="warning">
      <ShieldAlertIcon />
      <AlertTitle>Not in this firmware</AlertTitle>
      <AlertDescription>
        <p>
          The <span className="font-mono">ddns-scripts</span> package isn’t installed on this router, so Dynamic DNS isn’t
          available. Install <span className="font-mono">ddns-scripts</span> (and{' '}
          <span className="font-mono">ddns-scripts-cloudflare</span> for Cloudflare) to use it.
        </p>
      </AlertDescription>
    </Alert>
  );
}

function Summary({ data, status }: { data: DdnsData; status: DdnsStatus | undefined }): ReactElement {
  const enabledCount = data.entries.filter((e) => e.enabled).length;
  const offCount = data.entries.length - enabledCount;
  const errorCount = data.entries.filter((e) => e.enabled && entryState(e, status).tone === 'error').length;

  const ddnsBadge =
    enabledCount === 0 ? (
      <Badge variant="secondary">Off</Badge>
    ) : errorCount > 0 ? (
      <Badge variant="destructive">Needs attention</Badge>
    ) : (
      <Badge variant="success">On</Badge>
    );

  const countText =
    enabledCount === 0
      ? data.entries.length === 0
        ? 'No hostnames configured'
        : `${plural(offCount, 'hostname', 'hostnames')} paused`
      : offCount > 0
        ? `${plural(enabledCount, 'hostname', 'hostnames')} active · ${String(offCount)} off`
        : `${plural(enabledCount, 'hostname', 'hostnames')} active`;

  const wan = data.wan;
  const reachBadge =
    wan.reach === 'public' ? (
      <Badge variant="success">Public</Badge>
    ) : wan.reach === 'none' ? (
      <Badge variant="secondary">No address</Badge>
    ) : wan.reach === 'cgnat' ? (
      <Badge variant="warning">Shared (CGNAT)</Badge>
    ) : (
      <Badge variant="warning">Behind another router</Badge>
    );

  return (
    <Answer columns={2} label="Dynamic DNS summary">
      <AnswerCell
        title="Dynamic DNS"
        value={
          <>
            {ddnsBadge}
            <span className="text-sm font-medium text-foreground tabular">{countText}</span>
          </>
        }
      >
        {enabledCount === 0
          ? 'Nothing runs in the background while Dynamic DNS is off.'
          : errorCount > 0
            ? `${plural(errorCount, 'hostname', 'hostnames')} reported an error. Open a row to check its log.`
            : 'Updates automatically when your internet address changes.'}
      </AnswerCell>
      <AnswerCell
        title="Internet address"
        value={
          <>
            {wan.ipv4 !== undefined ? (
              <span className="font-mono text-sm font-semibold text-foreground">{wan.ipv4}</span>
            ) : (
              reachBadge
            )}
            {wan.ipv4 !== undefined && reachBadge}
          </>
        }
        action={<GoLink to={pageLink('remote-access')}>Use with Remote access</GoLink>}
      >
        {wan.ipv6 !== undefined && (
          <p className="truncate font-mono text-xs" title={wan.ipv6}>
            IPv6: {wan.ipv6}
          </p>
        )}
        {wan.reach === 'cgnat' && 'Your provider shares this IPv4 address; incoming IPv4 connections won’t reach home.'}
        {wan.reach === 'private' && 'Use “Ask the internet” under More settings to publish your public address.'}
      </AnswerCell>
    </Answer>
  );
}

type SheetState = { kind: 'add'; provider: DdnsProvider } | { kind: 'edit'; section: string };

export function DdnsPage(): ReactElement {
  return (
    <>
      <PageHeader title="Dynamic DNS" description="Keep a hostname pointing at your internet address." />
      <PageBoundary>
        <DdnsBody />
      </PageBoundary>
    </>
  );
}

function DdnsBody(): ReactElement {
  const { data } = useSuspenseQuery(ddnsQueries.settings());
  const live = useLive(ddnsQueries.status());
  const status = live.data ?? data.status ?? undefined;
  const { state, apply } = useApply();
  const sync = useSyncDdns();
  const [sheet, setSheet] = useState<SheetState>();
  const [deleting, setDeleting] = useState<DdnsEntry>();

  const busy = state.phase === 'applying' || sync.isPending;

  const applyAndSync = useCallback(
    async (changes: readonly Change[], note?: string): Promise<string | undefined> => {
      const end = await apply(changes, note === undefined ? undefined : { note });
      if (end.phase === 'failed') return end.message;
      try {
        await sync.mutateAsync();
      } catch {
        // UCI changes are already saved; status refresh will report the service state.
      }
      return undefined;
    },
    [apply, sync],
  );

  const toggle = useCallback(
    (entry: DdnsEntry, enabled: boolean) => {
      void applyAndSync(toToggleChanges(entry, enabled), enabled ? `Turned on ${entry.hostname}.` : `Paused ${entry.hostname}.`);
    },
    [applyAndSync],
  );

  const editingEntry = useMemo(
    () => (sheet?.kind === 'edit' ? data.entries.find((e) => e.section === sheet.section) : undefined),
    [sheet, data.entries],
  );

  const columns = useMemo((): Column<DdnsEntry>[] => {
    return [
      {
        label: 'Hostname',
        cell: (e) => (
          <div className="flex min-w-0 items-center gap-2">
            <span
              className={cn('truncate font-mono text-sm font-medium', e.enabled ? 'text-foreground' : 'text-muted-foreground')}
            >
              {e.hostname !== '' ? e.hostname : e.section}
            </span>
            {e.ipVersion === 'ipv6' && <Badge variant="outline">IPv6</Badge>}
          </div>
        ),
        sort: (e) => (e.hostname !== '' ? e.hostname : e.section),
      },
      {
        label: 'Provider',
        cell: (e) => <span className="text-sm text-muted-foreground">{providerLabel(e)}</span>,
        sort: (e) => providerLabel(e),
      },
      {
        label: 'Status',
        cell: (e) => <StatusBadge entry={e} status={status} />,
      },
      {
        label: 'On',
        cell: (e) => (
          <div className="flex items-center justify-end gap-2">
            <Switch
              aria-label={`Enable ${e.hostname !== '' ? e.hostname : e.section}`}
              checked={e.enabled}
              disabled={busy}
              onCheckedChange={(checked) => {
                toggle(e, checked);
              }}
            />
            <Button
              type="button"
              variant="ghost"
              size="icon"
              aria-label={`Edit ${e.hostname !== '' ? e.hostname : e.section}`}
              onClick={() => {
                setSheet({ kind: 'edit', section: e.section });
              }}
            >
              <ChevronRightIcon className="size-4 text-muted-foreground" />
            </Button>
          </div>
        ),
        hidden: true,
        className: 'w-28 text-right',
      },
    ];
  }, [status, busy, toggle]);

  if (!data.installed) return <NotInFirmware />;

  const emptyState = (
    <div className="flex flex-col items-center gap-3 py-6 text-center">
      <p className="max-w-md text-sm text-muted-foreground">
        No hostnames yet. Pick a provider to add one — you can run as many as you like.
      </p>
      <div className="flex flex-wrap justify-center gap-2">
        {PROVIDERS.map((p) => (
          <Button
            key={p.id}
            type="button"
            variant="outline"
            size="sm"
            disabled={busy}
            onClick={() => {
              setSheet({ kind: 'add', provider: p.id });
            }}
          >
            <PlusIcon /> {p.label}
          </Button>
        ))}
      </div>
    </div>
  );

  return (
    <div className="flex flex-col gap-4">
      <ApplyStatus state={state} />
      <Summary data={data} status={status} />

      <Card className="pb-0">
        <CardHeading
          title="Hostnames"
          description="Add as many providers or hostnames as you need. Click a row to edit or check its log."
          action={
            <Button
              size="sm"
              disabled={busy}
              onClick={() => {
                setSheet({ kind: 'add', provider: 'desec' });
              }}
            >
              <PlusIcon /> Add hostname
            </Button>
          }
        />
        <DataTable
          label="Dynamic DNS hostnames"
          columns={columns}
          rows={data.entries}
          rowKey={(e) => e.section}
          empty={emptyState}
          framed={false}
          inset
          wide="md"
          rowProps={(e) => ({
            className: 'cursor-pointer',
            onClick: (ev) => {
              if ((ev.target as HTMLElement).closest('button, [role="switch"]') !== null) return;
              setSheet({ kind: 'edit', section: e.section });
            },
          })}
        />
      </Card>

      {sheet !== undefined && (sheet.kind === 'add' || editingEntry !== undefined) && (
        <DdnsSheet
          key={sheet.kind === 'add' ? `add-${sheet.provider}` : sheet.section}
          entry={sheet.kind === 'edit' ? editingEntry : undefined}
          initialProvider={sheet.kind === 'add' ? sheet.provider : undefined}
          sections={data.sections}
          availableServices={data.availableServices}
          status={status}
          onClose={() => {
            setSheet(undefined);
          }}
          onSubmit={async (changes) => {
            const err = await applyAndSync(changes);
            if (err === undefined) setSheet(undefined);
            return err;
          }}
          onDelete={
            editingEntry === undefined
              ? undefined
              : () => {
                  setDeleting(editingEntry);
                }
          }
        />
      )}

      <Dialog
        open={deleting !== undefined}
        onOpenChange={(open) => {
          if (!open) setDeleting(undefined);
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>
              Delete {deleting === undefined ? '' : deleting.hostname !== '' ? deleting.hostname : deleting.section}?
            </DialogTitle>
            <DialogDescription>
              This removes the hostname and its credentials from <span className="font-mono">/etc/config/ddns</span>. To only
              pause updates, turn it off instead.
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              variant="ghost"
              onClick={() => {
                setDeleting(undefined);
              }}
            >
              Cancel
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                if (deleting === undefined) return;
                const target = deleting;
                setDeleting(undefined);
                setSheet(undefined);
                const label = target.hostname !== '' ? target.hostname : target.section;
                void applyAndSync(toDeleteChanges(target), `Removed ${label}.`);
              }}
            >
              Delete
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
