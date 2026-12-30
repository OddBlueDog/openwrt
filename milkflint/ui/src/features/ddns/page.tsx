import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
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
  isMissingInterface,
  PROVIDERS,
  providerLabel,
  toDeleteChanges,
  toToggleChanges,
} from './model';
import { ddnsQueries, useSyncDdns } from './queries';

const ddnsSyntax = { package: 'ddns-scripts', config: '/etc/config/ddns' } as const;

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
            {s.ageSeconds < 60
              ? tx('ddns', 'ddnsSheet.justNow')
              : tx('ddns', 'ddnsSheet.ago', { value: formatDuration(s.ageSeconds) })}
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
      <AlertTitle>{tx('ddns', 'page.notInThisFirmware')}</AlertTitle>
      <AlertDescription>
        <p>
          <T
            ns="ddns"
            k="page.missingPackage"
            values={{
              base: <code className="font-mono">{ddnsSyntax.package}</code>,
              cloudflare: <code className="font-mono">ddns-scripts-cloudflare</code>,
            }}
          />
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
      <Badge variant="secondary">{tx('ddns', 'model.off')}</Badge>
    ) : errorCount > 0 ? (
      <Badge variant="destructive">{tx('ddns', 'page.needsAttention')}</Badge>
    ) : (
      <Badge variant="success">{tx('ddns', 'page.on')}</Badge>
    );

  const countText =
    enabledCount === 0
      ? data.entries.length === 0
        ? tx('ddns', 'page.noHostnamesConfigured')
        : tx('ddns', 'page.pausedCount', { count: offCount })
      : offCount > 0
        ? tx('ddns', 'page.countPluralOneOtherActiveOff', { count: enabledCount, offCount: String(offCount) })
        : tx('ddns', 'page.activeCount', { count: enabledCount });

  const wan = data.wan;
  const reachBadge =
    wan.reach === 'public' ? (
      <Badge variant="success">{tx('ddns', 'page.public')}</Badge>
    ) : wan.reach === 'none' ? (
      <Badge variant="secondary">{tx('ddns', 'page.noAddress')}</Badge>
    ) : wan.reach === 'cgnat' ? (
      <Badge variant="warning">{tx('ddns', 'page.sharedCGNAT')}</Badge>
    ) : (
      <Badge variant="warning">{tx('ddns', 'page.behindAnotherRouter')}</Badge>
    );

  return (
    <Answer columns={2} label={tx('ddns', 'page.dynamicDNSSummary')}>
      <AnswerCell
        title={tx('ddns', 'page.dynamicDNS')}
        value={
          <>
            {ddnsBadge}
            <span className="text-sm font-medium text-foreground tabular">{countText}</span>
          </>
        }
      >
        {enabledCount === 0
          ? tx('ddns', 'page.nothingRunsInTheBackgroundWhileDynamic')
          : errorCount > 0
            ? tx('ddns', 'page.countPluralOneOtherReportedAnError', { count: errorCount })
            : tx('ddns', 'page.updatesAutomaticallyWhenYourInternetAddressChanges')}
      </AnswerCell>
      <AnswerCell
        title={tx('ddns', 'page.internetAddress')}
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
        action={<GoLink to={pageLink('remote-access')}>{tx('ddns', 'page.useWithRemoteAccess')}</GoLink>}
      >
        {wan.ipv6 !== undefined && (
          <p className="truncate font-mono text-xs" title={wan.ipv6}>
            <T ns="ddns" k="page.iPv6" values={{ ipv6: wan.ipv6 }} />
          </p>
        )}
        {wan.reach === 'cgnat' && tx('ddns', 'page.yourProviderSharesThisIPv4AddressIncoming')}
        {wan.reach === 'private' && tx('ddns', 'page.useAskTheInternetUnderMoreSettings')}
      </AnswerCell>
    </Answer>
  );
}

type SheetState = { kind: 'add'; provider: DdnsProvider } | { kind: 'edit'; section: string };

