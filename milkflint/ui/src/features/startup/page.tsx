import { tx } from '@/i18n/core';
import { carryOn } from '@/i18n/intl';
import { T } from '@/i18n/react';
// Startup: LuCI's System → Startup. Services: every script in /etc/init.d
// in start order, whether procd runs it now, whether it starts at boot (a
// switch), and Start, Restart, Reload and Stop; stopping or turning off one
// the router can't do without asks first, saying what would go. Local
// startup: /etc/rc.local, the commands run once the router has started.
// The tab is in the address (#/startup/local).
import { useSuspenseQuery } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import { LoaderCircleIcon, SearchIcon, TerminalIcon } from 'lucide-react';
import { type ReactElement, useCallback, useMemo, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { type Column, DataTable } from '@/components/data-table';
import { PageHeader } from '@/components/layout/page-header';
import { Note } from '@/components/note';
import { PageBoundary } from '@/components/page-boundary';
import { SaveBar } from '@/components/save-bar';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Switch } from '@/components/ui/switch';
import { TabPanel, Tabs } from '@/components/ui/tabs';
import { Textarea } from '@/components/ui/textarea';
import type { ApplyState } from '@/hooks/use-apply';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { tabFrom, tabLink, useSubPath } from '@/lib/router';
import { errorMessage } from '@/lib/utils';
import { type InitAction, RC_LOCAL } from './api';
import { consequence, describeService, rcLocalFormSchema, rcLocalText, type Service } from './model';
import { startupQueries, useRunInit, useSaveRcLocal } from './queries';

type Tab = 'services' | 'local';
const TABS: readonly { id: Tab; label: string }[] = [
  {
    id: 'services',
    get label(): string {
      return tx('startup', 'page.services');
    },
  },
  {
    id: 'local',
    get label(): string {
      return tx('startup', 'page.localStartup');
    },
  },
];

const RUN: readonly { action: InitAction; label: string }[] = [
  {
    action: 'start',
    get label(): string {
      return tx('startup', 'page.start');
    },
  },
  {
    action: 'restart',
    get label(): string {
      return tx('startup', 'page.restart');
    },
  },
  {
    action: 'reload',
    get label(): string {
      return tx('common', 'reload');
    },
  },
  {
    action: 'stop',
    get label(): string {
      return tx('startup', 'page.stop');
    },
  },
];

const done: Readonly<Record<InitAction, string>> = {
  get start(): string {
    return tx('startup', 'page.started');
  },
  get restart(): string {
    return tx('startup', 'page.restarted');
  },
  get reload(): string {
    return tx('startup', 'page.reloaded');
  },
  get stop(): string {
    return tx('startup', 'page.stopped');
  },
  get enable(): string {
    return tx('startup', 'page.startsAtBoot');
  },
  get disable(): string {
    return tx('startup', 'page.offAtBoot');
  },
};

/** procd says whether it runs now only for the services it keeps running; the others run once. */
function Now({ s }: { s: Service }): ReactElement {
  if (s.running === true) return <Badge variant="success">{tx('startup', 'page.running')}</Badge>;
  return (
    <span className="text-xs text-muted-foreground">
      {s.running === false ? tx('startup', 'page.notRunning') : tx('startup', 'page.runsOnce')}
    </span>
  );
}

const orderOf = (s: Service): ReactElement => (
  <span className="text-muted-foreground tabular">{s.start === undefined ? '–' : String(s.start).padStart(2, '0')}</span>
);

function ServiceName({ s }: { s: Service }): ReactElement {
  const what = describeService(s.name);
  return (
    <span className="flex min-w-0 flex-col">
      <span className="font-medium">{s.name}</span>
      {what !== undefined && <span className="text-xs text-muted-foreground">{what}</span>}
    </span>
  );
}

/** What it's doing: one action of one service at a time. */
interface Pending {
  name: string;
  action: InitAction;
}

