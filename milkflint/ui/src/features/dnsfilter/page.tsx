import { formatLocale } from '@/i18n/intl';
import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// Filtered Milk, MilkFlint's own DNS filter: blocks ads, trackers and
// harmful sites for every device by the names they look up, from lists
// chosen here. The switch and the
// actions (pause, update now, your own rules, a list of your own) take effect
// at once; the lists, the schedule and the rest save together from the save
// bar. It's in alpha: its title says so, with a drop of milk beside it.
import { useQuery, useSuspenseQuery } from '@tanstack/react-query';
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
import { listText } from '@/lib/format';
import { pageLink } from '@/lib/router';
import { errorMessage } from '@/lib/utils';
import { type DnsFilterData, type DnsFilterStatus, enableFilter, pause, updateNow } from './api';
import { deviceControlQueries } from '../device-control/queries';
import { ConfirmDialog } from '../firewall/parts';
import { ChoicesCard } from './choices-card';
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
import { dnsFilterQueries, useAfterRound, useFilterWrite, useHousehold } from './queries';
import { UnappliedNote } from './unapplied-note';
import { Rules } from './rules';
import { alsoOnFor, appsBlockedFor, everyone } from './who';

/** What the Alpha tag beside the title means: said in every theme, not behind a "?". */
const alphaText = (): string => tx('dnsfilter', 'page.alphaFilteredMilkIsExperimentalNewAnd');

export function DnsFilterPage(): ReactElement {
  return (
    <>
      <PageHeader
        title={tx('dnsfilter', 'page.filteredMilk')}
        mark={<MilkDrop />}
        tag={<AlphaBadge />}
        description={tx('dnsfilter', 'page.everyDeviceAsksTheRouterForA')}
        status={alphaText()}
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
      {status.data?.enabled === true && <Choices />}
      {status.data?.enabled === true && <Rules />}
      {status.data?.enabled === true && <Insights />}
      <SkipNote />
    </div>
  );
}

function Choices(): ReactElement {
  const household = useHousehold();
  const names = new Map(household.who.map((w) => [w.id, w.name]));
  return (
    <>
      <UnappliedNote name={(id) => names.get(id) ?? id} />
      <ChoicesCard {...household} />
    </>
  );
}

const tones = { good: 'success', busy: 'info', warn: 'warning', bad: 'destructive', off: 'secondary' } as const;

export function StatusCard({ status }: { status: DnsFilterStatus | undefined }): ReactElement {
  const write = useFilterWrite();
  const [failed, setFailed] = useState<string>();
  const [asking, setAsking] = useState(false);
  const { household, milkflint } = useHousehold();
  const blockedNow = useQuery(deviceControlQueries.status()).data?.blockNow ?? {};
  const kept = appsBlockedFor(milkflint, Object.keys(blockedNow), household.devices);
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
        <CardHeading
          icon={FilterIcon}
          title={tx('dnsfilter', 'page.status')}
          description={tx('dnsfilter', 'page.readingWhatTheFilterIsDoing')}
        />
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
        status={
          <Badge variant={tones[d.tone]}>{status.enabled ? tx('dnsfilter', 'lists.on') : tx('dnsfilter', 'model.off')}</Badge>
        }
        action={
          <Switch
            aria-label={tx('dnsfilter', 'page.filteredMilk')}
            checked={status.enabled}
            disabled={write.isPending || !status.installed}
            onCheckedChange={(on) => {
              // off, no app is blocked: said before it happens
              if (!on && kept.length > 0) setAsking(true);
              else run(() => enableFilter(on));
            }}
          />
        }
      />
      {asking && (
        <ConfirmDialog
          title={tx('dnsfilter', 'turnOff.title')}
          action={tx('dnsfilter', 'turnOff.action')}
          onConfirm={() => {
            setAsking(false);
            run(() => enableFilter(false));
          }}
          onClose={() => {
            setAsking(false);
          }}
        >
          <p>{tx('dnsfilter', 'turnOff.apps', { names: listText(kept) })}</p>
          <p>{tx('dnsfilter', 'turnOff.kept')}</p>
        </ConfirmDialog>
      )}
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
            <AlertTitle>{tx('dnsfilter', 'page.notChanged')}</AlertTitle>
            <AlertDescription>{failed}</AlertDescription>
          </Alert>
        )}
        {status.enabled && (
          <>
            <div className="text-sm text-muted-foreground tabular">
              {front !== null && front.index !== null
                ? tx('dnsfilter', 'page.namesWithBlockRulesAcrossLists', {
                    value: front.entries.toLocaleString(formatLocale()),
                    lists: String(front.lists),
                  })
                : ''}
              {update !== null
                ? tx('dnsfilter', 'page.lastUpdateOn', {
                    value: whenText(update.at),
                    value2:
                      update.result === 'swapped'
                        ? tx('dnsfilter', 'page.newListsInUse')
                        : update.result === 'kept'
                          ? tx('dnsfilter', 'page.keptTheListsInUseSomeDidnt')
                          : update.result === 'refused'
                            ? tx('dnsfilter', 'page.refusedNotEnoughMemory')
                            : tx('dnsfilter', 'page.itDidntWork'),
                  })
                : tx('dnsfilter', 'page.noUpdateYet')}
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
                  <PlayIcon /> {tx('dnsfilter', 'page.filterAgainPausedFor')} {sinceText(front?.paused ?? 0)})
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
                    <PauseIcon /> {tx('dnsfilter', 'page.pause10Minutes')}
                  </Button>
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() => {
                      run(() => pause(3600));
                    }}
                    disabled={write.isPending}
                  >
                    <PauseIcon /> {tx('dnsfilter', 'page.pauseAnHour')}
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
                <T
                  ns="dnsfilter"
                  k="page.updateTheListsNow"
                  values={{
                    value:
                      write.isPending || updating !== null ? <LoaderCircleIcon className="animate-spin" /> : <RefreshCwIcon />,
                  }}
                />
              </Button>
            </div>
            <p className="text-sm text-muted-foreground">{tx('dnsfilter', 'page.aSiteDoesntWorkPauseTryIt')}</p>
          </>
        )}
        {!status.enabled && status.adguardhome && (
          <Note tone="info" icon={<InfoIcon />}>
            {tx('dnsfilter', 'page.adGuardHomeIsOnOnlyOneOf')}{' '}
            <Link {...pageLink('adguardhome')} className="underline">
              {tx('dnsfilter', 'page.itsPage')}
            </Link>{' '}
            {tx('dnsfilter', 'page.toUseThisOne')}
          </Note>
        )}
      </CardContent>
    </Card>
  );
}

