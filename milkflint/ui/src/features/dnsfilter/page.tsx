// Filtered Milk, MilkFlint's own DNS filter: blocks ads, trackers and
// harmful sites for every device by the names they look up, from lists
// chosen here. The switch and the
// actions (pause, update now, your own rules, a list of your own) take effect
// at once; the lists, the schedule and the rest save together from the save
// bar. It's in alpha: its title says so, with a drop of milk beside it.
import { useSuspenseQuery } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import {
  FilterIcon,
  InfoIcon,
  LoaderCircleIcon,
  PauseIcon,
  PlayIcon,
  RefreshCwIcon,
  ShieldAlertIcon,
  SlidersHorizontalIcon,
} from 'lucide-react';
import { type ReactElement, useMemo, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { AlphaBadge } from '@/components/experimental';
import { FormSaveBar, SegmentedField, SelectField, SwitchField, TextField } from '@/components/form';
import { PageHeader } from '@/components/layout/page-header';
import { MilkDrop } from '@/components/milk-drop';
import { MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { PageBoundary } from '@/components/page-boundary';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Switch } from '@/components/ui/switch';
import { type ApplyState, useApply } from '@/hooks/use-apply';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { useLive } from '@/lib/query/use-live';
import { pageLink } from '@/lib/router';
import { errorMessage } from '@/lib/utils';
import { type DnsFilterData, type DnsFilterStatus, enableFilter, pause, updateNow } from './api';
import { Insights } from './insights';
import { Lists } from './lists';
import {
  describe,
  formSchema,
  SCHEDULE_LABELS,
  SCHEDULES,
  sinceText,
  toChanges,
  toForm,
  updatingText,
  usingText,
  whenText,
} from './model';
import { dnsFilterQueries, useAfterRound, useFilterWrite } from './queries';
import { Rules } from './rules';

/** What the Alpha tag beside the title means: said in every theme, not behind a "?". */
const ALPHA =
  'Alpha: Filtered Milk is experimental, new and still changing. If it gives you trouble, turn it off, and your devices’ lookups go straight to the router’s DNS.';

export function DnsFilterPage(): ReactElement {
  return (
    <>
      <PageHeader
        title="Filtered Milk"
        mark={<MilkDrop />}
        tag={<AlphaBadge />}
        description="Every device asks the router for a site’s address before it connects. Filtered Milk works at that first step, at the DNS level: it checks each name against the lists you turn on and answers “nothing there” for the ones on them, so ads, trackers and harmful sites never load, on every device, with nothing to install."
        status={ALPHA}
      />
      <PageBoundary>
        <Body />
      </PageBoundary>
    </>
  );
}

function Body(): ReactElement {
  const { data } = useSuspenseQuery(dnsFilterQueries.settings());
  const status = useLive(dnsFilterQueries.status());
  return (
    <div className="flex flex-col gap-4">
      <StatusCard status={status.data} />
      <Settings data={data} status={status.data} />
      {status.data?.enabled === true && <Rules />}
      {status.data?.enabled === true && <Insights />}
      <SkipNote />
    </div>
  );
}

const tones = { good: 'success', busy: 'info', warn: 'warning', bad: 'destructive', off: 'secondary' } as const;

export function StatusCard({ status }: { status: DnsFilterStatus | undefined }): ReactElement {
  const write = useFilterWrite();
  const [failed, setFailed] = useState<string>();
  // what a round of updates changed is read again once it ends
  useAfterRound(status?.updating, status?.front?.index);
  const run = (what: () => Promise<void>): void => {
    setFailed(undefined);
    write.mutateAsync(what).catch((err: unknown) => {
      setFailed(errorMessage(err));
    });
  };
  if (status === undefined) {
    return (
      <Card>
        <CardHeading icon={FilterIcon} title="Status" description="Reading what the filter is doing…" />
      </Card>
    );
  }
  const d = describe(status);
  const front = status.front;
  const update = status.update;
  const paused = (front?.paused ?? 0) > 0;
  const using = usingText(status.using);
  // a round of updates under way (none said by an older router)
  const updating = status.updating ?? null;
  return (
    <Card>
      <CardHeading
        icon={FilterIcon}
        title={d.title}
        description={d.sentence}
        status={<Badge variant={tones[d.tone]}>{status.enabled ? 'On' : 'Off'}</Badge>}
        action={
          <Switch
            aria-label="Filtered Milk"
            checked={status.enabled}
            disabled={write.isPending || !status.installed}
            onCheckedChange={(on) => {
              run(() => enableFilter(on));
            }}
          />
        }
      />
      <CardContent className="flex flex-col gap-3">
        {updating !== null && (
          <p className="flex items-center gap-2 text-sm" role="status">
            <LoaderCircleIcon className="size-4 shrink-0 animate-spin" aria-hidden />
            {updatingText(updating)}
          </p>
        )}
        {failed !== undefined && (
          <Alert variant="destructive">
            <ShieldAlertIcon />
            <AlertTitle>Not changed</AlertTitle>
            <AlertDescription>{failed}</AlertDescription>
          </Alert>
        )}
        {status.enabled && (
          <>
            <div className="text-sm text-muted-foreground tabular">
              {front !== null && front.index !== null
                ? `${front.entries.toLocaleString('en')} names with block rules across ${String(front.lists)} lists. `
                : ''}
              {update !== null
                ? `Last update on ${whenText(update.at)}: ${
                    update.result === 'swapped'
                      ? 'new lists in use'
                      : update.result === 'kept'
                        ? 'kept the lists in use (some didn’t come; it tries again)'
                        : update.result === 'refused'
                          ? 'refused, not enough memory'
                          : 'it didn’t work'
                  }.`
                : 'No update yet.'}
            </div>
            {using !== undefined && <div className="text-sm text-muted-foreground tabular">{using}</div>}
            <div className="flex flex-wrap gap-2">
              {paused ? (
                <Button
                  size="sm"
                  variant="outline"
                  onClick={() => {
                    run(() => pause(0));
                  }}
                  disabled={write.isPending}
                >
                  <PlayIcon /> Filter again (paused for {sinceText(front?.paused ?? 0)})
                </Button>
              ) : (
                <>
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() => {
                      run(() => pause(600));
                    }}
                    disabled={write.isPending}
                  >
                    <PauseIcon /> Pause 10 minutes
                  </Button>
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() => {
                      run(() => pause(3600));
                    }}
                    disabled={write.isPending}
                  >
                    <PauseIcon /> Pause an hour
                  </Button>
                </>
              )}
              <Button
                size="sm"
                variant="outline"
                onClick={() => {
                  run(updateNow);
                }}
                disabled={write.isPending || updating !== null}
              >
                {write.isPending || updating !== null ? <LoaderCircleIcon className="animate-spin" /> : <RefreshCwIcon />} Update
                the lists now
              </Button>
            </div>
            <p className="text-sm text-muted-foreground">
              A site doesn’t work? Pause, try it, and let its name through under Your own rules.
            </p>
          </>
        )}
        {!status.enabled && status.adguardhome && (
          <Note tone="info" icon={<InfoIcon />}>
            AdGuard Home is on. Only one of them can filter your devices’ lookups: turn AdGuard Home off on{' '}
            <Link {...pageLink('adguardhome')} className="underline">
              its page
            </Link>{' '}
            to use this one.
          </Note>
        )}
      </CardContent>
    </Card>
  );
}