function ServicesTab({ onStatus }: { onStatus: (s: ApplyState) => void }): ReactElement {
  const { data: all } = useSuspenseQuery(startupQueries.services());
  const { mutateAsync } = useRunInit();
  const [filter, setFilter] = useState('');
  const [pending, setPending] = useState<Pending>();
  const [asking, setAsking] = useState<Pending>();

  const run = useCallback(
    async ({ name, action }: Pending): Promise<void> => {
      setAsking(undefined);
      setPending({ name, action });
      onStatus({ phase: 'applying' });
      try {
        // procd starts and stops in the background: the list is read again a second later
        await mutateAsync({ name, action });
        onStatus({ phase: 'done', nothingChanged: false, title: `${done[action]} ${name}` });
      } catch (err) {
        onStatus({ phase: 'failed', title: tx('startup', 'page.couldntAction', { action, name }), message: errorMessage(err) });
      } finally {
        setPending(undefined);
      }
    },
    [onStatus, mutateAsync],
  );
  // stopping one the router needs, or turning it off at boot, asks first
  const ask = useCallback(
    (p: Pending): void => {
      if ((p.action === 'stop' || p.action === 'disable') && consequence(p.name) !== undefined) setAsking(p);
      else void run(p);
    },
    [run],
  );

  // the parts of a row, for the table's cells and a narrow screen's cards
  const parts = useMemo(() => {
    const busy = pending !== undefined;
    return {
      boot: (s: Service): ReactElement => (
        <Switch
          checked={s.enabled}
          disabled={busy}
          aria-label={tx('startup', 'page.startsAtBoot2', { name: s.name })}
          onCheckedChange={(on) => {
            ask({ name: s.name, action: on ? 'enable' : 'disable' });
          }}
        />
      ),
      run: (s: Service): ReactElement => (
        <div className="flex flex-wrap justify-end gap-1">
          {RUN.map(({ action, label }) => (
            <Button
              key={action}
              variant="outline"
              size="sm"
              className="h-7 px-2 text-xs"
              disabled={busy}
              aria-label={`${label} ${s.name}`}
              onClick={() => {
                ask({ name: s.name, action });
              }}
            >
              {pending?.name === s.name && pending.action === action && <LoaderCircleIcon className="animate-spin" />}
              {label}
            </Button>
          ))}
        </div>
      ),
    };
  }, [pending, ask]);

  const columns = useMemo(
    (): readonly Column<Service>[] => [
      {
        label: tx('startup', 'page.order'),
        cell: orderOf,
        sort: (s) => s.start,
        title: tx('startup', 'page.itsPlaceInTheStartOrderAt'),
        className: 'w-16',
      },
      { label: tx('startup', 'page.service'), cell: (s) => <ServiceName s={s} />, sort: (s) => s.name },
      {
        label: tx('startup', 'page.now'),
        cell: (s) => <Now s={s} />,
        sort: (s) => (s.running === undefined ? undefined : s.running ? 0 : 1),
      },
      { label: tx('startup', 'page.atBoot'), cell: parts.boot, sort: (s) => (s.enabled ? 0 : 1) },
      { label: tx('startup', 'page.run'), hidden: true, cell: parts.run, className: 'text-right' },
    ],
    [parts],
  );

  const words = filter.trim().toLowerCase();
  const rows = words === '' ? all : all.filter((s) => `${s.name} ${describeService(s.name) ?? ''}`.toLowerCase().includes(words));
  const atBoot = all.filter((s) => s.enabled).length;
  const running = all.filter((s) => s.running === true).length;
  const stopping = asking === undefined ? undefined : consequence(asking.name);

  return (
    <Card className="pb-0">
      <CardHeading
        title={tx('startup', 'page.services')}
        description={tx('startup', 'page.whatTheRouterRunsFromEtcInit')}
        status={tx('startup', 'page.serviceTotals', { atBoot, total: all.length, running })}
        action={
          <div className="relative">
            <SearchIcon className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground" />
            <Input
              type="search"
              aria-label={tx('startup', 'page.findAService')}
              placeholder={tx('startup', 'page.findAService')}
              className="h-8 w-48 pl-8"
              value={filter}
              onChange={(e) => {
                setFilter(e.target.value);
              }}
            />
          </div>
        }
      />
      <DataTable
        label={tx('startup', 'page.services')}
        columns={columns}
        rows={rows}
        rowKey={(s) => s.name}
        empty={words === '' ? tx('startup', 'page.noServices') : tx('startup', 'page.noServiceMatches', { value: filter.trim() })}
        initialSort={{ id: 'Order', desc: false }}
        card={(s) => (
          <div className="flex flex-col gap-2 px-5 py-3 text-sm">
            <div className="flex items-start justify-between gap-3">
              <ServiceName s={s} />
              {parts.boot(s)}
            </div>
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="flex items-center gap-3 text-xs text-muted-foreground">
                <span>
                  <T ns="startup" k="page.order2" values={{ value: orderOf(s) }} />
                </span>
                <Now s={s} />
              </span>
              {parts.run(s)}
            </div>
          </div>
        )}
        framed={false}
        inset
        wide="lg"
      />
      <Dialog
        open={asking !== undefined}
        onOpenChange={(open) => {
          if (!open) setAsking(undefined);
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>
              {asking?.action === 'disable'
                ? tx('startup', 'page.turnOffAtBoot', { name: asking.name })
                : tx('startup', 'page.stop2', { value: asking?.name ?? '' })}
            </DialogTitle>
            <DialogDescription>
              {stopping}{' '}
              {asking?.action === 'disable'
                ? tx('startup', 'page.fromTheNextBootOnUntilIts')
                : tx('startup', 'page.untilItsStartedAgainOrTheRouter')}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              variant="ghost"
              onClick={() => {
                setAsking(undefined);
              }}
            >
              {tx('common', 'cancel')}
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                if (asking !== undefined) void run(asking);
              }}
            >
              {asking?.action === 'disable' ? tx('startup', 'page.turnOffAtBoot2') : tx('startup', 'page.stop')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </Card>
  );
}

function LocalStartupTab({ onStatus }: { onStatus: (s: ApplyState) => void }): ReactElement {
  const { data: saved } = useSuspenseQuery(startupQueries.rcLocal());
  const write = useSaveRcLocal();
  const settings = useSettingsForm({
    schema: rcLocalFormSchema,
    saved: { text: saved },
    onSave: async ({ text }) => {
      onStatus({ phase: 'applying' });
      try {
        await write.mutateAsync({ text: rcLocalText(text), before: saved });
        onStatus({ phase: 'done', nothingChanged: false, note: tx('startup', 'page.itRunsAtTheNextBoot') });
      } catch (err) {
        onStatus({ phase: 'failed', message: errorMessage(err) });
      }
    },
  });
  const { form } = settings;
  const { text } = useFormValues(form);
  return (
    <Card>
      <CardHeading
        title={tx('startup', 'page.localStartup')}
        description={
          <>
            {tx('startup', 'page.commandsOfYourOwnRunOnceAs')} <span className="font-mono text-xs">{RC_LOCAL}</span>
            {tx('startup', 'page.putThemBefore')} <span className="font-mono text-xs">{tx('startup', 'page.exit0')}</span>.
          </>
        }
      />
      <CardContent className="flex flex-col gap-3">
        <form.Field name="text">
          {(field) => (
            <Textarea
              value={field.state.value}
              rows={16}
              spellCheck={false}
              autoCapitalize="none"
              autoCorrect="off"
              aria-label={RC_LOCAL}
              className="font-mono text-xs"
              onChange={(e) => {
                field.handleChange(e.target.value);
              }}
              onBlur={field.handleBlur}
            />
          )}
        </form.Field>
        <Note tone="info" icon={<TerminalIcon />}>
          {tx('startup', 'page.aCommandThatKeepsRunningHoldsUp')} <span className="font-mono text-xs">&amp;</span>
          {carryOn(tx('startup', 'page.toRunItInTheBackground'))}
        </Note>
      </CardContent>
      <SaveBar
        // what's written: Unix line ends and one newline at the end, so only a real change shows
        visible={rcLocalText(text) !== rcLocalText(saved)}
        busy={write.isPending}
        invalid={false}
        onSave={settings.save}
        onRevert={settings.discard}
      />
    </Card>
  );
}

export function StartupPage(): ReactElement {
  const navigate = useNavigate();
  const tab = tabFrom(useSubPath(), TABS, 'services');
  const [status, setStatus] = useState<ApplyState>({ phase: 'idle' });
  return (
    <>
      <PageHeader title={tx('startup', 'page.startup')} description={tx('startup', 'page.theServicesTheRouterRunsAndYour')} />
      <div className="flex flex-col gap-4">
        <ApplyStatus state={status} />
        <Tabs
          label={tx('startup', 'page.startup')}
          prefix="startup"
          items={TABS}
          value={tab}
          onChange={(t) => {
            void navigate(tabLink('startup', t, 'services'));
          }}
        />
        <TabPanel prefix="startup" id="services" value={tab}>
          <PageBoundary>
            <ServicesTab onStatus={setStatus} />
          </PageBoundary>
        </TabPanel>
        <TabPanel prefix="startup" id="local" value={tab}>
          <PageBoundary>
            <LocalStartupTab onStatus={setStatus} />
          </PageBoundary>
        </TabPanel>
      </div>
    </>
  );
}
