import { evaluate } from '@tanstack/react-form';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { ChevronRightIcon, InfoIcon, LayoutGridIcon, PlusIcon, SearchIcon, TriangleAlertIcon } from 'lucide-react';
import {
  lazy,
  Suspense,
  type ReactElement,
  type Ref,
  useCallback,
  useEffect,
  useImperativeHandle,
  useMemo,
  useState,
} from 'react';
import { FormField, SelectField } from '@/components/form';
import { MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardTitle } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { SheetDescription, SheetTitle } from '@/components/ui/sheet';
import { Switch } from '@/components/ui/switch';
import type { SettingsFormApi } from '@/lib/form/use-settings-form';
import { priorityIssue } from './priority-diagnostics';
import type { PriorityReadings } from './priority-readings';
import { Diagnostic, PriorityDashboard } from './priority-dashboard';
import type { Selection } from './priority-check';
import type { SavedRun } from './priority-comparison';
import type { SqmData, SqmForm, SqmErrors } from './model';
import { modes, newRule, priorityConflict, SWARM } from './priorities';
import { MatchActivity, TransferActivity } from './priority-activity';
import { Rules } from './priority-rules';
import { DeviceTrust, PriorityAlerts } from './priority-trust';
import { anyDevice, type PriorityDevice } from './priority-devices';
import { libraryProblem, maxRules, type PriorityRule, ruleProblem, serviceProblem, type Service } from './priority-presets';
import { PrioritySheet } from './priority-sheet';
import { PriorityQueueOptions } from './priority-queue';
import { backgroundRisk } from './surface';
import { sqmQueries } from './queries';
import { type PriorityEntry, usePriorityEntry } from '../priority-entry';
import { readPrioritySnapshot } from '../lan/queries';
import type { ClassIndex, Side } from './priority-classes';
import type { Entry } from './preset-catalogue';
import type { FinderStart } from './priority-finder';
import type { Review } from './priority-rule-review';
import { PriorityOverview, type PriorityView } from './priority-overview';
import { MapContext } from './priority-map-context';
import { focusAfterRender, useRuleWorkspace } from './use-rule-workspace';
import { shadowedRules } from './priority-match';
import { trustProblem } from './priorities';

const PresetDialog = lazy(async () => ({ default: (await import('./preset-dialog')).PresetDialog }));
const PriorityFinder = lazy(() => import('./priority-finder'));
const PriorityCheck = lazy(async () => ({ default: (await import('./priority-check')).PriorityCheck }));
const noDevices: PriorityDevice[] = [];

// Keep the consumed ticket only for the initial handoff. In particular a
// connection copied from LAN is released when its review is closed.
function Arrival({ receive }: { receive: (entry: PriorityEntry | undefined) => void }): null {
  const entry = usePriorityEntry();
  useEffect(() => {
    receive(entry);
  }, [entry, receive]);
  return null;
}

type Form = SettingsFormApi<SqmForm>;
const title = (s: string): string => s.slice(0, 1).toUpperCase() + s.slice(1);
const options = modes.map((value) => ({ value, label: title(value) }));

function SwarmSettings({ form, values, errors }: { form: Form; values: SqmForm; errors: SqmErrors }): ReactElement {
  const off = values.p2p === 'off';
  return (
    <MoreSettings
      title="P2P detection thresholds"
      summary={`${values.p2pPeers} peers · ${values.p2pMinMbit} Mbit/s`}
      forceOpen={errors.p2pPeers !== undefined || errors.p2pMinMbit !== undefined}
    >
      {(
        [
          {
            id: 'p2pPeers',
            label: 'Peers that make a swarm',
            unit: 'peers',
            mode: 'numeric',
            hint: `Remote IPs on one local port. Default ${String(SWARM.peers.usual)}.`,
            why: 'Peers must send and receive data. Each IP counts once per protocol. Lower thresholds may include game lobbies.',
          },
          {
            id: 'p2pMinMbit',
            label: 'Slowest swarm to count',
            unit: 'Mbit/s',
            mode: 'decimal',
            hint: `Sustained upload or download speed across active peers. Usually ${String(SWARM.kbit.usual / 1000)}.`,
            why: 'Several peers must share the traffic for about ten seconds, or four at twice the speed. Background treatment continues down to a quarter of this speed.',
          },
        ] as const
      ).map((box) => (
        <form.Field key={box.id} name={box.id}>
          {(field) => (
            <FormField
              field={field}
              id={box.id}
              label={box.label}
              hint={box.hint}
              why={box.why}
              status={off ? 'Turn on P2P transfers to change this.' : undefined}
            >
              {(control) => (
                <div className="flex items-center gap-2">
                  <Input
                    {...control}
                    inputMode={box.mode}
                    className="tabular"
                    disabled={off}
                    value={field.state.value}
                    aria-describedby={[`${box.id}-unit`, control['aria-describedby']].filter((x) => x !== undefined).join(' ')}
                    onChange={(e) => {
                      field.handleChange(e.target.value.trim());
                    }}
                    onBlur={field.handleBlur}
                  />
                  <span id={`${box.id}-unit`} className="shrink-0 text-sm text-muted-foreground">
                    {box.unit}
                  </span>
                </div>
              )}
            </FormField>
          )}
        </form.Field>
      ))}
    </MoreSettings>
  );
}