function Settings({ data, status }: { data: DnsFilterData; status: DnsFilterStatus | undefined }): ReactElement {
  const { sections, catalog } = data;
  const { state, apply } = useApply();
  const saved = useMemo(() => toForm(sections, catalog), [sections, catalog]);
  const schema = useMemo(() => formSchema(catalog), [catalog]);
  const settings = useSettingsForm({
    schema,
    saved,
    onSave: (f): Promise<ApplyState> => apply(toChanges(f, sections, catalog)),
  });
  const { form } = settings;
  const f = useFormValues(form);
  const summary = `${f.mode === 'observe' ? 'Watching only' : 'Blocking'}, ${
    f.answer === 'nxdomain' ? '“no such name”' : 'an empty answer'
  }`;
  return (
    <>
      <Lists form={form} catalog={catalog} status={status} />
      <Card>
        <CardHeading
          icon={SlidersHorizontalIcon}
          title="Updates and what it does"
          description="When the lists are fetched again, and what happens if the filter stops."
        />
        <CardContent className="flex flex-col">
          <div className="divide-y border-t">
            <form.Field name="schedule">
              {(field) => (
                <SelectField
                  field={field}
                  label="Update the lists"
                  hint="The big lists change about once a day: more often costs only a small check."
                  options={SCHEDULES.map((s) => ({ value: s, label: SCHEDULE_LABELS[s] }))}
                />
              )}
            </form.Field>
            {f.schedule !== 'never' && (
              <form.Field name="time">
                {(field) => <TextField field={field} label="At" hint="The time of day (the hour and minute every few hours)." />}
              </form.Field>
            )}
            {f.schedule === 'weekly' && (
              <form.Field name="day">
                {(field) => (
                  <SelectField
                    field={field}
                    label="On"
                    options={['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'].map((label, i) => ({
                      value: String(i),
                      label,
                    }))}
                  />
                )}
              </form.Field>
            )}
            <form.Field name="fallback">
              {(field) => (
                <SegmentedField
                  field={field}
                  label="If it stops working"
                  hint={
                    f.fallback === 'block'
                      ? 'Lookups fail until it’s back: nothing gets through unfiltered.'
                      : 'Your devices get answers from the router, unfiltered, until it’s back.'
                  }
                  options={[
                    { value: 'open', label: 'Let lookups through' },
                    { value: 'block', label: 'Block until it’s back' },
                  ]}
                />
              )}
            </form.Field>
            <form.Field name="mode">
              {(field) => (
                <SegmentedField
                  field={field}
                  label="What it does"
                  hint={
                    f.mode === 'observe'
                      ? 'It counts what it would block, and lets everything through: a way to try a list.'
                      : 'Blocked names get no address, so the ad or tracker never loads.'
                  }
                  options={[
                    { value: 'block', label: 'Block' },
                    { value: 'observe', label: 'Watch only' },
                  ]}
                />
              )}
            </form.Field>
          </div>
          <MoreSettings title="Advanced" summary={summary}>
            <div className="divide-y border-t">
              <form.Field name="answer">
                {(field) => (
                  <SegmentedField
                    field={field}
                    label="A blocked name gets"
                    options={[
                      { value: 'null', label: 'An empty answer (0.0.0.0)' },
                      { value: 'nxdomain', label: '“No such name”' },
                    ]}
                  />
                )}
              </form.Field>
              <form.Field name="ttl">
                {(field) => (
                  <TextField
                    field={field}
                    label="How long devices keep that answer"
                    hint="Seconds. Short, so a name you let through works again soon."
                  />
                )}
              </form.Field>
              <form.Field name="canaryFirefox">
                {(field) => (
                  <SwitchField
                    field={field}
                    label="Keep browsers using the router’s DNS"
                    hint="Tells browsers that would use their own encrypted DNS not to, so the filter sees their lookups."
                    why="Firefox asks for the name use-application-dns.net before it switches to its own encrypted DNS. On, the filter answers “no such name”, the sign Firefox takes from a network that filters, and its lookups stay with the router. Pages load as before. It doesn’t change a browser someone has set to encrypted DNS by hand, or an app with DNS of its own built in."
                  />
                )}
              </form.Field>
              <form.Field name="canaryRelay">
                {(field) => (
                  <SwitchField
                    field={field}
                    label="Turn off private relays that skip it"
                    hint="Tells phones and computers that this network filters, so a private relay steps aside here."
                    why="Apple devices ask for mask.icloud.com and mask-h2.icloud.com before they use iCloud Private Relay. On, the filter answers “no such name”, one of the answers Apple gives networks for this, and the relay stays off on this network only; the device shows its own notice. Sites then see your home’s address in Safari, and Mail may ask before it loads pictures (“Unable to load remote content privately”). Off, a device using the relay sends Safari’s lookups past the filter."
                  />
                )}
              </form.Field>
            </div>
          </MoreSettings>
          <div className="divide-y border-t">
            <form.Field name="stats">
              {(field) => (
                <SwitchField
                  field={field}
                  label="Count lookups"
                  hint="Asked and blocked, counted every five minutes for the last day: the chart in What it is doing, below. Kept in the router’s memory only."
                />
              )}
            </form.Field>
            <form.Field name="statsNames">
              {(field) => (
                <SwitchField
                  field={field}
                  label="Keep the busiest names and devices"
                  hint="The most blocked and asked names, and devices by their lookups: Busiest, in What it is doing below. In memory only, gone at a restart."
                />
              )}
            </form.Field>
            <form.Field name="recent">
              {(field) => (
                <SwitchField
                  field={field}
                  label="Keep the last lookups"
                  hint="The last 2,000, with the device and what was done: The last lookups, in What it is doing below. In memory only; never written to storage or the log."
                />
              )}
            </form.Field>
          </div>
          <ApplyStatus state={state} />
        </CardContent>
      </Card>
      <FormSaveBar settings={settings} busy={state.phase === 'applying'} />
    </>
  );
}

/** Devices that skip the filter: what can, and where it's closed. */
function SkipNote(): ReactElement {
  return (
    <Note tone="info" icon={<InfoIcon />} title="Devices that skip Filtered Milk">
      A device with its own DNS server set, or its own encrypted DNS, doesn’t ask the router. Catch the first on the{' '}
      <Link {...pageLink('dns')} className="underline">
        DNS page
      </Link>{' '}
      (send every lookup to the router) and block the encrypted kind there too. Devices given another DNS server by DHCP skip it
      by your choice.
    </Note>
  );
}
