import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { evaluate } from '@tanstack/react-form';
import { useBlocker } from '@tanstack/react-router';
import { useQuery } from '@tanstack/react-query';
import { TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useMemo, useRef, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { PageHeader } from '@/components/layout/page-header';
import { FormSkeleton, LoadError } from '@/components/page-states';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { useApply } from '@/hooks/use-apply';
import { formErrors } from '@/lib/form/errors';
import { keepEdits, useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { routeOf } from '@/lib/router';
import { ConfirmDialog } from '../firewall/parts';
import { ReviewSave } from '../sqm/review-save';
import { useLineQueues } from '../sqm/use-queue-readings';
import { useWed } from '../tuning/use-wed';
import { WedNotice } from '../tuning/wed-notice';
import { loadPriorities } from './api';
import {
  isOn,
  type PriorityData,
  type PriorityErrors,
  type PriorityForm,
  priorityFormSchema,
  severalIssue,
  toChanges,
} from './model';
import { omittedFields } from './priority-context';
import { PriorityCard } from './priority-settings';
import { priorityQueries } from './queries';
import { usePriorityReadings } from './use-priority-readings';
import { WithoutQueue } from './without-queue';

const titleText = (): string => tx('priorities', 'page.trafficPrioritiesDSCP');
const descriptionText = (): string => tx('priorities', 'page.markCallsAndGamesToGoFirst');

const labels: Record<keyof PriorityForm, string> = {
  get automatic(): string {
    return tx('priorities', 'page.automaticPriorities');
  },
  get custom(): string {
    return tx('priorities', 'page.customRules');
  },
  get rules(): string {
    return tx('priorities', 'page.priorityRules');
  },
  get presets(): string {
    return tx('priorities', 'page.applicationPresets');
  },
  get p2p(): string {
    return tx('priorities', 'page.p2PTransfers');
  },
  get downloads(): string {
    return tx('priorities', 'page.largeDownloads');
  },
  get p2pPeers(): string {
    return tx('priorities', 'page.peersInASwarm');
  },
  get p2pMinMbit(): string {
    return tx('priorities', 'page.minimumSwarmSpeed');
  },
  get lineMbit(): string {
    return tx('priorities', 'page.downloadSpeed');
  },
  get trustDevices(): string {
    return tx('priorities', 'page.deviceTrust');
  },
  get trustExceptions(): string {
    return tx('priorities', 'page.trustExceptions');
  },
  get watchPriority(): string {
    return tx('priorities', 'page.priorityAlerts');
  },
  get repair(): string {
    return tx('priorities', 'page.repairQueueSettings');
  },
  get multiQueue(): string {
    return tx('priorities', 'page.smartQueuesMultiQueue');
  },
  get offloadOff(): string {
    return tx('priorities', 'page.turnOffHardwareOffloading');
  },
};
const automaticFields: readonly (keyof PriorityForm)[] = ['downloads', 'p2p', 'p2pMinMbit', 'p2pPeers', 'lineMbit'];

export function PrioritiesPage(): ReactElement {
  const { data, dataUpdatedAt, error, refetch } = useQuery(priorityQueries.settings());
  const refresh = () => {
    void refetch();
  };
  if (data !== undefined) return <Priorities data={data} version={dataUpdatedAt} failed={error !== null} refresh={refresh} />;
  return (
    <>
      <PageHeader title={titleText()} description={descriptionText()} />
      {error === null ? <FormSkeleton /> : <LoadError error={error} retry={refresh} />}
    </>
  );
}

function Priorities({
  data,
  version,
  refresh,
  failed,
}: {
  data: PriorityData;
  version: number;
  refresh: () => void;
  failed: boolean;
}): ReactElement {
  const workspace = useRef<{ reveal: (field: keyof PriorityErrors) => void; discard: () => void; forget: () => void }>(null);
  const wed = useWed();
  const { state, apply } = useApply(wed.reload);
  const busy = state.phase === 'applying';
  const schema = useMemo(() => priorityFormSchema(data), [data]);
  const changes = (draft: PriorityForm, from = data) => [
    // WED goes with what it had turned off, Smart Queue among them: its
    // changes first, so this page's own stand
    ...(wed.on && draft.offloadOff ? wed.offChanges() : []),
    ...toChanges(wed.on ? { ...draft, offloadOff: false } : draft, from),
  ];
  const problemWith = ({ sqm }: PriorityData, draft: PriorityForm): string | undefined =>
    failed
      ? tx('priorities', 'page.savedSettingsCouldNotBeRefreshedReload')
      : (sqm.loadIssue ??
        sqm.priorities.issue ??
        severalIssue(sqm, draft) ??
        (wed.known ? undefined : tx('priorities', 'page.waitingForHardwareOffloadingSettings')));
  const [base, setBase] = useState(data.form.rules);
  // The list this page last saved itself. When the saved list comes back as
  // that, nobody else changed it, whatever has been edited here since.
  const [own, setOwn] = useState<PriorityForm['rules']>();
  const rulesConflict = (draftRules: PriorityForm['rules'], savedRules = data.form.rules) =>
    !evaluate(base, savedRules) &&
    !(own !== undefined && evaluate(own, savedRules)) &&
    !evaluate(base, draftRules) &&
    !evaluate(savedRules, draftRules);
  const settings = useSettingsForm({
    schema,
    saved: data.form,
    onSave: async (draft) => {
      // Smart Queue saves to the same queue, from another page and perhaps
      // another browser: start from what the router has now.
      const now = await loadPriorities().catch(() => data);
      const next = keepEdits(draft, data.form, now.form);
      if (
        problemWith(now, next) !== undefined ||
        omittedFields(next, now.form).length > 0 ||
        rulesConflict(draft.rules, now.form.rules)
      ) {
        refresh();
        return { phase: 'failed' };
      }
      const end = await apply(changes(next, now));
      if (end.phase === 'done') setOwn(next.rules);
      return end;
    },
  });
  const { form } = settings;
  const values = useFormValues(form);
  const saved = data.form;
  // what stops a save as the draft stands
  const unavailable = problemWith(data, values);
  const conflict = settings.dirty && !busy && rulesConflict(values.rules);
  if (!conflict && !busy && base !== saved.rules) setBase(saved.rules);
  const blocker = useBlocker({
    shouldBlockFn: ({ next }) => routeOf(next.pathname) !== 'priorities',
    disabled: !settings.dirty,
    withResolver: true,
  });
  const queues = useLineQueues(data.sqm, version, busy);
  const readings = usePriorityReadings(
    data,
    version,
    settings.dirty,
    busy,
    queues,
    !failed && data.sqm.loadIssue === undefined && data.sqm.priorities.issue === undefined,
  );
  const errors: PriorityErrors = useMemo(() => formErrors(schema, values), [schema, values]);
  const omitted = useMemo(() => omittedFields(values, saved), [values, saved]);

  const { sqm } = data;
  const active = isOn(values);
  const wasActive = isOn(saved);
  // Offloaded in hardware, a connection's packets never reach these rules,
  // with or without Smart Queue. Software offloading's still do.
  const offloaded = wed.on || sqm.offloading?.hardware === true;
  const offloadOff = (
    <Button
      size="sm"
      variant="outline"
      className="mt-2"
      onClick={() => {
        form.setFieldValue('offloadOff', true);
      }}
    >
      {tx('priorities', 'page.turnHardwareOffloadingOffWhenISave')}
    </Button>
  );
  const managed = active && sqm.queue !== undefined && !sqm.priorities.several && (!sqm.priorities.attached || values.repair);

  return (
    <>
      <PageHeader title={titleText()} description={descriptionText()} />
      {blocker.status === 'blocked' && (
        <ConfirmDialog
          title={tx('priorities', 'page.discardYourChanges')}
          action={tx('priorities', 'page.actionDiscardAndContinue')}
          onClose={blocker.reset}
          onConfirm={blocker.proceed}
        >
          <p>{tx('priorities', 'page.leavingTrafficPrioritiesDiscardsYourEditsCancel')}</p>
        </ConfirmDialog>
      )}
      <div className="flex flex-col gap-4">
        <ApplyStatus state={state} />
        {unavailable !== undefined && (
          <Alert variant="warning">
            <TriangleAlertIcon />
            <AlertTitle>{tx('priorities', 'page.checkSavedSettings')}</AlertTitle>
            <AlertDescription>
              {unavailable}{' '}
              <Button
                variant="link"
                type="button"
                onClick={() => {
                  refresh();
                  wed.reload();
                }}
              >
                {tx('priorities', 'page.retry')}
              </Button>
            </AlertDescription>
          </Alert>
        )}
        {conflict && (
          <Alert variant="warning">
            <TriangleAlertIcon />
            <AlertTitle>{tx('priorities', 'page.priorityRulesChangedElsewhere')}</AlertTitle>
            <AlertDescription>
              {tx('priorities', 'page.checkTheSavedListBeforeReplacingIt')}
              <div className="flex flex-wrap gap-3">
                <Button
                  variant="outline"
                  type="button"
                  onClick={() => {
                    form.setFieldValue('rules', saved.rules);
                    setBase(saved.rules);
                    workspace.current?.forget();
                  }}
                >
                  {tx('priorities', 'page.useSavedRules')}
                </Button>
                <Button
                  variant="outline"
                  type="button"
                  onClick={() => {
                    setBase(saved.rules);
                  }}
                >
                  {tx('priorities', 'page.keepMyRuleList')}
                </Button>
              </div>
              <details>
                <summary className="cursor-pointer">{tx('priorities', 'page.savedRulesInOrder')}</summary>
                <pre className="font-mono text-xs wrap-anywhere whitespace-pre-wrap">{JSON.stringify(saved.rules, null, 2)}</pre>
              </details>
            </AlertDescription>
          </Alert>
        )}
        {wed.on && (
          <WedNotice
            title={tx('priorities', 'page.trafficPrioritiesIsPausedHardwareOffloadingWED')}
            turningOff={values.offloadOff}
          >
            {values.offloadOff ? (
              tx('priorities', 'page.theRoutersChipForwardsTheConnectionsWED')
            ) : (
              <>
                {tx('priorities', 'page.theRoutersChipForwardsEstablishedConnectionsBy')} {active && offloadOff}
              </>
            )}
          </WedNotice>
        )}
        {!wed.on && offloaded && active && !values.offloadOff && (
          <Alert variant="warning">
            <TriangleAlertIcon />
            <AlertTitle>{tx('priorities', 'page.hardwareFlowOffloadingSkipsTheseRules')}</AlertTitle>
            <AlertDescription>
              <T ns="priorities" k="page.onceAConnectionIsOffloadedTheEthernet" values={{ offloadOff }} />
            </AlertDescription>
          </Alert>
        )}
        {!sqm.form.enabled && !offloaded && (
          <Card>
            <CardContent>
              <WithoutQueue restored={readings.lan.status?.restored} />
            </CardContent>
          </Card>
        )}
        <PriorityCard
          ref={workspace}
          readings={readings}
          refresh={refresh}
          form={form}
          values={values}
          data={data}
          errors={errors}
        />
      </div>
      <ReviewSave
        settings={settings}
        values={values}
        saved={saved}
        labels={labels}
        errors={errors}
        problem={conflict ? tx('priorities', 'page.resolveTheChangedRuleListBeforeSaving') : unavailable}
        blocked={omitted.length > 0}
        issues={(close) =>
          omitted.length > 0 && (
            <section className="grid gap-2">
              <h3 className="font-semibold">{tx('priorities', 'page.pausingWouldLeaveTheseEditsUnsaved')}</h3>
              <p>
                <T
                  ns="priorities"
                  k="page.keepEditingTurnsTheRelevantSwitchBack"
                  values={{ value: omitted.map((k) => labels[k]).join(', ') }}
                />
              </p>
              <div className="flex flex-wrap gap-2">
                <Button
                  type="button"
                  variant="outline"
                  onClick={() => {
                    const automatic = omitted.some((k) => automaticFields.includes(k));
                    if (automatic) form.setFieldValue('automatic', true);
                    if (!active && (!automatic || omitted.some((k) => k === 'rules' || k === 'presets')))
                      form.setFieldValue('custom', true);
                    close();
                  }}
                >
                  {tx('priorities', 'page.keepEditing')}
                </Button>
                <Button
                  type="button"
                  variant="outline"
                  className="h-auto min-h-9 max-w-full whitespace-normal"
                  onClick={() => {
                    for (const key of omitted) form.setFieldValue(key, saved[key]);
                    close();
                  }}
                >
                  {tx('priorities', 'page.discardTheseEditsAndPause')}
                </Button>
              </div>
            </section>
          )
        }
        effects={
          <>
            {managed && <p>{tx('priorities', 'page.setsSmartQueuesQueueToCAKEDiffserv4')}</p>}
            {!active && wasActive && (
              <p>
                {tx('priorities', 'page.pausesClassification')}
                {sqm.queue !== undefined && tx('priorities', 'page.andRestoresTheQueueSettingsStillManaged')}
                {tx('priorities', 'page.savedRulesAndPresetsStayAvailable')}
              </p>
            )}
            {wed.on && values.offloadOff && <p>{tx('priorities', 'page.turningOffWEDAlsoRestoresPreviouslyEnabled')}</p>}
          </>
        }
        changes={() => changes(schema.parse(values))}
        reveal={(field) => {
          workspace.current?.reveal(field);
        }}
        discard={() => {
          workspace.current?.discard();
          settings.discard();
        }}
        busy={busy || settings.saving}
      />
    </>
  );
}