function Settings({ data, status }: { data: DnsFilterData; status: DnsFilterStatus | undefined }): ReactElement {
  const { sections, catalog } = data;
  const { state, apply } = useApply();
  const { devices } = useHousehold().household;
  const theirs = useMemo(() => alsoOnFor(everyone(sections, devices)), [sections, devices]);
  const saved = useMemo(() => toForm(sections, catalog), [sections, catalog]);
  const schema = useMemo(() => formSchema(catalog, theirs), [catalog, theirs]);
  const settings = useSettingsForm({
    schema,
    saved,
    onSave: (f): Promise<ApplyState> => apply(toChanges(f, sections, catalog)),
  });
  const { form } = settings;
  const f = useFormValues(form);
  const summary = `${f.mode === 'observe' ? tx('dnsfilter', 'model.watchingOnly') : tx('dnsfilter', 'page.blocking')}, ${
    f.answer === 'nxdomain' ? tx('dnsfilter', 'page.noSuchName') : tx('dnsfilter', 'page.anEmptyAnswer')
  }`;
  return (
    <>
      <Lists form={form} catalog={catalog} status={status} theirs={theirs} />
      <Card>
        <CardHeading
          icon={SlidersHorizontalIcon}
          title={tx('dnsfilter', 'page.updatesAndWhatItDoes')}
          description={tx('dnsfilter', 'page.whenTheListsAreFetchedAgainAnd')}
        />
        <CardContent className="flex flex-col">
          <div className="divide-y border-t">
            <form.Field name="schedule">
              {(field) => (
                <SelectField
                  field={field}
                  label={tx('dnsfilter', 'page.updateTheLists')}
                  hint={tx('dnsfilter', 'page.theBigListsChangeAboutOnceA')}
                  options={SCHEDULES.map((s) => ({ value: s, label: SCHEDULE_LABELS[s] }))}
                />
              )}
            </form.Field>
            {f.schedule !== 'never' && (
              <form.Field name="time">
                {(field) => (
                  <TextField
                    field={field}
                    label={tx('dnsfilter', 'page.at')}
                    hint={tx('dnsfilter', 'page.theTimeOfDayTheHourAnd')}
                  />
                )}
              </form.Field>
            )}
            {f.schedule === 'weekly' && (
              <form.Field name="day">
                {(field) => (
                  <SelectField
                    field={field}
                    label={tx('dnsfilter', 'lists.on')}
                    options={[
                      tx('dnsfilter', 'page.sunday'),
                      tx('dnsfilter', 'page.monday'),
                      tx('dnsfilter', 'page.tuesday'),
                      tx('dnsfilter', 'page.wednesday'),
                      tx('dnsfilter', 'page.thursday'),
                      tx('dnsfilter', 'page.friday'),
                      tx('dnsfilter', 'page.saturday'),
                    ].map((label, i) => ({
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
                  label={tx('dnsfilter', 'page.ifItStopsWorking')}
                  hint={
                    f.fallback === 'block'
                      ? tx('dnsfilter', 'page.lookupsFailUntilItsBackNothingGets')
                      : tx('dnsfilter', 'page.yourDevicesGetAnswersFromTheRouter')
                  }
                  options={[
                    { value: 'open', label: tx('dnsfilter', 'page.letLookupsThrough') },
                    { value: 'block', label: tx('dnsfilter', 'page.blockUntilItsBack') },
                  ]}
                />
              )}
            </form.Field>
            <form.Field name="mode">
              {(field) => (
                <SegmentedField
                  field={field}
                  label={tx('dnsfilter', 'lists.whatItDoes')}
                  hint={
                    f.mode === 'observe'
                      ? tx('dnsfilter', 'page.itCountsWhatItWouldBlockAnd')
                      : tx('dnsfilter', 'page.blockedNamesGetNoAddressSoThe')
                  }
                  options={[
                    { value: 'block', label: tx('dnsfilter', 'page.block') },
                    { value: 'observe', label: tx('dnsfilter', 'page.watchOnly') },
                  ]}
                />
              )}
            </form.Field>
          </div>
          <MoreSettings title={tx('dnsfilter', 'page.advanced')} summary={summary}>
            <div className="divide-y border-t">
              <form.Field name="answer">
                {(field) => (
                  <SegmentedField
                    field={field}
                    label={tx('dnsfilter', 'page.aBlockedNameGets')}
                    options={[
                      { value: 'null', label: tx('dnsfilter', 'page.anEmptyAnswer0000') },
                      { value: 'nxdomain', label: tx('dnsfilter', 'page.noSuchName2') },
                    ]}
                  />
                )}
              </form.Field>
              <form.Field name="ttl">
                {(field) => (
                  <TextField
                    field={field}
                    label={tx('dnsfilter', 'page.howLongDevicesKeepThatAnswer')}
                    hint={tx('dnsfilter', 'page.secondsShortSoANameYouLet')}
                  />
                )}
              </form.Field>
              <form.Field name="canaryFirefox">
                {(field) => (
                  <SwitchField
                    field={field}
                    label={tx('dnsfilter', 'page.keepBrowsersUsingTheRoutersDNS')}
                    hint={tx('dnsfilter', 'page.tellsBrowsersThatWouldUseTheirOwn')}
                    why={tx('dnsfilter', 'page.whyFirefoxAsksFor')}
                  />
                )}
              </form.Field>
              <form.Field name="canaryRelay">
                {(field) => (
                  <SwitchField
                    field={field}
                    label={tx('dnsfilter', 'page.turnOffPrivateRelaysThatSkipIt')}
                    hint={tx('dnsfilter', 'page.tellsPhonesAndComputersThatThisNetwork')}
                    why={tx('dnsfilter', 'page.whyAppleDevicesAsk')}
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
                  label={tx('dnsfilter', 'page.countLookups')}
                  hint={tx('dnsfilter', 'page.askedAndBlockedCountedEveryFiveMinutes')}
                />
              )}
            </form.Field>
            <form.Field name="statsNames">
              {(field) => (
                <SwitchField
                  field={field}
                  label={tx('dnsfilter', 'page.keepTheBusiestNamesAndDevices')}
                  hint={tx('dnsfilter', 'page.theMostBlockedAndAskedNamesAnd')}
                />
              )}
            </form.Field>
            <form.Field name="recent">
              {(field) => (
                <SwitchField
                  field={field}
                  label={tx('dnsfilter', 'page.keepTheLastLookups')}
                  hint={tx('dnsfilter', 'page.theLast2000WithTheDevice')}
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
    <Note tone="info" icon={<InfoIcon />} title={tx('dnsfilter', 'page.devicesThatSkipFilteredMilk')}>
      {tx('dnsfilter', 'page.aDeviceWithItsOwnDNSServer')}{' '}
      <Link {...pageLink('dns')} className="underline">
        {tx('dnsfilter', 'page.dNSPage')}
      </Link>{' '}
      {tx('dnsfilter', 'page.sendEveryLookupToTheRouterAnd')}
    </Note>
  );
}