export function DdnsPage(): ReactElement {
  return (
    <>
      <PageHeader title={tx('ddns', 'page.dynamicDNS')} description={tx('ddns', 'page.keepAHostnamePointingAtYourInternet')} />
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
      void applyAndSync(
        toToggleChanges(entry, enabled),
        enabled
          ? tx('ddns', 'page.turnedOn', { hostname: entry.hostname })
          : tx('ddns', 'page.paused', { hostname: entry.hostname }),
      );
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
        label: tx('ddns', 'ddnsSheet.hostname'),
        cell: (e) => (
          <div className="flex min-w-0 items-center gap-2">
            <span
              className={cn('truncate font-mono text-sm font-medium', e.enabled ? 'text-foreground' : 'text-muted-foreground')}
            >
              {e.hostname !== '' ? e.hostname : e.section}
            </span>
            {e.ipVersion === 'ipv6' && <Badge variant="outline">IPv6</Badge>}
            {isMissingInterface(e, data.knownInterfaces) && (
              <Badge variant="warning">{tx('ddns', 'page.missingInterface')}</Badge>
            )}
          </div>
        ),
        sort: (e) => (e.hostname !== '' ? e.hostname : e.section),
      },
      {
        label: tx('ddns', 'ddnsSheet.provider'),
        cell: (e) => <span className="text-sm text-muted-foreground">{providerLabel(e)}</span>,
        sort: (e) => providerLabel(e),
      },
      {
        label: tx('ddns', 'page.status'),
        cell: (e) => <StatusBadge entry={e} status={status} />,
      },
      {
        label: tx('ddns', 'page.on'),
        cell: (e) => (
          <div className="flex items-center justify-end gap-2">
            <Switch
              aria-label={tx('ddns', 'page.enable', { value: e.hostname !== '' ? e.hostname : e.section })}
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
              aria-label={tx('ddns', 'page.edit', { value: e.hostname !== '' ? e.hostname : e.section })}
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
  }, [status, busy, toggle, data.knownInterfaces]);

  if (!data.installed) return <NotInFirmware />;

  const emptyState = (
    <div className="flex flex-col items-center gap-3 py-6 text-center">
      <p className="max-w-md text-sm text-muted-foreground">{tx('ddns', 'page.noHostnamesYetPickAProviderTo')}</p>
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
          title={tx('ddns', 'page.hostnames')}
          description={tx('ddns', 'page.addAsManyProvidersOrHostnamesAs')}
          action={
            <Button
              size="sm"
              disabled={busy}
              onClick={() => {
                setSheet({ kind: 'add', provider: 'desec' });
              }}
            >
              <PlusIcon /> {tx('ddns', 'ddnsSheet.addHostname')}
            </Button>
          }
        />
        <DataTable
          label={tx('ddns', 'page.dynamicDNSHostnames')}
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
          connections={data.connections}
          knownInterfaces={data.knownInterfaces}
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
              <T
                ns="ddns"
                k="page.delete"
                values={{ value: deleting === undefined ? '' : deleting.hostname !== '' ? deleting.hostname : deleting.section }}
              />
            </DialogTitle>
            <DialogDescription>
              {tx('ddns', 'page.thisRemovesTheHostnameAndItsCredentials')} <span className="font-mono">{ddnsSyntax.config}</span>
              {tx('ddns', 'page.toOnlyPauseUpdatesTurnItOff')}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              variant="ghost"
              onClick={() => {
                setDeleting(undefined);
              }}
            >
              {tx('common', 'cancel')}
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                if (deleting === undefined) return;
                const target = deleting;
                setDeleting(undefined);
                setSheet(undefined);
                const label = target.hostname !== '' ? target.hostname : target.section;
                void applyAndSync(toDeleteChanges(target), tx('ddns', 'page.removed', { label }));
              }}
            >
              {tx('ddns', 'ddnsSheet.delete')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
