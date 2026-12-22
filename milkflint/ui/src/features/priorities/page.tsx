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

const TITLE = 'Traffic priorities (DSCP)';
const DESCRIPTION = 'Mark calls and games to go first, and big transfers to wait.';

const labels: Record<keyof PriorityForm, string> = {
  automatic: 'Automatic priorities',
  custom: 'Custom rules',
  rules: 'Priority rules',
  presets: 'Application presets',
  p2p: 'P2P transfers',
  downloads: 'Large downloads',
  p2pPeers: 'Peers in a swarm',
  p2pMinMbit: 'Minimum swarm speed',
  lineMbit: 'Download speed',
  trustDevices: 'Device trust',
  trustExceptions: 'Trust exceptions',
  watchPriority: 'Priority alerts',
  repair: 'Repair queue settings',
  multiQueue: 'Smart Queue’s multi-queue',
  offloadOff: 'Turn off hardware offloading',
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
      <PageHeader title={TITLE} description={DESCRIPTION} />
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
      ? 'Saved settings could not be refreshed. Reload before saving.'
      : (sqm.loadIssue ??
        sqm.priorities.issue ??
        severalIssue(sqm, draft) ??
        (wed.known ? undefined : 'Waiting for hardware offloading settings.'));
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
      Turn hardware offloading off when I save
    </Button>
  );
  const managed = active && sqm.queue !== undefined && !sqm.priorities.several && (!sqm.priorities.attached || values.repair);

  return (
    <>
      <PageHeader title={TITLE} description={DESCRIPTION} />
      {blocker.status === 'blocked' && (
        <ConfirmDialog
          title="Discard your changes?"
          action="Discard and continue"
          onClose={blocker.reset}
          onConfirm={blocker.proceed}
        >
          <p>Leaving Traffic priorities discards your edits. Cancel to keep editing.</p>
        </ConfirmDialog>
      )}
      <div className="flex flex-col gap-4">
        <ApplyStatus state={state} />
        {unavailable !== undefined && (
          <Alert variant="warning">
            <TriangleAlertIcon />
            <AlertTitle>Check saved settings</AlertTitle>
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
                Retry
              </Button>
            </AlertDescription>
          </Alert>
        )}
        {conflict && (
          <Alert variant="warning">
            <TriangleAlertIcon />
            <AlertTitle>Priority rules changed elsewhere</AlertTitle>
            <AlertDescription>
              Check the saved list before replacing it. Other edits are kept.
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
                  Use saved rules
                </Button>
                <Button
                  variant="outline"
                  type="button"
                  onClick={() => {
                    setBase(saved.rules);
                  }}
                >
                  Keep my rule list
                </Button>
              </div>
              <details>
                <summary className="cursor-pointer">Saved rules in order</summary>
                <pre className="font-mono text-xs wrap-anywhere whitespace-pre-wrap">{JSON.stringify(saved.rules, null, 2)}</pre>
              </details>
            </AlertDescription>
          </Alert>
        )}
        {wed.on && (
          <WedNotice title="Traffic priorities is paused: hardware offloading (WED) is on" turningOff={values.offloadOff}>
            {values.offloadOff ? (
              'The router’s chip forwards the connections WED takes over by itself, and they never reach these rules.'
            ) : (
              <>
                The router’s chip forwards established connections by itself, and they never reach these rules, so nothing is
                marked. Your settings are kept. {active && offloadOff}
              </>
            )}
          </WedNotice>
        )}
        {!wed.on && offloaded && active && !values.offloadOff && (
          <Alert variant="warning">
            <TriangleAlertIcon />
            <AlertTitle>Hardware flow offloading skips these rules</AlertTitle>
            <AlertDescription>
              Once a connection is offloaded, the Ethernet forwards its packets itself, so nothing is marked while it&apos;s on.
              Software offloading is fine.
              {offloadOff}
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
        problem={conflict ? 'Resolve the changed rule list before saving.' : unavailable}
        blocked={omitted.length > 0}
        issues={(close) =>
          omitted.length > 0 && (
            <section className="grid gap-2">
              <h3 className="font-semibold">Pausing would leave these edits unsaved</h3>
              <p>
                {omitted.map((k) => labels[k]).join(', ')}. Keep editing turns the relevant switch back on in this draft.
                Discarding only these edits keeps the saved settings for later.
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
                  Keep editing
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
                  Discard these edits and pause
                </Button>
              </div>
            </section>
          )
        }
        effects={
          <>
            {managed && (
              <p>
                Sets Smart Queue’s queue to CAKE Diffserv4 on upload and download, enables download wash and restores marks on
                replies. Later LuCI changes can affect these settings.
              </p>
            )}
            {!active && wasActive && (
              <p>
                Pauses classification
                {sqm.queue !== undefined && ' and restores the queue settings still managed by traffic priorities'}. Saved rules
                and presets stay available.
              </p>
            )}
            {wed.on && values.offloadOff && (
              <p>
                Turning off WED also restores previously enabled queues and remembered firewall offload settings. Device limits
                apply again. Restart the router for the Wi-Fi driver change.
              </p>
            )}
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