function QueueAdvice({ form, values, data, errors }: PriorityProps): ReactElement | null {
  const pppoe = data.pppoe !== undefined;
  const uploadOverride = data.queue?.['use_mq_egress'] === '1';
  const downloadRisk = backgroundRisk(values, pppoe);
  if (values.multiQueue === 'off' && data.form.multiQueue !== 'off') {
    return (
      <div className="flex flex-wrap items-center justify-between gap-2 text-sm" role="status">
        <span>
          Downloads will use one queue after saving.{' '}
          {uploadOverride
            ? 'Upload multi-queue stays on. You can change it in Advanced → Queue.'
            : 'You can change this later in Advanced.'}
        </span>
        <Button
          size="sm"
          type="button"
          variant="outline"
          onClick={() => {
            form.setFieldValue('multiQueue', data.form.multiQueue);
          }}
        >
          Undo queue change
        </Button>
      </div>
    );
  }
  if (errors.multiQueue !== undefined || !backgroundRisk(values, pppoe, uploadOverride)) return null;
  const customBackground = values.custom && values.rules.some((r) => r.enabled && r.priority === 'background');
  return (
    <Note tone="warning" icon={<TriangleAlertIcon />} title="Background transfers can delay games and calls">
      <div className="flex flex-col items-start gap-2">
        <p>
          {downloadRisk && 'One download queue can cut delays on a busy line, but may reduce top speed. '}
          {uploadOverride && 'Upload multi-queue is on separately. Check Advanced → Queue. '}
          {!customBackground && 'Observe keeps multi-queue and leaves transfers at their usual priority.'}
        </p>
        {(downloadRisk || !customBackground) && (
          <div className="flex flex-wrap gap-2">
            {downloadRisk && (
              <Button
                type="button"
                size="sm"
                variant="outline"
                onClick={() => {
                  form.setFieldValue('multiQueue', 'off');
                }}
              >
                Use one download queue
              </Button>
            )}
            {!customBackground && (
              <Button
                type="button"
                size="sm"
                variant="outline"
                onClick={() => {
                  if (values.p2p === 'background') form.setFieldValue('p2p', 'observe');
                  if (values.downloads === 'background') form.setFieldValue('downloads', 'observe');
                }}
              >
                Observe transfers
              </Button>
            )}
          </div>
        )}
      </div>
    </Note>
  );
}

interface PriorityProps {
  form: Form;
  values: SqmForm;
  data: SqmData;
  errors: SqmErrors;
}

interface WorkspaceProps extends PriorityProps {
  readings: PriorityReadings;
  refresh: () => void;
  advanced?: (() => void) | undefined;
  visible?: boolean;
  setup?: () => void;
  viewQueues?: (side: Side, queue?: number) => void;
  ref?: Ref<{ reveal: (field: keyof SqmErrors) => void; discard: () => void; forget: () => void }>;
}

