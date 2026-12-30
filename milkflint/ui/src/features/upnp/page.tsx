import { tx } from '@/i18n/core';
import { T, useT } from '@/i18n';
// UPnP: letting games and apps open ports on the internet address
// themselves (miniupnpd: UPnP IGD and NAT-PMP/PCP). It opens on the answer:
// on or off, secure mode, and the ports devices have open now (IPv4 ones,
// which Port forwards lists too, and IPv6 ones). Settings are upnpd.config's;
// the open ports come from the router side (milkflint.upnp), live. A warning
// above it all: we advise keeping it off.
import { useSuspenseQuery } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { ChevronRightIcon, EraserIcon, ShieldAlertIcon } from 'lucide-react';
import type { ReactElement, ReactNode } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { type Column, DataTable } from '@/components/data-table';
import { FormSaveBar, SwitchField } from '@/components/form';
import { PageHeader } from '@/components/layout/page-header';
import { MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { PageBoundary } from '@/components/page-boundary';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { useApply } from '@/hooks/use-apply';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { formatDuration } from '@/lib/format';
import { useLive } from '@/lib/query/use-live';
import { pageLink } from '@/lib/router';
import type { Mapping } from './api';
import { toChanges, type UpnpForm, upnpFormSchema } from './model';
import { upnpQueries, useClearUpnpMappings } from './queries';

const link = 'link inline-flex w-fit items-center gap-0.5 text-sm font-medium underline-offset-4';

function Cell({ title, status, children }: { title: string; status: ReactNode; children: ReactNode }): ReactElement {
  return (
    <div className="flex min-w-0 flex-col gap-2 p-5">
      <h2 className="text-sm font-medium text-muted-foreground">{title}</h2>
      <div className="flex min-h-6 items-center">{status}</div>
      <div className="flex flex-col gap-2 text-sm text-foreground">{children}</div>
    </div>
  );
}

/** The answer: on or off as saved, secure mode, and the ports devices have open now. */
function Answer({ saved, mappings }: { saved: UpnpForm; mappings: readonly Mapping[] | undefined }): ReactElement {
  const t = useT('upnp');
  const open = mappings?.length;
  // a device's IPv4 and IPv6 ports count once when it has a name
  const devices = new Set(mappings?.map((m) => m.device ?? m.int_addr)).size;
  return (
    <Card className="gap-0 py-0">
      <div className="grid divide-y md:grid-cols-3 md:divide-x md:divide-y-0">
        <Cell
          title={t('answer.enabled.title')}
          status={
            saved.enabled ? (
              <Badge variant="success">{t('answer.on')}</Badge>
            ) : (
              <Badge variant="secondary">{t('answer.off')}</Badge>
            )
          }
        >
          {saved.enabled ? t('answer.enabled.on') : t('answer.enabled.off')}
        </Cell>
        <Cell
          title={t('answer.secure.title')}
          status={
            saved.secure ? (
              <Badge variant="success">{t('answer.on')}</Badge>
            ) : (
              <Badge variant={saved.enabled ? 'warning' : 'secondary'}>{t('answer.off')}</Badge>
            )
          }
        >
          {saved.secure ? t('answer.secure.on') : t('answer.secure.off')}
        </Cell>
        <Cell
          title={t('answer.open.title')}
          status={
            <span className="text-lg font-semibold tabular">
              {open === undefined ? '–' : t('answer.open.count', { count: open })}
            </span>
          }
        >
          <p>
            {open === undefined
              ? t('answer.open.asking')
              : open === 0
                ? saved.enabled
                  ? t('answer.open.none')
                  : t('answer.open.upnpOff')
                : t('answer.open.byDevices', { count: devices })}
          </p>
          <Link {...pageLink('port-forwards')} className={link}>
            {tx('upnp', 'answer.open.portForwards')}
            <ChevronRightIcon className="size-4" />
          </Link>
        </Cell>
      </div>
    </Card>
  );
}

const expires = (m: Mapping): string =>
  m.remaining === null
    ? tx('upnp', 'ports.closes.restart')
    : tx('upnp', 'leases.remaining', { time: formatDuration(m.remaining) });
const app = (m: Mapping): string => (m.description === '' ? tx('upnp', 'ports.noDescription') : m.description);
const port = (m: Mapping): string => `${m.proto.toLowerCase()} ${String(m.ext_port)}${m.family === 'ipv6' ? ' (IPv6)' : ''}`;
const where = (m: Mapping): string =>
  m.family === 'ipv6' ? `[${m.int_addr}]:${String(m.int_port)}` : `${m.int_addr}:${String(m.int_port)}`;

/** Each column sorts: the port as a number, a device by its name (else its address), and those that close only on a restart last. */
const portColumns: readonly Column<Mapping>[] = [
  // cut short when long, whole in its tooltip
  {
    get label(): string {
      return tx('upnp', 'ports.column.app');
    },
    cell: (m) => <span title={m.description}>{app(m)}</span>,
    sort: app,
    className: 'max-w-56 truncate',
  },
  {
    get label(): string {
      return tx('upnp', 'ports.column.port');
    },
    cell: port,
    sort: (m) => m.ext_port,
    className: 'whitespace-nowrap',
  },
  {
    get label(): string {
      return tx('upnp', 'ports.column.device');
    },
    cell: (m) =>
      m.device === undefined ? (
        <span className="font-mono text-xs break-all">{where(m)}</span>
      ) : (
        <>
          {m.device}
          <span className="ml-2 font-mono text-xs break-all text-muted-foreground">{where(m)}</span>
        </>
      ),
    sort: (m) => m.device ?? m.int_addr,
  },
  {
    get label(): string {
      return tx('upnp', 'ports.column.closes');
    },
    cell: expires,
    sort: (m) => m.remaining ?? undefined,
    get sortLabel(): string {
      return tx('upnp', 'page.closingSoonestFirst');
    },
    className: 'text-muted-foreground',
  },
];

/** The ports devices opened, live, as the router lists them (IPv4, then IPv6): a table on a wide screen, a card each on a phone. */
function OpenPorts({
  mappings,
  enabled,
  onClear,
  error,
}: {
  mappings: readonly Mapping[] | undefined;
  enabled: boolean;
  onClear: () => void;
  /** a Clear all that failed */
  error: Error | null;
}): ReactElement {
  const t = useT('upnp');
  const rows = mappings ?? [];
  return (
    <Card className="pb-0">
      <CardHeading
        title={tx('upnp', 'ports.title')}
        description={
          error === null ? tx('upnp', 'ports.description') : tx('upnp', 'page.couldntClearThem', { message: error.message })
        }
        action={
          <Button variant="outline" size="sm" disabled={rows.length === 0} onClick={onClear}>
            <EraserIcon /> {t('ports.clear')}
          </Button>
        }
      />
      <DataTable
        label={tx('upnp', 'ports.title')}
        columns={portColumns}
        rows={rows}
        rowKey={(m) => `${m.family}-${m.proto}-${m.family === 'ipv6' ? `${m.int_addr}-` : ''}${String(m.ext_port)}`}
        empty={
          mappings === undefined
            ? tx('upnp', 'answer.open.asking')
            : enabled
              ? tx('upnp', 'ports.none')
              : tx('upnp', 'answer.open.upnpOff')
        }
        defaultOrder={tx('upnp', 'defaultOrder.AsTheRouterListsThem')}
        framed={false}
        inset
        wide="md"
      />
    </Card>
  );
}

export function UpnpPage(): ReactElement {
  return (
    <>
      <PageHeader title="UPnP" description={tx('upnp', 'page.letGamesAndAppsOpenPortsThemselves')} />
      <PageBoundary>
        <UpnpBody />
      </PageBoundary>
    </>
  );
}

function UpnpBody(): ReactElement {
  const { data: saved } = useSuspenseQuery(upnpQueries.settings());
  const mappings = useLive(upnpQueries.mappings());
  if (saved === null) return <NotInFirmware />;
  return <UpnpSettings saved={saved} mappings={mappings.data} />;
}

/** Shown whatever the setting: UPnP opens the network to the internet on any device's say-so. */
function NotAdvised(): ReactElement {
  return (
    <Alert variant="warning">
      <ShieldAlertIcon />
      <AlertTitle>{tx('upnp', 'page.uPnPIsntSecureWeAdviseLeavingIt')}</AlertTitle>
      <AlertDescription>
        <p>{tx('upnp', 'page.withItOnAnyAppOnAny')}</p>
        <Button variant="outline" size="sm" className="mt-2" asChild>
          <Link {...pageLink('port-forwards')}>
            {tx('upnp', 'missing.portForwards')} <ChevronRightIcon />
          </Link>
        </Button>
      </AlertDescription>
    </Alert>
  );
}

function NotInFirmware(): ReactElement {
  return (
    <Alert variant="warning">
      <ShieldAlertIcon />
      <AlertTitle>{tx('upnp', 'missing.title')}</AlertTitle>
      <AlertDescription>
        <p>{tx('upnp', 'missing.body')}</p>
        <Button variant="outline" size="sm" className="mt-2" asChild>
          <Link {...pageLink('port-forwards')}>
            {tx('upnp', 'missing.portForwards')} <ChevronRightIcon />
          </Link>
        </Button>
      </AlertDescription>
    </Alert>
  );
}

function UpnpSettings({ saved, mappings }: { saved: UpnpForm; mappings: readonly Mapping[] | undefined }): ReactElement {
  const { state, apply } = useApply();
  const settings = useSettingsForm({ schema: upnpFormSchema, saved, onSave: (values) => apply(toChanges(values)) });
  const { form } = settings;
  const values = useFormValues(form);
  const clear = useClearUpnpMappings();
  const unusual = [
    !values.upnp && tx('upnp', 'more.summary.igdOff'),
    !values.natpmp && tx('upnp', 'more.summary.natpmpOff'),
  ].filter((x) => x !== false);

  return (
    <>
      <div className="flex flex-col gap-4">
        <ApplyStatus state={state} />
        <NotAdvised />
        <Answer saved={saved} mappings={mappings} />
        <div className="grid items-start gap-4 xl:grid-cols-[minmax(0,30rem)_minmax(0,1fr)]">
          <Card>
            <CardHeading title={tx('upnp', 'settings.title')} />
            <CardContent className="flex flex-col">
              <div className="divide-y border-t">
                <form.Field name="enabled">
                  {(field) => (
                    <SwitchField
                      field={field}
                      id="upnp-enabled"
                      label={tx('upnp', 'answer.enabled.title')}
                      hint={tx('upnp', 'page.notAdvisedWithoutItSomeConsolesAnd')}
                    />
                  )}
                </form.Field>
                <form.Field name="secure">
                  {(field) => (
                    <SwitchField
                      field={field}
                      id="upnp-secure"
                      label={tx('upnp', 'answer.secure.title')}
                      hint={tx('upnp', 'secure.hint')}
                      why={<T ns="upnp" k="secure.why" values={{ option: <code className="font-mono">secure_mode</code> }} />}
                    />
                  )}
                </form.Field>
              </div>
              {values.enabled && !values.secure && (
                <Note tone="warning" icon={<ShieldAlertIcon />} className="pb-3">
                  {tx('upnp', 'secure.warning')}
                </Note>
              )}
              <MoreSettings summary={unusual.length > 0 ? unusual.join(', ') : tx('upnp', 'more.summary.bothOn')}>
                <form.Field name="upnp">
                  {(field) => (
                    <SwitchField
                      field={field}
                      id="upnp-upnp"
                      label={tx('upnp', 'igd.label')}
                      hint={tx('upnp', 'igd.hint')}
                      why={<T ns="upnp" k="igd.why" values={{ option: <code className="font-mono">enable_upnp</code> }} />}
                    />
                  )}
                </form.Field>
                <form.Field name="natpmp">
                  {(field) => (
                    <SwitchField
                      field={field}
                      id="upnp-natpmp"
                      label={tx('upnp', 'natpmp.label')}
                      hint={tx('upnp', 'natpmp.hint')}
                      why={<T ns="upnp" k="natpmp.why" values={{ option: <code className="font-mono">enable_natpmp</code> }} />}
                    />
                  )}
                </form.Field>
              </MoreSettings>
            </CardContent>
          </Card>
          <OpenPorts
            mappings={mappings}
            enabled={saved.enabled}
            onClear={() => {
              clear.mutate();
            }}
            error={clear.error}
          />
        </div>
      </div>
      <FormSaveBar settings={settings} busy={state.phase === 'applying'} />
    </>
  );
}
