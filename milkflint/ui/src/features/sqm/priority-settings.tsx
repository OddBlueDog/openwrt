import { useQuery } from '@tanstack/react-query';
import { ArrowUpIcon, ChevronDownIcon, InfoIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useId, useMemo, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { FormField, SelectField } from '@/components/form';
import { MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Switch } from '@/components/ui/switch';
import type { SettingsFormApi } from '@/lib/form/use-settings-form';
import { formatBytes } from '@/lib/format';
import { useLive } from '@/lib/query/use-live';
import type { PriorityStatus } from './api';
import type { SqmData, SqmForm, SqmErrors } from './model';
import { modes, newRule, priorityConflict, type PriorityRule, ruleProblem, SWARM } from './priorities';
import { MatchActivity } from './priority-activity';
import { shadowedRules, priorityMap, ruleSummary } from './priority-match';
import { DeviceTrust, PriorityAlerts } from './priority-trust';
import { anyDevice, deviceFor, deviceKey, isSubnet, type PriorityDevice } from './priority-devices';
import { type AppPreset, fromRule, maxRules } from './priority-presets';
import { PresetDialog, type LibraryView } from './preset-dialog';
import { PriorityQueueOptions } from './priority-queue';
import { ServiceFields, SourceChoice } from './priority-service';
import { sqmQueries } from './queries';

type Form = SettingsFormApi<SqmForm>;
const title = (s: string): string => s.slice(0, 1).toUpperCase() + s.slice(1);
const options = modes.map((value) => ({ value, label: title(value) }));

function Rules({
  form,
  rules,
  devices,
  presets,
  hits,
  ignoresMarks,
}: {
  form: Form;
  rules: PriorityRule[];
  devices: PriorityDevice[];
  presets: AppPreset[];
  hits: Record<string, number> | undefined;
  ignoresMarks: boolean;
}): ReactElement {
  const id = useId();
  const [view, show] = useState<LibraryView>();
  // Avoid mounting hundreds of dropdowns on large saved policies. A folded
  // rule still displays its summary, hits, validation and conflict warning.
  const [expanded, expand] = useState<number | 'all' | undefined>(() => (rules.length >= 4 ? undefined : 'all'));
  const blocked = useMemo(() => shadowedRules(rules, ignoresMarks), [rules, ignoresMarks]);
  const update = (next: PriorityRule[]): void => {
    form.setFieldValue('rules', next);
  };
  const move = (i: number, direction: number): void => {
    const copy = [...rules];
    const [selected] = copy.splice(i, 1);
    if (selected !== undefined) copy.splice(i + direction, 0, selected);
    if (expanded !== 'all') expand(i + direction);
    update(copy);
    // rules are keyed by position, so focus would stay on the place the rule
    // left, and a second press would move the other rule back: follow the
    // rule, to the button that can still move it
    const to = i + direction;
    const first = direction < 0 ? 'up' : 'down';
    const blocked = direction < 0 ? to === 0 : to === copy.length - 1;
    requestAnimationFrame(() => {
      document.getElementById(`${id}-${String(to)}-${blocked ? (first === 'up' ? 'down' : 'up') : first}`)?.focus();
    });
  };
  return (
    <div className="grid min-w-0 gap-2 text-sm">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h4 className="mr-auto font-medium">Rules and exceptions</h4>
        {rules.length > 1 && (
          <Button
            type="button"
            size="sm"
            variant="ghost"
            onClick={() => {
              expand(expanded === 'all' ? undefined : 'all');
            }}
          >
            {expanded === 'all' ? 'Collapse all' : 'Expand all'}
          </Button>
        )}
        <Button
          type="button"
          size="sm"
          variant="outline"
          onClick={() => {
            show({ page: 'list' });
          }}
        >
          Application presets
        </Button>
      </div>
      {view !== undefined && (
        <PresetDialog
          view={view}
          show={show}
          rules={rules}
          presets={presets}
          devices={devices}
          setPresets={(next) => {
            form.setFieldValue('presets', next);
          }}
          addRules={(extra) => {
            if (extra.length >= 4) expand(undefined);
            update([...rules, ...extra]);
          }}
        />
      )}
      <p className="text-xs text-muted-foreground">
        The source is the LAN client and the destination is the remote service. Leave a port blank to match any port. The first
        matching override wins. Main LAN gaming presets run after overrides.
      </p>
      <datalist id={id}>
        {devices.map((n) => (
          <option key={n.mac} value={n.mac}>
            {[n.name, n.ips[0]].filter(Boolean).join(' · ')}
          </option>
        ))}
      </datalist>
      {rules.map((r, i) => {
        const change = (patch: Partial<PriorityRule>): void => {
          update(rules.map((item, j) => (i === j ? { ...item, ...patch } : item)));
        };
        const error = ruleProblem(r);
        const open = expanded === 'all' || expanded === i || error !== undefined;
        const deviceName = deviceFor(devices, r.device)?.name;
        const count = hits?.['rule_' + String(i)];
        const blockers = blocked.get(i);
        const presetBlocked = r.preset === true && blockers?.some((n) => rules[n]?.preset !== true) === true;
        return (
          <fieldset key={i} className="grid min-w-0 gap-3 border-t py-3">
            <legend className="max-w-full pr-2 text-xs font-medium break-all">
              Rule {i + 1}
              {(r.name ?? '').trim() !== '' ? ' · ' + (r.name ?? '') : ''}
              {count === undefined ? '' : ' · ' + String(count) + ' LAN hits'}
            </legend>
            {expanded !== 'all' && (
              <button
                type="button"
                className="flex w-full min-w-0 items-center gap-2 text-left hover:text-primary"
                aria-expanded={open}
                disabled={error !== undefined}
                onClick={() => {
                  expand(open ? undefined : i);
                }}
              >
                <ChevronDownIcon aria-hidden className={open ? 'size-4 shrink-0 rotate-180' : 'size-4 shrink-0'} />
                <span className="min-w-0 flex-1 wrap-anywhere">{ruleSummary(r, devices)}</span>
                <span className="text-right text-xs font-medium">
                  {r.enabled ? title(r.priority) + ' · ' + priorityMap[r.priority].code : 'Disabled'}
                </span>
              </button>
            )}
            {open && (
              <div className="grid min-w-0 gap-3 sm:grid-cols-2">
                <label htmlFor={`${id}-${String(i)}-name`} className="grid min-w-0 gap-1">
                  Rule name
                  <Input
                    id={`${id}-${String(i)}-name`}
                    maxLength={64}
                    placeholder="Optional"
                    value={r.name ?? ''}
                    onChange={(event) => {
                      change({ name: event.target.value });
                    }}
                  />
                </label>
                <SourceChoice
                  any={r.device === anyDevice}
                  change={(any) => {
                    change({ device: any ? anyDevice : '' });
                  }}
                />
                {r.device === anyDevice ? (
                  <p className="self-center text-xs text-muted-foreground">
                    {r.preset === true
                      ? 'Matches unmarked traffic from any device on the main LAN.'
                      : 'Matches all eligible LAN devices, including guests. Place specific exceptions first.'}
                  </p>
                ) : (
                  <label htmlFor={`${id}-${String(i)}-device`} className="grid min-w-0 gap-1">
                    <span className="wrap-anywhere">
                      Source IP, MAC or subnet
                      {deviceName !== undefined && <span className="text-muted-foreground"> · {deviceName}</span>}
                    </span>
                    <Input
                      id={`${id}-${String(i)}-device`}
                      list={id}
                      placeholder="IP or MAC address"
                      value={r.device}
                      onChange={(e) => {
                        change({ device: e.target.value.trim() });
                      }}
                      onBlur={() => {
                        if (isSubnet(r.device)) change({ device: deviceKey(r.device) });
                      }}
                    />
                  </label>
                )}
                <ServiceFields service={r} change={change} />
              </div>
            )}
            {error !== undefined && <p className="text-xs text-destructive">{error}</p>}
            {blockers !== undefined && (
              <Note tone="warning" icon={<TriangleAlertIcon />} title="This rule can’t match">
                {blockers.length === 1 ? 'Rule ' : 'Rules '}
                {blockers.map((n) => String(n + 1)).join(', ')}
                {blockers.length === 1 ? ' already covers' : ' already cover'} all of this traffic.
                {presetBlocked
                  ? ' Overrides run before main LAN presets. Narrow the override or change Existing DSCP.'
                  : ' Move this rule above the broader match or narrow the earlier rule.'}
              </Note>
            )}
            {open && (
              <div className="flex flex-wrap items-center gap-2">
                <Switch
                  aria-label={'Enable rule ' + String(i + 1)}
                  checked={r.enabled}
                  onCheckedChange={(enabled) => {
                    change({ enabled });
                  }}
                />
                <span className="mr-auto text-xs">{r.enabled ? 'Enabled' : 'Disabled'}</span>
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  onClick={() => {
                    show({ page: 'edit', draft: fromRule(r) });
                  }}
                >
                  Save as preset
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  id={`${id}-${String(i)}-up`}
                  disabled={i === 0}
                  onClick={() => {
                    move(i, -1);
                  }}
                >
                  Move up
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  id={`${id}-${String(i)}-down`}
                  disabled={i === rules.length - 1}
                  onClick={() => {
                    move(i, 1);
                  }}
                >
                  Move down
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  onClick={() => {
                    if (expanded !== 'all') expand(undefined);
                    update(rules.filter((_, j) => j !== i));
                  }}
                >
                  Delete
                </Button>
              </div>
            )}
          </fieldset>
        );
      })}
      <div className="flex flex-wrap gap-2">
        {[false, true].map((preset) => (
          <Button
            key={String(preset)}
            type="button"
            size="sm"
            variant="outline"
            disabled={rules.length >= maxRules}
            onClick={() => {
              if (expanded !== 'all') expand(rules.length);
              update([...rules, preset ? { ...newRule('', true), name: 'Minecraft Bedrock' } : newRule()]);
            }}
          >
            {preset ? 'Add Bedrock preset' : 'Add rule'}
          </Button>
        ))}
      </div>
    </div>
  );
}

/** "10 or more, moving 2 Mbit/s or more between them", from the form's two boxes */
function swarmText(values: SqmForm): string {
  return `${values.p2pPeers} or more, moving ${values.p2pMinMbit} Mbit/s or more between them`;
}

/** What makes a swarm, under the two detectors: rarely changed, so folded away. */
function SwarmSettings({ form, values, errors }: { form: Form; values: SqmForm; errors: SqmErrors }): ReactElement {
  const usual = values.p2pPeers === String(SWARM.peers.usual) && values.p2pMinMbit === String(SWARM.kbit.usual / 1000);
  const off = values.p2p === 'off';
  return (
    <MoreSettings
      title="Advanced"
      summary={usual ? 'What counts as a P2P swarm' : `A swarm: ${swarmText(values)}`}
      forceOpen={errors.p2pPeers !== undefined || errors.p2pMinMbit !== undefined}
    >
      {(
        [
          {
            id: 'p2pPeers',
            label: 'Peers that make a swarm',
            unit: 'peers',
            mode: 'numeric',
            hint: `Count distinct remote IPs reached from the same source IP and port. Usually ${String(SWARM.peers.usual)}.`,
            why: 'TCP and UDP count separately. Each remote IP counts once, even across several ports. Peers must exchange data in both directions. Lowering this number can include game lobbies.',
          },
          {
            id: 'p2pMinMbit',
            label: 'Slowest swarm to count',
            unit: 'Mbit/s',
            mode: 'decimal',
            hint: `Sustained upload or download speed across active peers. Usually ${String(SWARM.kbit.usual / 1000)}.`,
            why: 'Traffic must be spread across peers. One busy peer cannot carry the group. The router normally checks ten seconds of traffic. At twice this speed it can recognise a swarm in about four seconds. A swarm already in Background is kept there down to a quarter of this speed. Raise the threshold if a multiplayer game is being matched.',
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
              status={off ? 'P2P transfers is off.' : undefined}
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

function Activity({
  live,
  custom,
  devices,
  keep,
}: {
  live: PriorityStatus | undefined;
  custom: boolean;
  devices: PriorityDevice[];
  keep: (ip: string) => void;
}): ReactElement {
  if (live === undefined) return <p className="text-sm text-muted-foreground">Waiting for the router’s counters.</p>;
  return (
    <div className="grid min-w-0 gap-2 text-sm">
      <h4 className="font-medium">
        Likely transfers · {live.total} {live.total === 1 ? 'connection' : 'connections'}
      </h4>
      {live.warning !== null && live.warning !== undefined && (
        <Note tone="warning" icon={<TriangleAlertIcon />}>
          {live.warning}
        </Note>
      )}
      {live.message !== null && live.message !== undefined && (
        <Note tone="info" icon={<InfoIcon />}>
          {live.message}
        </Note>
      )}
      {live.devices.length > 0 && (
        <p className="text-xs text-muted-foreground">
          {custom
            ? 'Keep Normal adds a rule for the whole address. Narrow it to a service in the editor before saving.'
            : 'Turn on Custom rules and presets to add a Keep Normal exception.'}
        </p>
      )}
      {live.devices.map((d) => (
        <div key={d.device} className="flex flex-wrap items-center justify-between gap-2">
          <div className="min-w-0">
            <p className="font-medium wrap-anywhere">
              {[deviceFor(devices, d.device)?.name, d.device].filter(Boolean).join(' · ')}
            </p>
            <p className="text-xs text-muted-foreground">
              {[
                d.p2p > 0 ? String(d.p2p) + ' P2P' : '',
                d.downloads > 0 ? String(d.downloads) + (d.downloads === 1 ? ' large download' : ' large downloads') : '',
              ]
                .filter(Boolean)
                .join(' · ')}{' '}
              · {d.count} total · {formatBytes(d.bytes)} in the last sample · {d.background} Background
            </p>
          </div>
          <Button
            type="button"
            size="sm"
            disabled={!custom}
            variant="outline"
            onClick={() => {
              keep(d.device);
            }}
          >
            Keep Normal
          </Button>
        </div>
      ))}
      {live.more > 0 && <p>And {live.more} more devices</p>}
      <p className="text-xs text-muted-foreground">
        LAN hits since rules loaded · Teams audio {live.hits['teams_audio'] ?? 0} · Teams video {live.hits['teams_video'] ?? 0} ·
        Zoom {live.hits['zoom_media'] ?? 0} · Automatic Background {live.hits['transfers'] ?? 0}
      </p>
      <p className="text-xs text-muted-foreground">
        One outgoing packet can set the priority of many replies. See bytes by priority under Queues and processors.
      </p>
    </div>
  );
}

function Editor({ form, values, data }: { form: Form; values: SqmForm; data: SqmData }): ReactElement {
  const devices = useQuery(sqmQueries.devices()).data ?? [];
  const saved = data.form.automatic || data.form.custom;
  const { data: live, at, error } = useLive({ ...sqmQueries.priorities(), enabled: saved });
  const same =
    values.custom === data.form.custom &&
    values.automatic === data.form.automatic &&
    values.trustDevices === data.form.trustDevices &&
    JSON.stringify(values.trustExceptions) === JSON.stringify(data.form.trustExceptions) &&
    JSON.stringify(values.rules) === JSON.stringify(data.form.rules);
  return (
    <>
      <DeviceTrust form={form} values={values} devices={devices} />
      {saved && data.form.watchPriority && <PriorityAlerts live={live} devices={devices} stale={error !== undefined} />}
      {values.automatic && data.form.automatic ? (
        <Activity
          custom={values.custom}
          devices={devices}
          live={live}
          keep={(device) => {
            form.setFieldValue('rules', [newRule(device), ...values.rules]);
          }}
        />
      ) : (
        saved && (
          <>
            {live?.warning !== undefined && live.warning !== null && (
              <Note tone="warning" icon={<TriangleAlertIcon />}>
                {live.warning}
              </Note>
            )}
            {live?.message !== undefined && live.message !== null && (
              <Note tone="info" icon={<InfoIcon />}>
                {live.message}
              </Note>
            )}
          </>
        )
      )}
      {saved && live !== undefined && at !== undefined && Object.keys(live.hits).length > 0 && (
        <MatchActivity
          key={JSON.stringify([
            data.form.automatic,
            data.form.custom,
            data.form.rules,
            data.form.p2p,
            data.form.downloads,
            data.form.trustDevices,
            data.form.trustExceptions,
            data.form.watchPriority,
          ])}
          at={at}
          hits={live.hits}
          bytes={live.bytes}
          rules={data.form.rules}
          devices={devices}
          stale={error !== undefined}
        />
      )}
      {values.custom && (
        <Rules
          form={form}
          devices={devices}
          presets={values.presets}
          rules={values.rules}
          hits={data.form.custom && same ? live?.hits : undefined}
          ignoresMarks={!values.trustDevices || values.trustExceptions.length > 0}
        />
      )}
    </>
  );
}

export function PriorityCard({
  form,
  values,
  data,
  errors,
  showLineSettings,
}: {
  showLineSettings: () => void;
  form: Form;
  values: SqmForm;
  data: SqmData;
  errors: SqmErrors;
}): ReactElement {
  const conflict = priorityConflict(data);
  const active = values.automatic || values.custom;
  const wasActive = data.form.automatic || data.form.custom;
  const preview = active && (!wasActive || values.repair);
  return (
    <Card aria-label="Traffic priorities (DSCP)">
      <CardHeading
        title="Traffic priorities (DSCP)"
        description="Choose which traffic goes first when your connection is busy."
      />
      <CardContent>
        <div className="@container">
          <div className="grid divide-y @min-[44rem]:grid-cols-2 @min-[44rem]:gap-x-10 @min-[44rem]:divide-y-0">
            {(['automatic', 'custom'] as const).map((key) => (
              <form.Field key={key} name={key}>
                {(field) => (
                  <FormField
                    field={field}
                    id={key}
                    label={key === 'automatic' ? 'Automatic traffic priorities' : 'Custom rules and presets'}
                    status={values.enabled ? undefined : 'Needs Smart Queue on.'}
                    hint={
                      key === 'automatic'
                        ? 'Recognise Teams and Zoom calls and detect large downloads and P2P transfers.'
                        : 'Set priorities by device and service, with or without automatic detection.'
                    }
                    why={
                      key === 'automatic'
                        ? 'Uses service addresses, ports and connection counters. Packet contents stay private. Devices routed through a VPN may be skipped.'
                        : 'Create rules or choose an application preset. Turning this off pauses your rules and keeps them saved. Either switch uses Diffserv4 and restores priorities on downloads.'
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
                          const next = on || (key === 'custom' ? values.automatic : values.custom);
                          if (!next) form.setFieldValue('repair', false);
                          if (!wasActive) {
                            form.setFieldValue('prioritise', next || data.form.prioritise);
                            form.setFieldValue('restoreDscp', next || data.form.restoreDscp);
                          }
                        }}
                      />
                    )}
                  </FormField>
                )}
              </form.Field>
            ))}
          </div>
        </div>
        <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1 border-t py-2 text-sm">
          <div className="flex flex-wrap items-center gap-2">
            <span className="font-medium">Fair share per device</span>
            <Badge variant={values.perDevice ? 'success' : 'secondary'}>
              {values.perDevice ? 'On' : 'Off'}
              {values.perDevice !== data.form.perDevice ? ' after save' : ''}
            </Badge>
          </div>
          <Button
            type="button"
            size="sm"
            variant="link"
            className="px-0"
            aria-controls="perDevice"
            onClick={() => {
              showLineSettings();
              requestAnimationFrame(() => {
                const control = document.getElementById('perDevice');
                control?.focus({ preventScroll: true });
                control?.scrollIntoView({ block: 'center' });
              });
            }}
          >
            Edit in Your line <ArrowUpIcon aria-hidden className="size-3.5" />
          </Button>
        </div>
        <PriorityQueueOptions form={form} values={values} data={data} />
        {active && (
          <div className="grid min-w-0 gap-4 border-t pt-4">
            {conflict && (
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
                      form.setFieldValue('prioritise', true);
                      form.setFieldValue('restoreDscp', true);
                    }}
                  >
                    Use recommended settings
                  </Button>
                )}
              </Note>
            )}
            {preview && (
              <Note tone="info" icon={<InfoIcon />} title="Changes on save">
                Smart Queue switches to Prioritise by traffic type (Diffserv4, both ways) and turns on Keep devices’ priorities on
                downloads: each download gets its own connection’s mark in place of your provider’s. Uploads leave with the marks
                they have. Turning priorities off restores the previous queue mode and download priority settings. Your line
                controls speeds and fair sharing separately.
              </Note>
            )}
            {values.automatic && (
              <>
                <div className="divide-y">
                  {(['p2p', 'downloads'] as const).map((name) => (
                    <form.Field key={name} name={name}>
                      {(field) => (
                        <SelectField
                          field={field}
                          id={name}
                          label={name === 'p2p' ? 'P2P transfers' : 'Large downloads'}
                          options={options}
                          hint={
                            name === 'p2p'
                              ? `Many active peers on one local port: ${swarmText(values)}.`
                              : 'Heavy TCP downloads can match in about four seconds. Slower ones need more time. UDP stays in Observe.'
                          }
                        />
                      )}
                    </form.Field>
                  ))}
                </div>
                <p className="text-xs text-muted-foreground">
                  Observe shows likely matches without changing them. Background lets transfers yield when the line fills. It sets
                  no speed limit.
                </p>
                <SwarmSettings form={form} values={values} errors={errors} />
              </>
            )}
            <Editor form={form} values={values} data={data} />
            {errors.rules !== undefined && <p className="text-sm text-destructive">{errors.rules}</p>}
          </div>
        )}
        {!active && wasActive && (
          <Note tone="info" icon={<InfoIcon />}>
            Saving pauses all rules and detection and restores the queue settings you haven’t changed. Your rules and presets stay
            saved.
          </Note>
        )}
      </CardContent>
    </Card>
  );
}
