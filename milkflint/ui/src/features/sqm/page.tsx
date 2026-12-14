import { evaluate } from '@tanstack/react-form';
import { useBlocker, useNavigate } from '@tanstack/react-router';
import { useQuery } from '@tanstack/react-query';
import { SlidersHorizontalIcon, TriangleAlertIcon } from 'lucide-react';
import { lazy, type ReactElement, Suspense, useCallback, useMemo, useRef, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { Tabs, TabPanel } from '@/components/ui/tabs';
import { routeOf, tabFrom, tabLink, useSubPath } from '@/lib/router';
import { ConfirmDialog } from '../firewall/parts';
import { prioritiesField } from './priorities';
import { PrioritySave } from './priority-save';
import { focusAfterRender, whenPresent } from './use-rule-workspace';
import type { Side } from './priority-classes';
import { omittedFields, severalIssue } from './priority-context';
import { PageHeader } from '@/components/layout/page-header';
import { FormSkeleton, LoadError } from '@/components/page-states';
import { PowerSwitch } from '@/components/power-switch';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';
import { useApply } from '@/hooks/use-apply';
import type { Change } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { cpuText } from '@/lib/network-text';
import { cn } from '@/lib/utils';
import { useWed } from '../tuning/use-wed';
import { WedNotice } from '../tuning/wed-notice';
import { advancedData } from './advanced';
import type { TabId } from './advanced-sheet';
import { ShapingNow } from './answer';
import { useSqmLive } from './live';
import { type SqmData, type SqmForm, type SqmErrors, sqmFormSchema, toChanges } from './model';
import { multiQueueThresholdKbit, usesMultiQueue } from './multi-queue';
import { PriorityCard } from './priority-settings';
import { sqmQueries } from './queries';
import { QueuesCard } from './queues';
import { SettingsCard } from './settings';

const AdvancedSheet = lazy(async () => ({ default: (await import('./advanced-sheet')).AdvancedSheet }));
const tabs = [
  { id: 'line', label: 'Your line' },
  { id: 'priorities', label: 'Traffic priorities' },
] as const;
const TITLE = 'Smart Queue';
const DESCRIPTION = 'Keep calls and games responsive when someone else is downloading or uploading.';

// The header's way into the advanced sheet; why it can't open, when it can't
function AdvancedButton({ why, onClick }: { why: string | undefined; onClick: () => void }): ReactElement {
  // aria-disabled rather than disabled: a disabled button gets no pointer events, so no tooltip
  const button = (
    <Button
      variant="outline"
      aria-disabled={why !== undefined}
      className={cn(why !== undefined && 'cursor-not-allowed opacity-50')}
      onClick={() => {
        if (why === undefined) onClick();
      }}
    >
      <SlidersHorizontalIcon />
      Advanced
    </Button>
  );
  if (why === undefined) return button;
  return (
    <Tooltip>
      <TooltipTrigger asChild>{button}</TooltipTrigger>
      <TooltipContent>{why}</TooltipContent>
    </Tooltip>
  );
}

export function SqmPage(): ReactElement {
  const { data, dataUpdatedAt, error, refetch } = useQuery(sqmQueries.settings());
  if (data !== undefined)
    return (
      <SqmSettings
        data={data}
        version={dataUpdatedAt}
        failed={error !== null}
        refresh={() => {
          void refetch();
        }}
      />
    );
  return (
    <>
      <PageHeader title={TITLE} description={DESCRIPTION} actions={<AdvancedButton why="Loading…" onClick={() => undefined} />} />
      {error === null ? (
        <FormSkeleton />
      ) : (
        <LoadError
          error={error}
          retry={() => {
            void refetch();
          }}
        />
      )}
    </>
  );
}

function SqmSettings({
  data,
  version,
  refresh,
  failed,
}: {
  data: SqmData;
  version: number;
  refresh: () => void;
  failed: boolean;
}): ReactElement {
  const tab = tabFrom(useSubPath(), tabs, 'line');
  const navigate = useNavigate();
  const workspace = useRef<{ reveal: (field: keyof SqmErrors) => void; discard: () => void; forget: () => void }>(null);
  const changeTab = useCallback((id: typeof tab) => navigate(tabLink('sqm', id, 'line')), [navigate]);
  const setupLine = useCallback(() => {
    void changeTab('line').then(() => {
      focusAfterRender(() => document.getElementById('downloadMbit'));
    });
  }, [changeTab]);
  const [changed, explain] = useState(false);
  const viewQueues = (side: Side, queue?: number) => {
    void changeTab('line').then(() => {
      // Traffic priorities reads the queues alone. Your line's cards come
      // with its own first reading, a moment after the tab.
      whenPresent(
        () => document.getElementById('sqm-queues'),
        () => {
          focusAfterRender(() => {
            const id = 'queues-' + side;
            const block = document.getElementById('sqm-queues') as HTMLDetailsElement | null;
            if (block) block.open = true;
            const group = document.getElementById(id);
            const target = (queue ?? 0) > 0 ? document.getElementById(id + '-' + String(queue)) : group;
            explain(!target);
            return target ?? group ?? block?.querySelector('summary') ?? document.getElementById('sqm-tab-line');
          });
        },
      );
    });
  };
  const reveal = (field: keyof SqmErrors) => {
    const priority = prioritiesField(field);
    void changeTab(priority ? 'priorities' : 'line').then(() => {
      if (priority) workspace.current?.reveal(field);
      else focusAfterRender(() => document.getElementById(field));
    });
  };
  // hardware offloading with WED turns Smart Queue off; turning it on here turns WED off
  const wed = useWed();
  const { state, apply } = useApply(wed.reload);
  const schema = useMemo(() => sqmFormSchema(data), [data]);
  const changes = (draft: SqmForm) => [...(wed.on && draft.enabled ? wed.offChanges() : []), ...toChanges(draft, data)];
  const loadProblem = failed
    ? 'Saved settings could not be refreshed. Reload before saving.'
    : (data.priorityContext.loadIssue ??
      data.priorityContext.queueIssue ??
      (!data.installed ? 'Install SQM before saving.' : !wed.known ? 'Waiting for hardware offloading settings.' : undefined));
  const [base, setBase] = useState(data.form.rules);
  // The list this page last saved itself. When the saved list comes back as
  // that, nobody else changed it, whatever has been edited here since.
  const [own, setOwn] = useState<SqmForm['rules']>();
  const rulesConflict = (draftRules: SqmForm['rules']) =>
    !evaluate(base, data.form.rules) &&
    !(own !== undefined && evaluate(own, data.form.rules)) &&
    !evaluate(base, draftRules) &&
    !evaluate(data.form.rules, draftRules);
  const settings = useSettingsForm({
    schema,
    saved: data.form,
    // Smart Queue on is WED off: its changes first, so this page's own stand
    onSave: (values) =>
      loadProblem !== undefined ||
      severalIssue(data.priorityContext, values) !== undefined ||
      omittedFields(values, data.form).length > 0 ||
      rulesConflict(values.rules)
        ? { phase: 'failed' }
        : apply(changes(values)).then((end) => {
            if (end.phase === 'done') setOwn(values.rules);
            return end;
          }),
  });
  const { form } = settings;
  const values = useFormValues(form);
  // what stops a save as the draft stands
  const unavailable = loadProblem ?? severalIssue(data.priorityContext, values);
  const conflict = settings.dirty && state.phase !== 'applying' && rulesConflict(values.rules);
  if (!conflict && state.phase !== 'applying' && base !== data.form.rules) setBase(data.form.rules);
  const blocker = useBlocker({
    shouldBlockFn: ({ next }) => routeOf(next.pathname) !== 'sqm',
    disabled: !settings.dirty,
    withResolver: true,
  });
  const priorityEdited = useMemo(
    () => (Object.keys(values) as (keyof SqmForm)[]).some((k) => prioritiesField(k) && !evaluate(values[k], data.form[k])),
    [values, data.form],
  );
  // the advanced sheet, open at a tab
  const [advanced, setAdvanced] = useState<TabId>();
  const live = useSqmLive(
    data,
    version,
    settings.dirty,
    state.phase === 'applying',
    tab === 'priorities',
    !failed && data.priorityContext.loadIssue === undefined && data.priorityContext.queueIssue === undefined,
    // Your line's cards and the advanced sheet's note show where the queues run
    tab === 'line' || advanced !== undefined,
  );
  // the checks as they stand: the multi-queue note and the save bar's
  const errors: SqmErrors = useMemo(() => formErrors(schema, values), [schema, values]);
  // what tc runs against what's saved, once it has lasted past a restart
  const problems =
    live.readings.queues.settling?.confirmed.filter((issue) => issue.side === undefined).map((issue) => issue.evidence) ?? [];
  // Hardware offloading forwards connections in the Ethernet's PPE, past CAKE. Software offloading's
  // fast path still goes through the qdiscs, and MilkFlint's kernel keeps CAKE's per-device fairness
  // with it.
  const offloadOn = data.offloading?.hardware === true;
  const advancedWhy =
    unavailable ??
    (data.queue === undefined
      ? 'Turn Smart Queue on and save first.'
      : settings.dirty
        ? 'Save or revert the changes on this page first.'
        : state.phase === 'applying'
          ? 'Saving…'
          : undefined);
  // multi-queue as saved, and why its queues don't spread over the CPUs now
  const saved = data.form;
  const pppoeLine = data.pppoe !== undefined;
  const mqOn = usesMultiQueue(Math.round(Number(saved.downloadMbit) * 1000), saved.multiQueue, pppoeLine);
  const net = live.data?.net;
  // a download queue per CPU: by the RSS rings, or by packet steering (a PPPoE
  // line's, or an Ethernet line's with RSS off: sqm-scripts' XPS)
  const perCpu = live.data?.directions.some((d) => d.download && d.cpus.some((cpu) => cpu !== undefined)) === true;
  const spreadBy = !mqOn || !perCpu ? undefined : net?.rss?.spreading === true ? 'RSS' : 'packet steering';
  const multiQueueText =
    (saved.multiQueue === 'auto'
      ? `Automatic, ${mqOn ? 'on' : 'off'} at this speed (from ${String(multiQueueThresholdKbit(pppoeLine) / 1000)} Mbit/s${pppoeLine ? ' on PPPoE' : ''})`
      : saved.multiQueue === 'on'
        ? 'On'
        : 'Off') + (spreadBy === undefined ? '' : `, a queue per CPU by ${spreadBy}`);
  const rssNote =
    net !== undefined && net.rss?.spreading !== true && !perCpu
      ? `RSS isn’t spreading downloads now, so they all use one queue${net.rps.length > 0 ? `, and packet steering spreads the rest over ${cpuText(net.rps)}` : ''}.`
      : undefined;
  const sheetData = useMemo(
    () =>
      advanced === undefined || data.queue === undefined
        ? undefined
        : advancedData(data.queue, data.milkflint, data.pppoe !== undefined, data.form.device),
    [advanced, data],
  );
  // the sheet's save: it closes once that went through, and keeps the failure on screen when it didn't
  const submitAdvanced = async (changes: Change[]): Promise<string | undefined> => {
    const end = await apply(changes);
    if (end.phase === 'failed') return end.message;
    setAdvanced(undefined);
    return undefined;
  };

  return (
    <>
      <PageHeader
        title={TITLE}
        description={DESCRIPTION}
        actions={
          <>
            <PowerSwitch
              name="Smart Queue"
              on={values.enabled}
              saved={data.form.enabled}
              onChange={(v) => {
                form.setFieldValue('enabled', v);
              }}
            />
            <AdvancedButton
              why={advancedWhy}
              onClick={() => {
                setAdvanced('down');
              }}
            />
          </>
        }
      />
      {blocker.status === 'blocked' && (
        <ConfirmDialog
          title="Discard your changes?"
          action="Discard and continue"
          onClose={blocker.reset}
          onConfirm={blocker.proceed}
        >
          <p>Leaving Smart Queue discards edits on both tabs. Cancel to keep editing.</p>
        </ConfirmDialog>
      )}
      {advanced !== undefined && sheetData !== undefined && unavailable === undefined && (
        <Suspense fallback={<p role="status">Opening advanced settings…</p>}>
          <AdvancedSheet
            data={sheetData}
            tab={advanced}
            rssNote={rssNote}
            onClose={() => {
              setAdvanced(undefined);
            }}
            onSubmit={submitAdvanced}
          />
        </Suspense>
      )}
      <div className="flex flex-col gap-4">
        <ApplyStatus state={state} />
        <Tabs
          label="Smart Queue"
          prefix="sqm"
          items={tabs}
          value={tab}
          onChange={(id) => {
            void changeTab(id);
          }}
        />
        {data.installed && unavailable !== undefined && (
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
        {!data.installed && (
          <Alert variant="warning">
            <TriangleAlertIcon />
            <AlertTitle>SQM isn&apos;t installed</AlertTitle>
            <AlertDescription>
              The sqm-scripts package is missing from this firmware image: install it with apk or in LuCI, or upgrade to a
              MilkFlint image.
            </AlertDescription>
          </Alert>
        )}
        {wed.on && (
          <WedNotice title="Smart Queue is off: hardware offloading (WED) is on" turningOff={values.enabled}>
            {values.enabled
              ? 'Smart Queue and WED can’t both run: the connections WED forwards in hardware never reach a queue.'
              : 'The router’s chip forwards established connections by itself, and they never reach a queue, so Smart Queue was turned off for it. Its settings are kept, and it comes back when WED is turned off; turning it on here turns WED off instead.'}
          </WedNotice>
        )}
        {!wed.on && offloadOn && values.enabled && !values.offloadOff && (
          <Alert variant="warning">
            <TriangleAlertIcon />
            <AlertTitle>Hardware flow offloading bypasses Smart Queue</AlertTitle>
            <AlertDescription>
              Once a connection is offloaded, the Ethernet forwards its packets itself and CAKE never sees them, so shaping
              won&apos;t work. Software offloading is fine with Smart Queue.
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
            </AlertDescription>
          </Alert>
        )}
        {values.enabled && data.pppoe !== undefined && values.device !== data.pppoe && (
          <Alert variant="warning">
            <TriangleAlertIcon />
            <AlertTitle>Smart Queue shapes the port under PPPoE</AlertTitle>
            <AlertDescription>
              Your internet connection is PPPoE, but Smart Queue shapes {values.device}, where CAKE sees only PPPoE frames and
              can&apos;t read the packets inside them: Fair share per device, ECN marks, the upload ACK filter and priorities
              don&apos;t work there. The session&apos;s own device, {data.pppoe}, carries the same traffic as plain IP packets.
              <Button
                size="sm"
                variant="outline"
                className="mt-2"
                onClick={() => {
                  if (data.pppoe !== undefined) form.setFieldValue('device', data.pppoe);
                }}
              >
                Shape {data.pppoe} instead
              </Button>
            </AlertDescription>
          </Alert>
        )}
        <TabPanel prefix="sqm" id="line" value={tab}>
          {tab === 'line' && (
            <div className="flex flex-col gap-4">
              <ShapingNow
                advanced={
                  advancedWhy === undefined
                    ? () => {
                        setAdvanced('down');
                      }
                    : undefined
                }
                live={live}
                problems={problems}
                savedOn={data.form.enabled}
                enabled={values.enabled}
              />
              <SettingsCard form={form} values={values} data={data} errors={errors} />
              <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border bg-card px-5 py-3 text-sm shadow-xs">
                <span>
                  Saved · Automatic {saved.automatic ? 'on' : 'off'} · Custom rules {saved.custom ? 'on' : 'off'}
                  {priorityEdited ? ' · Unsaved priority changes' : ''}
                </span>
                <Button
                  variant="link"
                  type="button"
                  onClick={() => {
                    void changeTab('priorities');
                  }}
                >
                  Traffic priorities
                </Button>
              </div>
              {changed && (
                <p role="status" className="text-sm">
                  The selected queue is no longer shown. Check the current queues below.
                </p>
              )}
              {live.data !== undefined && (live.data.directions.length > 0 || live.readings.queues.state === 'Unavailable') && (
                <QueuesCard
                  live={live.data}
                  multiQueue={multiQueueText}
                  spread={spreadBy !== undefined}
                  rssNote={live.data.directions.length > 0 ? rssNote : undefined}
                  advanced={{
                    why: advancedWhy,
                    open: () => {
                      setAdvanced('down');
                    },
                  }}
                />
              )}
            </div>
          )}
        </TabPanel>
        <TabPanel prefix="sqm" id="priorities" value={tab}>
          <div className="flex flex-col gap-4">
            <PriorityCard
              ref={workspace}
              visible={tab === 'priorities'}
              viewQueues={viewQueues}
              setup={setupLine}
              advanced={
                advancedWhy === undefined
                  ? () => {
                      setAdvanced('down');
                    }
                  : undefined
              }
              readings={live.readings}
              refresh={refresh}
              form={form}
              values={values}
              data={data}
              errors={errors}
            />
          </div>
        </TabPanel>
      </div>
      <PrioritySave
        settings={settings}
        values={values}
        saved={saved}
        errors={errors}
        wed={wed.on && values.enabled}
        problem={conflict ? 'Resolve the changed rule list before saving.' : unavailable}
        changes={() => changes(schema.parse(values))}
        reveal={reveal}
        discard={() => {
          workspace.current?.discard();
          settings.discard();
        }}
        busy={state.phase === 'applying'}
      />
    </>
  );
}
