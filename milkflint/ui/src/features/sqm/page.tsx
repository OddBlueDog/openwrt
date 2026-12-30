import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { Link, useBlocker, useNavigate } from '@tanstack/react-router';
import { useQuery } from '@tanstack/react-query';
import { ChevronRightIcon, SlidersHorizontalIcon, TriangleAlertIcon } from 'lucide-react';
import { lazy, type ReactElement, Suspense, useEffect, useMemo, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { focusAfterRender, whenPresent } from '@/lib/focus';
import { pageLink, routeOf, useSubPath } from '@/lib/router';
import { ConfirmDialog } from '../firewall/parts';
import { ReviewSave } from './review-save';
import { PageHeader } from '@/components/layout/page-header';
import { FormSkeleton, LoadError } from '@/components/page-states';
import { PowerSwitch } from '@/components/power-switch';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';
import { useApply } from '@/hooks/use-apply';
import type { Change } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';
import { keepEdits, useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { cpuText } from '@/lib/network-text';
import { cn } from '@/lib/utils';
import { useWed } from '../tuning/use-wed';
import { WedNotice } from '../tuning/wed-notice';
import { advancedData } from './advanced';
import type { TabId } from './advanced-sheet';
import { ShapingNow } from './answer';
import { loadSqm } from './api';
import { useSqmLive } from './live';
import { severalQueuesText } from './managed';
import { type SqmData, type SqmForm, type SqmErrors, sqmFormSchema, toChanges } from './model';
import { multiQueueThresholdKbit, usesMultiQueue } from './multi-queue';
import { sqmQueries } from './queries';
import { useVarying } from './use-varying';
import { QueuesCard } from './queues';
import { SettingsCard } from './settings';

const AdvancedSheet = lazy(async () => ({ default: (await import('./advanced-sheet')).AdvancedSheet }));
const titleText = (): string => tx('sqm', 'page.title');
const descriptionText = (): string => tx('sqm', 'page.keepCallsAndGamesResponsiveWhenSomeone');

const labels: Record<keyof SqmForm, string> = {
  get enabled(): string {
    return tx('sqm', 'page.title');
  },
  get section(): string {
    return tx('sqm', 'page.queueSection');
  },
  get device(): string {
    return tx('sqm', 'page.internetDevice');
  },
  get downloadMbit(): string {
    return tx('sqm', 'page.downloadLimit');
  },
  get uploadMbit(): string {
    return tx('sqm', 'page.uploadLimit');
  },
  get speedMode(): string {
    return tx('sqm', 'varying.mode');
  },
  get downloadMinMbit(): string {
    return tx('sqm', 'varying.downloadMin');
  },
  get downloadMaxMbit(): string {
    return tx('sqm', 'varying.downloadMax');
  },
  get uploadMinMbit(): string {
    return tx('sqm', 'varying.uploadMin');
  },
  get uploadMaxMbit(): string {
    return tx('sqm', 'varying.uploadMax');
  },
  get delayMs(): string {
    return tx('sqm', 'varying.delay');
  },
  get reflectors(): string {
    return tx('sqm', 'varying.servers');
  },
  get prioritise(): string {
    return tx('sqm', 'page.queueMode');
  },
  get link(): string {
    return tx('sqm', 'link.label');
  },
  get latency(): string {
    return tx('sqm', 'latency.label');
  },
  get uploadMemory(): string {
    return tx('sqm', 'page.uploadMemory');
  },
  get ackFilter(): string {
    return tx('sqm', 'sheet.chip.ackFilter');
  },
  get perDevice(): string {
    return tx('sqm', 'more.perDevice');
  },
  get multiQueue(): string {
    return tx('sqm', 'sheet.mq.label');
  },
  get restoreDscp(): string {
    return tx('sqm', 'page.replyRestoration');
  },
  get offloadOff(): string {
    return tx('sqm', 'page.turnOffHardwareOffloading');
  },
  get rttTrack(): string {
    return tx('sqm', 'page.roundTripMeasurement');
  },
  get rwndClamp(): string {
    return tx('sqm', 'page.downloadAllowance');
  },
};

/** What keeps a draft from being saved, besides its fields' own errors. */
function savedProblem({ loadIssue, priorities, installed }: SqmData, enabled: boolean): string | undefined {
  if (loadIssue !== undefined) return loadIssue;
  if (priorities.issue !== undefined) return priorities.issue;
  if (!installed) return tx('sqm', 'page.installSQMBeforeSaving');
  return priorities.on && priorities.several && (enabled || priorities.othersShape) ? severalQueuesText() : undefined;
}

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
      {tx('sqm', 'page.advanced')}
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

// Traffic priorities was a tab here. Old links and bookmarks still open it.
export function SqmPage(): ReactElement | null {
  const moved = useSubPath().split('/')[0] === 'priorities';
  const navigate = useNavigate();
  useEffect(() => {
    if (moved) void navigate({ ...pageLink('priorities'), replace: true });
  }, [moved, navigate]);
  return moved ? null : <SmartQueue />;
}

function SmartQueue(): ReactElement {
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
      <PageHeader
        title={titleText()}
        description={descriptionText()}
        actions={<AdvancedButton why={tx('sqm', 'page.advancedWhy.loading')} onClick={() => undefined} />}
      />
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
  const sub = useSubPath();
  const [changed, explain] = useState(false);
  // hardware offloading with WED turns Smart Queue off; turning it on here turns WED off
  const wed = useWed();
  const { state, apply } = useApply(wed.reload);
  const schema = useMemo(() => sqmFormSchema(data), [data]);
  const changes = (draft: SqmForm, from = data) => [
    ...(wed.on && draft.enabled ? wed.offChanges() : []),
    ...toChanges(draft, from),
  ];
  const problemWith = (now: SqmData, draft: SqmForm): string | undefined =>
    failed
      ? tx('sqm', 'page.savedSettingsCouldNotBeRefreshedReload')
      : (savedProblem(now, draft.enabled) ?? (wed.known ? undefined : tx('sqm', 'page.waitingForHardwareOffloadingSettings')));
  const settings = useSettingsForm({
    schema,
    saved: data.form,
    // Smart Queue on is WED off: its changes first, so this page's own stand
    onSave: async (draft) => {
      // Traffic priorities saves to the same queue, from another page and
      // perhaps another browser: start from what the router has now.
      const now = await loadSqm().catch(() => data);
      const next = keepEdits(draft, data.form, now.form);
      if (problemWith(now, next) !== undefined) {
        refresh();
        return { phase: 'failed' };
      }
      return apply(changes(next, now));
    },
  });
  const { form } = settings;
  const values = useFormValues(form);
  // what stops a save as the draft stands
  const unavailable = problemWith(data, values);
  const blocker = useBlocker({
    shouldBlockFn: ({ next }) => routeOf(next.pathname) !== 'sqm',
    disabled: !settings.dirty,
    withResolver: true,
  });
  // the advanced sheet, open at a tab
  const [advanced, setAdvanced] = useState<TabId>();
  const live = useSqmLive(data, version, state.phase === 'applying');
  const varying = useVarying(data.form.enabled && data.form.speedMode === 'varying');
  // the checks as they stand: the multi-queue note and the save bar's
  const errors: SqmErrors = useMemo(() => formErrors(schema, values), [schema, values]);
  // what tc runs against what's saved, once it has lasted past a restart
  const problems =
    live.queues.settling?.confirmed.filter((issue) => issue.side === undefined).map((issue) => issue.evidence) ?? [];
  // Hardware offloading forwards connections in the Ethernet's PPE, past CAKE. Software offloading's
  // fast path still goes through the qdiscs, and MilkFlint's kernel keeps CAKE's per-device fairness
  // with it.
  const offloadOn = data.offloading?.hardware === true;
  const advancedWhy =
    unavailable ??
    (data.queue === undefined
      ? tx('sqm', 'page.advancedWhy.noQueue')
      : settings.dirty
        ? tx('sqm', 'page.advancedWhy.dirty')
        : state.phase === 'applying'
          ? tx('sqm', 'page.advancedWhy.saving')
          : undefined);
  // Links from Traffic priorities to a part of this page.
  const canOpen = advancedWhy === undefined;
  const [arrived, arrive] = useState<string>();
  if (arrived !== sub && (sub !== 'advanced' || canOpen)) {
    arrive(sub);
    if (sub === 'advanced') setAdvanced('down');
  }
  useEffect(() => {
    const [part, side, queue] = sub.split('/');
    if (part === 'setup') focusAfterRender(() => document.getElementById('downloadMbit'));
    else if (part === 'mode') focusAfterRender(() => document.getElementById('mode'));
    else if (part === 'queues')
      // The cards come with the page's first reading, a moment after it.
      whenPresent(
        () => document.getElementById('sqm-queues'),
        () => {
          focusAfterRender(() => {
            const block = document.getElementById('sqm-queues') as HTMLDetailsElement | null;
            if (block) block.open = true;
            const id = 'queues-' + (side ?? '');
            const group = document.getElementById(id);
            const target = queue !== undefined && queue !== '0' ? document.getElementById(id + '-' + queue) : group;
            explain(!target);
            return target ?? group ?? block?.querySelector('summary') ?? null;
          });
        },
      );
  }, [sub]);
  // multi-queue as saved, and why its queues don't spread over the CPUs now
  const saved = data.form;
  const pppoeLine = data.pppoe !== undefined;
  const mqOn = usesMultiQueue(Math.round(Number(saved.downloadMbit) * 1000), saved.multiQueue, pppoeLine, data.priority);
  const net = live.data?.net;
  // a download queue per CPU: by the RSS rings, or by packet steering (a PPPoE
  // line's, or an Ethernet line's with RSS off: sqm-scripts' XPS)
  const perCpu = live.data?.directions.some((d) => d.download && d.cpus.some((cpu) => cpu !== undefined)) === true;
  const spreadBy = !mqOn || !perCpu ? undefined : net?.rss?.spreading === true ? 'RSS' : tx('sqm', 'page.packetSteering');
  const multiQueueText =
    (saved.multiQueue === 'auto'
      ? tx('sqm', 'page.automaticAtThisSpeedFromMbitS', {
          value: mqOn ? tx('common', 'on') : tx('common', 'off'),
          value2: String(multiQueueThresholdKbit(pppoeLine, data.priority) / 1000),
          value3: pppoeLine ? tx('sqm', 'page.onPppoe') : '',
        })
      : saved.multiQueue === 'on'
        ? tx('common', 'enabled')
        : tx('sqm', 'page.multiQueue.off')) + (spreadBy === undefined ? '' : tx('sqm', 'page.aQueuePerCPUBy', { spreadBy }));
  const rssNote =
    net !== undefined && net.rss?.spreading !== true && !perCpu
      ? tx('sqm', 'page.rSSIsntSpreadingDownloadsNowSoThey', {
          value: net.rps.length > 0 ? tx('sqm', 'page.andPacketSteeringSpreadsTheRestOver', { value: cpuText(net.rps) }) : '',
        })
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
        title={titleText()}
        description={descriptionText()}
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
          title={tx('sqm', 'page.discardYourChanges')}
          action={tx('sqm', 'action.DiscardAndContinue')}
          onClose={blocker.reset}
          onConfirm={blocker.proceed}
        >
          <p>{tx('sqm', 'page.leavingSmartQueueDiscardsYourEditsCancel')}</p>
        </ConfirmDialog>
      )}
      {advanced !== undefined && sheetData !== undefined && unavailable === undefined && (
        <Suspense fallback={<p role="status">{tx('sqm', 'page.openingAdvancedSettings')}</p>}>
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
        {data.installed && unavailable !== undefined && (
          <Alert variant="warning">
            <TriangleAlertIcon />
            <AlertTitle>{tx('sqm', 'page.checkSavedSettings')}</AlertTitle>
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
                {tx('sqm', 'page.retry')}
              </Button>
            </AlertDescription>
          </Alert>
        )}
        {!data.installed && (
          <Alert variant="warning">
            <TriangleAlertIcon />
            <AlertTitle>{tx('sqm', 'page.notInstalled.title')}</AlertTitle>
            <AlertDescription>{tx('sqm', 'page.notInstalled.body')}</AlertDescription>
          </Alert>
        )}
        {wed.on && (
          <WedNotice title={tx('sqm', 'page.wed.title')} turningOff={values.enabled}>
            {values.enabled ? tx('sqm', 'page.wed.turningOff') : tx('sqm', 'page.wed.off')}
          </WedNotice>
        )}
        {!wed.on && offloadOn && values.enabled && !values.offloadOff && (
          <Alert variant="warning">
            <TriangleAlertIcon />
            <AlertTitle>{tx('sqm', 'page.hwOffload.title')}</AlertTitle>
            <AlertDescription>
              {tx('sqm', 'page.hwOffload.body')}
              <Button
                size="sm"
                variant="outline"
                className="mt-2"
                onClick={() => {
                  form.setFieldValue('offloadOff', true);
                }}
              >
                {tx('sqm', 'page.hwOffload.turnOff')}
              </Button>
            </AlertDescription>
          </Alert>
        )}
        {values.enabled && data.pppoe !== undefined && values.device !== data.pppoe && (
          <Alert variant="warning">
            <TriangleAlertIcon />
            <AlertTitle>{tx('sqm', 'page.pppoePort.title')}</AlertTitle>
            <AlertDescription>
              {tx('sqm', 'page.yourInternetConnectionIsPPPoEButSmart')} {values.device}
              {tx('sqm', 'page.whereCAKESeesOnlyPPPoEFramesAnd')} {data.pppoe}
              {tx('sqm', 'page.carriesTheSameTrafficAsPlainIP')}
              <Button
                size="sm"
                variant="outline"
                className="mt-2"
                onClick={() => {
                  if (data.pppoe !== undefined) form.setFieldValue('device', data.pppoe);
                }}
              >
                <T ns="sqm" k="page.pppoePort.shapeSession" values={{ pppoe: data.pppoe }} />
              </Button>
            </AlertDescription>
          </Alert>
        )}
        <ShapingNow
          advanced={
            canOpen
              ? () => {
                  setAdvanced('down');
                }
              : undefined
          }
          live={live}
          varying={varying}
          problems={problems}
          savedOn={data.form.enabled}
          enabled={values.enabled}
        />
        <SettingsCard form={form} values={values} data={data} errors={errors} showMode={sub === 'mode'} />
        <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1 rounded-xl border bg-card px-5 py-3 text-sm shadow-xs">
          <span>
            {data.priorities.on
              ? values.enabled
                ? tx('sqm', 'page.trafficPrioritiesIsOnCallsGamesAnd')
                : tx('sqm', 'page.trafficPrioritiesIsOnAndKeepsMarking')
              : tx('sqm', 'page.toChooseWhatGoesFirstOnA')}
          </span>
          <Link {...pageLink('priorities')} className="inline-flex items-center gap-0.5 font-medium link">
            {tx('sqm', 'page.trafficPriorities')} <ChevronRightIcon aria-hidden className="size-4" />
          </Link>
        </div>
        {changed && (
          <p role="status" className="text-sm">
            {tx('sqm', 'page.theSelectedQueueIsNoLongerShown')}
          </p>
        )}
        {live.data !== undefined && (live.data.directions.length > 0 || live.queues.state === 'Unavailable') && (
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
      <ReviewSave
        settings={settings}
        values={values}
        saved={saved}
        labels={labels}
        errors={errors}
        problem={unavailable}
        effects={
          <>
            {data.priorities.on && !data.priorities.attached && <p>{tx('sqm', 'page.trafficPrioritiesIsOnSoTheQueue')}</p>}
            {wed.on && values.enabled && <p>{tx('sqm', 'page.turningOffWEDAlsoRestoresPreviouslyEnabled')}</p>}
          </>
        }
        changes={() => changes(schema.parse(values))}
        reveal={(field) => {
          focusAfterRender(() => document.getElementById(field));
        }}
        discard={settings.discard}
        busy={state.phase === 'applying' || settings.saving}
      />
    </>
  );
}
