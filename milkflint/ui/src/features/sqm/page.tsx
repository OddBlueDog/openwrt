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
import { SEVERAL_QUEUES } from './managed';
import { type SqmData, type SqmForm, type SqmErrors, sqmFormSchema, toChanges } from './model';
import { multiQueueThresholdKbit, usesMultiQueue } from './multi-queue';
import { sqmQueries } from './queries';
import { QueuesCard } from './queues';
import { SettingsCard } from './settings';

const AdvancedSheet = lazy(async () => ({ default: (await import('./advanced-sheet')).AdvancedSheet }));
const TITLE = 'Smart Queue';
const DESCRIPTION = 'Keep calls and games responsive when someone else is downloading or uploading.';

const labels: Record<keyof SqmForm, string> = {
  enabled: 'Smart Queue',
  section: 'Queue section',
  device: 'Internet device',
  downloadMbit: 'Download limit',
  uploadMbit: 'Upload limit',
  prioritise: 'Queue mode',
  link: 'Connection type',
  latency: 'Latency target',
  uploadMemory: 'Upload memory',
  ackFilter: 'ACK filter',
  perDevice: 'Fair share per device',
  multiQueue: 'Multi-queue',
  restoreDscp: 'Reply restoration',
  offloadOff: 'Turn off hardware offloading',
  rttTrack: 'Round-trip measurement',
  rwndClamp: 'Download allowance',
};

/** What keeps a draft from being saved, besides its fields' own errors. */
function savedProblem({ loadIssue, priorities, installed }: SqmData, enabled: boolean): string | undefined {
  if (loadIssue !== undefined) return loadIssue;
  if (priorities.issue !== undefined) return priorities.issue;
  if (!installed) return 'Install SQM before saving.';
  return priorities.on && priorities.several && (enabled || priorities.othersShape) ? SEVERAL_QUEUES : undefined;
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
      ? 'Saved settings could not be refreshed. Reload before saving.'
      : (savedProblem(now, draft.enabled) ?? (wed.known ? undefined : 'Waiting for hardware offloading settings.'));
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
      ? 'Turn Smart Queue on and save first.'
      : settings.dirty
        ? 'Save or revert the changes on this page first.'
        : state.phase === 'applying'
          ? 'Saving…'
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
          <p>Leaving Smart Queue discards your edits. Cancel to keep editing.</p>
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
        <ShapingNow
          advanced={
            canOpen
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
        <SettingsCard form={form} values={values} data={data} errors={errors} showMode={sub === 'mode'} />
        <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1 rounded-xl border bg-card px-5 py-3 text-sm shadow-xs">
          <span>
            {data.priorities.on
              ? values.enabled
                ? 'Traffic priorities is on. Calls, games and your own rules go through this queue by their marks.'
                : 'Traffic priorities is on, and keeps marking traffic without Smart Queue.'
              : 'To choose what goes first on a busy line, turn on Traffic priorities.'}
          </span>
          <Link {...pageLink('priorities')} className="inline-flex items-center gap-0.5 font-medium link">
            Traffic priorities <ChevronRightIcon aria-hidden className="size-4" />
          </Link>
        </div>
        {changed && (
          <p role="status" className="text-sm">
            The selected queue is no longer shown. Check the current queues below.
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
            {data.priorities.on && !data.priorities.attached && (
              <p>
                Traffic priorities is on, so the queue sorts both directions by its marks and puts them back on replies. Turning
                Traffic priorities off undoes that.
              </p>
            )}
            {wed.on && values.enabled && (
              <p>
                Turning off WED also restores previously enabled queues and remembered firewall offload settings. Device limits
                apply again. Restart the router for the Wi-Fi driver change.
              </p>
            )}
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