export function PriorityCard({
  form,
  values,
  data,
  errors,
  readings,
  refresh,
  advanced,
  visible = true,
  setup = () => undefined,
  viewQueues = () => undefined,
  ref,
}: WorkspaceProps): ReactElement | null {
  const [panel, setPanel] = useState<'trust' | 'queue'>();
  const { lan, queues } = readings;
  const status = lan.status;
  const client = useQueryClient();
  const [arriving, arrive] = useState(true);
  const [iface, pick] = useState('');
  const [priority, selectPriority] = useState<Service['priority']>('gaming');
  const [finder, setFinder] = useState<FinderStart>();
  const receive = useCallback((entry: PriorityEntry | undefined) => {
    if (entry?.kind === 'wifi') {
      pick(entry.iface);
      focusAfterRender(() => document.getElementById('priority-network'));
    } else if (entry) setFinder(entry);
    arrive(false);
  }, []);
  const [intent, ask] = useState<{ action: 'manual' | 'review'; device?: string; index?: number }>();
  const [view, setView] = useState<PriorityView>('map');
  const [tin, setTin] = useState<ClassIndex>(3);
  const [selected, select] = useState<Selection>();
  const [savedRun, keepRun] = useState<SavedRun>();
  const [filter, choose] = useState('all');
  const workspace = useRuleWorkspace(form, values, readings.saving);
  // Keep a projection for this visit. Re-entering the tab should not read
  // wireless again. Explicit settings invalidation still refreshes it.
  const [entered] = useState(Date.now);
  const mapRead = useQuery({
    ...sqmQueries.priorityMaps(),
    enabled: visible,
    staleTime: (query) => (query.state.dataUpdatedAt >= entered ? Infinity : 0),
  });
  const deviceRead = useQuery({ ...sqmQueries.devices(), enabled: visible });
  const devices = deviceRead.data ?? noDevices;
  const mapIssue = mapRead.isError
    ? 'Read failed'
    : !mapRead.data
      ? 'Loading…'
      : mapRead.data.length === 0
        ? 'No enabled networks'
        : undefined;
  const aps = mapRead.isError ? undefined : mapRead.data;
  const mapping = useMemo(() => {
    const network = aps?.find((ap) => ap.iface === iface);
    const maps = network ? [network.map] : aps && [...new Set(aps.map((ap) => ap.map))];
    return { maps, ethernet: iface === 'ethernet' };
  }, [aps, iface]);
  const active = values.automatic || values.custom;
  const saved = data.form;
  const wasActive = saved.automatic || saved.custom;
  const preview = active && (!wasActive || values.repair);
  const live = lan.changed || lan.state === 'Paused' ? undefined : status;
  const ignoresMarks = !values.trustDevices || values.trustExceptions.length > 0;
  const check = useCallback(
    (index: number, trigger: HTMLButtonElement, covered: boolean) => {
      const rule = saved.rules[index];
      if (rule) select({ index, trigger, rule, version: readings.version, covered });
    },
    [saved.rules, readings.version],
  );
  const inspect = useCallback((key: string) => {
    choose(key);
    setView('matches');
    focusAfterRender(() => document.getElementById('priority-tab-matches'));
  }, []);
  const releaseInitial = useCallback(() => {
    setFinder((state) => (state?.kind === 'find' ? { kind: 'find', guide: state.guide } : state));
  }, []);
  const { insert, reveal: revealRule, list: ruleList } = workspace;
  const openAction = useCallback(
    (action: { action: 'manual' | 'review'; device?: string; index?: number }, confirmed = false) => {
      setFinder(undefined);
      if (!values.enabled) {
        setup();
        return;
      }
      if (!values.custom && !confirmed) {
        ask(action);
        focusAfterRender(() => document.getElementById('priority-enable'));
        return;
      }
      ask(undefined);
      if (action.action === 'manual') insert([newRule(action.device)]);
      else {
        if (!values.custom) form.setFieldValue('custom', true);
        revealRule(action.index ?? 0);
      }
    },
    [form, insert, revealRule, setup, values.custom, values.enabled],
  );
  const closeFinder = useCallback(() => {
    setFinder(undefined);
  }, []);
  const addFromFinder = useCallback(
    (rules: PriorityRule[], start?: number) => {
      setFinder(undefined);
      insert(rules, start);
    },
    [insert],
  );
  const setupFromFinder = useCallback(
    (review?: Review) => {
      setFinder(review ? { kind: 'resume', review } : undefined);
      setup();
    },
    [setup],
  );
  const manualFromFinder = useCallback(
    (device: string) => {
      openAction({ action: 'manual', device });
    },
    [openAction],
  );
  const earlierFromFinder = useCallback(
    (index: number) => {
      openAction({ action: 'review', index });
    },
    [openAction],
  );
  useImperativeHandle(ref, () => ({
    discard: () => {
      workspace.forget();
      ask(undefined);
      setFinder(undefined);
    },
    // the rule list alone went back to the saved one
    forget: workspace.forget,
    reveal: (field) => {
      if (field === 'rules') {
        if (trustProblem(values.trustExceptions) !== undefined) {
          setPanel('trust');
          focusAfterRender(() => document.getElementById('trust-devices'));
          return;
        }
        const index = values.rules.findIndex((rule) => ruleProblem(rule) !== undefined);
        const rule = values.rules[index];
        if (rule && values.custom) {
          const problem = ruleProblem(rule) ?? '';
          const portField =
            (rule.sourcePorts ?? '') !== '' && serviceProblem({ ...rule, sourcePorts: '' }) === undefined
              ? 'source-ports'
              : (rule.ports6 ?? '') !== '' && serviceProblem({ ...rule, ports6: '' }) === undefined
                ? 'ports6'
                : 'ports';
          const part =
            problem.includes('device') && rule.device !== anyDevice
              ? 'device'
              : problem.includes('destination subnet') || problem.includes('IP version')
                ? 'subnet'
                : problem.includes('port')
                  ? portField
                  : 'name';
          workspace.reveal(index, part);
        } else if (libraryProblem(values.presets) !== undefined) {
          ruleList.show({ page: 'list' });
        } else {
          focusAfterRender(() => document.getElementById(values.custom ? ruleList.id + '-title' : 'custom'));
        }
        return;
      }
      focusAfterRender(() => document.getElementById(field));
    },
  }));
  if (!visible) {
    if (selected) select(undefined);
    if (finder && finder.kind !== 'resume') setFinder(undefined);
    if (workspace.list.view) workspace.list.show(undefined);
    if (intent) ask(undefined);
    if (panel !== undefined) setPanel(undefined);
    return null;
  }
  const showQueue = () => {
    setPanel('queue');
  };
  const issue = wasActive && saved.enabled ? priorityIssue(lan.changed, queues, status) : undefined;
  const viewActivity = (index?: ClassIndex) => {
    setView('activity');
    if (index !== undefined) setTin(index);
    focusAfterRender(
      () =>
        (index !== undefined ? document.getElementById('priority-tin-' + String(index)) : null) ??
        document.getElementById('priority-tab-activity'),
    );
  };
  const conflict = priorityConflict(data);
  const find = (guide?: Entry) => {
    if (finder) return;
    ask(undefined);
    workspace.list.show(undefined);
    const initial = readPrioritySnapshot(client, { rows: 100 }).then(
      (data) => ({ data, at: Date.now() }),
      (error: unknown) => ({ error: error instanceof Error ? error.message : 'Could not read connections.' }),
    );
    setFinder({ kind: 'find', initial, guide });
  };
  const activeCount = values.rules.filter((r) => r.enabled).length;
  const last = workspace.last;
  const checked =
    last &&
    saved.custom &&
    lan.state === 'Ready' &&
    lan.history !== undefined &&
    lan.history.intervals.length > 0 &&
    lan.history.hits['rule_' + String(last.index)] !== undefined &&
    evaluate(saved.rules[last.index], last.rule);
  return (
    <MapContext value={mapping}>
      {arriving && <Arrival receive={receive} />}
      {queues.state === 'Unavailable' && (
        <Note tone="warning" icon={<TriangleAlertIcon />}>
          Unable to confirm queue state. Waiting for a new internet queue reading.
        </Note>
      )}
      {issue && (
        <Diagnostic
          issue={issue}
          last={lan.changed ? lan.good : queues.good}
          settings={showQueue}
          advanced={advanced}
          refresh={refresh}
          viewQueues={viewQueues}
          activity={viewActivity}
        />
      )}
      {wasActive && (
        <>
          {status?.message !== undefined && status.message !== null && (
            <Note tone={status.classifier_state === 'uncertain' ? 'warning' : 'info'} icon={<InfoIcon />}>
              {status.message}
            </Note>
          )}
          {status?.classifier_state === 'uncertain' && (
            <Note tone="warning" icon={<TriangleAlertIcon />}>
              The saved classifier could not be confirmed. Rule matches are paused.{' '}
              <Button variant="link" type="button" onClick={refresh}>
                Refresh saved settings
              </Button>
            </Note>
          )}
          {((status?.warning ?? '') !== '' || data.priorityContext.hasMarkRules) && (
            <Note tone="warning" icon={<TriangleAlertIcon />}>
              VPN or routing policy may skip this device, even for sites that go direct. Check Eligible networks.
            </Note>
          )}
          {saved.watchPriority && <PriorityAlerts live={live} devices={devices} stale={lan.state === 'Updates paused'} />}
        </>
      )}
      {(data.priorityContext.hasDscpRules ||
        /\bfwmark\s+(?!0(?:x0+)?(?:\s|$))/.test([data.iqdiscOpts, data.eqdiscOpts].join(' '))) && (
        <Note tone="warning" icon={<TriangleAlertIcon />}>
          A firewall DSCP rule or a CAKE mark mask may change which class is used.
        </Note>
      )}
      <Card aria-labelledby="priority-title" className="@container/config gap-0 pb-1">
        <CardContent className="min-w-0 px-4 @min-[32rem]/config:px-5">
          <div className="flex flex-wrap items-center justify-between gap-3 pb-4">
            <CardTitle id="priority-title">Traffic priorities (DSCP)</CardTitle>
            <div className="grid w-full grid-cols-2 gap-2 @min-[32rem]/config:flex @min-[32rem]/config:w-auto @min-[32rem]/config:flex-wrap @max-[32rem]/config:[&>button]:h-11 @max-[32rem]/config:[&>button]:px-2">
              <Button
                type="button"
                id="priority-find"
                className="col-span-2"
                onClick={() => {
                  find();
                }}
              >
                <SearchIcon aria-hidden /> Find traffic
              </Button>
              <Button
                variant="outline"
                type="button"
                aria-label="Application presets"
                onClick={() => {
                  ask(undefined);
                  workspace.list.show({ page: 'list' });
                }}
              >
                <LayoutGridIcon aria-hidden />
                <span className="@min-[32rem]/config:hidden">Presets</span>
                <span className="hidden @min-[32rem]/config:inline">Application presets</span>
              </Button>
              <Button
                variant="outline"
                type="button"
                disabled={values.rules.length >= maxRules}
                onClick={() => {
                  openAction({ action: 'manual' });
                }}
              >
                <PlusIcon aria-hidden /> Add rule
              </Button>
            </div>
          </div>
          {intent && (
            <Note tone="info" className="pb-4" icon={<InfoIcon />} title="Custom rules and presets are paused">
              <p>
                {activeCount === 0 ? (
                  'Turn on custom rules to add a rule to your draft.'
                ) : (
                  <>
                    Saving will also resume {activeCount} enabled {activeCount === 1 ? 'rule' : 'rules'}.
                  </>
                )}
              </p>
              <div className="mt-2 flex flex-wrap gap-2">
                <Button
                  id="priority-enable"
                  type="button"
                  onClick={() => {
                    openAction(intent, true);
                  }}
                >
                  Turn on custom rules
                </Button>
                <Button
                  variant="ghost"
                  type="button"
                  onClick={() => {
                    ask(undefined);
                  }}
                >
                  Cancel
                </Button>
              </div>
            </Note>
          )}

          {!values.enabled && (
            <div className="flex flex-wrap items-center gap-x-3 pb-3 text-sm">
              Turn on Smart Queue to use priorities.
              <Button variant="link" type="button" className="px-0" onClick={setup}>
                Set up your line <ChevronRightIcon />
              </Button>
            </div>
          )}
          <div className="grid divide-y border-t @min-[40rem]/config:grid-cols-2 @min-[40rem]/config:divide-x @min-[40rem]/config:divide-y-0 @min-[40rem]/config:[&>*:first-child]:pr-6 @min-[40rem]/config:[&>*:last-child]:pl-6">
            {(['automatic', 'custom'] as const).map((key) => (
              <form.Field key={key} name={key}>
                {(field) => (
                  <FormField
                    field={field}
                    id={key}
                    layout="toggle"
                    label={key === 'automatic' ? 'Automatic traffic priorities' : 'Custom rules and presets'}
                    status={
                      key === 'custom' && !values.custom && saved.custom && active && saved.rules.length > 0
                        ? 'Saving pauses these rules and keeps them for later.'
                        : undefined
                    }
                    hint={
                      key === 'automatic'
                        ? 'Prioritise Teams and Zoom calls and manage file transfers.'
                        : 'Set priorities by device, game or service.'
                    }
                  >
                    {(control) => (
                      <Switch
                        {...control}
                        checked={field.state.value}
                        disabled={!values.enabled && !field.state.value}
                        onBlur={field.handleBlur}
                        onCheckedChange={(on) => {
                          field.handleChange(on);
                          if (key === 'custom') ask(undefined);
                          const next = on || (key === 'custom' ? values.automatic : values.custom);
                          if (!next) form.setFieldValue('repair', false);
                        }}
                      />
                    )}
                  </FormField>
                )}
              </form.Field>
            ))}
          </div>

          {values.automatic && (
            <div className="grid min-w-0 grid-cols-1 gap-3 border-t pt-4">
              <div className="grid gap-3 @min-[34rem]/config:grid-cols-2 @min-[34rem]/config:gap-12">
                {(['p2p', 'downloads'] as const).map((name) => (
                  <form.Field key={name} name={name}>
                    {(field) => (
                      <SelectField
                        field={field}
                        id={name}
                        layout="stacked"
                        label={name === 'p2p' ? 'P2P transfers' : 'Large downloads'}
                        options={options}
                        hint={
                          name === 'p2p'
                            ? 'File sharing across several peers on one local port.'
                            : 'Only sustained TCP downloads can move to Background.'
                        }
                      />
                    )}
                  </form.Field>
                ))}
              </div>
              <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1 text-xs text-muted-foreground">
                <p>Observe counts matches. Background lets other traffic go first.</p>
                {saved.enabled && saved.automatic && (
                  <Button
                    type="button"
                    variant="link"
                    className="h-auto min-h-7 gap-0.5 px-0 text-xs"
                    onClick={() => {
                      setView('matches');
                      focusAfterRender(() => document.getElementById('priority-transfers'));
                    }}
                  >
                    Calls and transfers <ChevronRightIcon />
                  </Button>
                )}
              </div>
              <SwarmSettings form={form} values={values} errors={errors} />
            </div>
          )}
          <div className="grid min-w-0 grid-cols-1 gap-3 not-empty:border-t not-empty:pt-3 not-empty:pb-3">
            {(active || wasActive) && conflict && (
              <Note
                tone="warning"
                icon={<TriangleAlertIcon />}
                title={wasActive ? 'Conflicting LuCI options' : 'Queue options set in LuCI will change'}
              >
                {wasActive
                  ? 'Check the queue mode, Diffserv and download wash settings.'
                  : 'This queue has its own Diffserv, wash or mark-clearing options. Saving replaces them, and turning traffic priorities off puts them back.'}
                {wasActive && !values.repair && (
                  <Button
                    type="button"
                    variant="link"
                    onClick={() => {
                      form.setFieldValue('repair', true);
                    }}
                  >
                    Use recommended settings
                  </Button>
                )}
              </Note>
            )}
            {preview && (
              <Note tone="info" icon={<InfoIcon />} title="Changes on save">
                Smart Queue will use the same priorities for uploads and replies. Turn both switches off to restore your previous
                settings.
              </Note>
            )}
            {wasActive && (
              <>
                {lan.state === 'Unsaved changes' && (
                  <p className="text-xs">Showing saved queues. Save or discard to resume rule activity.</p>
                )}
                {lan.state === 'Unavailable' && (
                  <p className="text-xs">Outgoing matches unavailable. Waiting for the next counter reading.</p>
                )}
                {lan.state === 'Updates paused' && (
                  <p role="status" className="text-xs">
                    Outgoing matches · Updates paused
                  </p>
                )}
              </>
            )}

            {!active && wasActive && (
              <Note tone="info" icon={<InfoIcon />}>
                Saving pauses detection and restores unchanged queue settings. Rules and presets stay saved.
              </Note>
            )}
            <QueueAdvice form={form} values={values} data={data} errors={errors} />
            {errors.rules !== undefined && <p className="text-sm text-destructive">{errors.rules}</p>}
          </div>
        </CardContent>
      </Card>
      {values.custom && (
        <Card>
          <CardContent className="grid min-w-0 grid-cols-1 gap-3">
            {workspace.addition && (
              <div role="status" className="flex flex-wrap items-center justify-between gap-2 text-sm">
                <span>
                  Added{' '}
                  {workspace.addition.count === 1
                    ? 'rule #' + String(workspace.addition.start + 1)
                    : String(workspace.addition.count) + ' rules'}{' '}
                  to the draft.
                </span>
                <Button variant="link" type="button" onClick={workspace.undo}>
                  Undo addition
                </Button>
              </div>
            )}
            {last && checked === true && (
              <div className="flex flex-wrap items-center justify-between gap-2 text-sm">
                <span>{['Saved rule #' + String(last.index + 1), last.rule.name?.trim()].filter(Boolean).join(' · ')}</span>
                <Button
                  variant="link"
                  type="button"
                  onClick={(e) => {
                    const savedIgnores = !saved.trustDevices || saved.trustExceptions.length > 0;
                    check(last.index, e.currentTarget, shadowedRules(saved.rules, savedIgnores).has(last.index));
                  }}
                >
                  Check saved rule
                </Button>
              </div>
            )}

            <Rules
              form={form}
              rules={values.rules}
              devices={devices}
              known={deviceRead.isSuccess && devices.length > 0}
              context={data.priorityContext}
              lan={lan}
              check={check}
              inspect={inspect}
              ignoresMarks={ignoresMarks}
              list={workspace.list}
              add={workspace.insert}
            />
          </CardContent>
        </Card>
      )}
      <PriorityOverview
        data={data}
        values={values}
        readings={readings}
        aps={aps ?? []}
        mapIssue={mapIssue}
        iface={iface}
        pick={pick}
        priority={priority}
        select={selectPriority}
        filter={workspace.filter}
        activity={viewActivity}
        setup={setup}
        view={view}
        changeView={setView}
        settings={showQueue}
        trust={() => {
          setPanel('trust');
        }}
        dashboard={
          <PriorityDashboard
            visible={view === 'activity'}
            data={data}
            readings={readings}
            viewQueues={viewQueues}
            tin={tin}
            select={setTin}
          />
        }
        matches={
          <div className="grid min-w-0 grid-cols-1 gap-5">
            {lan.history ? (
              <MatchActivity current={lan.history} rules={saved.rules} devices={devices} filter={filter} choose={choose} />
            ) : (
              <p role="status">Outgoing matches · {lan.state}</p>
            )}
            {saved.automatic && (
              <section tabIndex={-1} id="priority-transfers" className="grid min-w-0 gap-3 border-t pt-4">
                <h3 className="font-semibold">Calls and transfers</h3>
                <TransferActivity
                  custom={values.custom}
                  saved={saved}
                  full={values.rules.length >= maxRules}
                  devices={devices}
                  live={live}
                  keep={(device) => {
                    workspace.insert([newRule(device)], 0);
                  }}
                />
              </section>
            )}
          </div>
        }
      />
      {panel !== undefined && (
        <PrioritySheet
          draft
          close={() => {
            setPanel(undefined);
          }}
        >
          <header className="grid gap-1">
            <SheetTitle>{panel === 'queue' ? 'Queue settings' : 'Device trust and alerts'}</SheetTitle>
            <SheetDescription>Changes stay in your draft until you save Smart Queue.</SheetDescription>
          </header>
          {panel === 'queue' ? (
            <PriorityQueueOptions form={form} values={values} data={data} />
          ) : (
            <DeviceTrust form={form} values={values} devices={devices} />
          )}
        </PrioritySheet>
      )}
      {workspace.list.view && (
        <Suspense fallback={<p role="status">Opening application presets…</p>}>
          <PresetDialog
            view={workspace.list.view}
            show={workspace.list.show}
            rules={values.rules}
            presets={values.presets}
            devices={devices}
            custom={values.custom}
            enabled={values.enabled}
            ignoresMarks={ignoresMarks}
            context={data.priorityContext}
            guide={find}
            setup={() => {
              workspace.list.show(undefined);
              setup();
            }}
            setPresets={(next) => {
              form.setFieldValue('presets', next);
            }}
            addRules={workspace.insert}
          />
        </Suspense>
      )}
      {selected && (
        <Suspense fallback={<p role="status">Opening Check rule…</p>}>
          <PriorityCheck
            data={data}
            readings={readings}
            selected={selected}
            close={() => {
              select(undefined);
            }}
            saved={savedRun}
            keep={keepRun}
          />
        </Suspense>
      )}
      {finder && (
        <Suspense fallback={<p role="status">Opening Find traffic…</p>}>
          <PriorityFinder
            start={finder}
            releaseInitial={releaseInitial}
            data={data}
            values={values}
            devices={devices}
            loading={deviceRead.isFetching}
            saving={readings.saving}
            close={closeFinder}
            add={addFromFinder}
            setup={setupFromFinder}
            manual={manualFromFinder}
            earlier={earlierFromFinder}
          />
        </Suspense>
      )}
    </MapContext>
  );
}
