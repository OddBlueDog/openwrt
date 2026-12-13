import { useQuery } from '@tanstack/react-query';
import { InfoIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { FormField, SelectField } from '@/components/form';
import { MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Switch } from '@/components/ui/switch';
import type { SettingsFormApi } from '@/lib/form/use-settings-form';
import { formatBytes } from '@/lib/format';
import { useLive } from '@/lib/query/use-live';
import type { PriorityStatus } from './api';
import type { SqmData, SqmForm, SqmErrors } from './model';
import { modes, newRule, priorityConflict, SWARM } from './priorities';
import { MatchActivity } from './priority-activity';
import { Rules } from './priority-rules';
import { DeviceTrust, PriorityAlerts } from './priority-trust';
import { deviceFor, type PriorityDevice } from './priority-devices';
import { maxRules } from './priority-presets';
import { PriorityQueueOptions } from './priority-queue';
import { backgroundRisk } from './surface';
import { sqmQueries } from './queries';

type Form = SettingsFormApi<SqmForm>;
const title = (s: string): string => s.slice(0, 1).toUpperCase() + s.slice(1);
const options = modes.map((value) => ({ value, label: title(value) }));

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
      title="P2P detection thresholds"
      summary={usual ? 'Default' : swarmText(values)}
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

function Activity({
  live,
  custom,
  full,
  devices,
  keep,
}: {
  live: PriorityStatus | undefined;
  custom: boolean;
  full: boolean;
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
          {custom && full
            ? 'Remove a rule before adding another exception.'
            : custom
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
            disabled={!custom || full}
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
  // Keep Normal prepends a rule. Reset the index-based view so the new
  // exception is visible even when the old list was filtered.
  const [kept, setKept] = useState(0);
  const saved = data.form.automatic || data.form.custom;
  const { data: live, at, error } = useLive({ ...sqmQueries.priorities(), enabled: saved });
  const same =
    values.custom === data.form.custom &&
    values.p2p === data.form.p2p &&
    values.downloads === data.form.downloads &&
    values.p2pPeers === data.form.p2pPeers &&
    values.p2pMinMbit === data.form.p2pMinMbit &&
    values.automatic === data.form.automatic &&
    values.trustDevices === data.form.trustDevices &&
    JSON.stringify(values.trustExceptions) === JSON.stringify(data.form.trustExceptions) &&
    JSON.stringify(values.rules) === JSON.stringify(data.form.rules);
  return (
    <>
      {values.custom && (
        <Rules
          key={kept}
          showFirst={kept > 0}
          form={form}
          devices={devices}
          presets={values.presets}
          rules={values.rules}
          hits={data.form.custom && same ? live?.hits : undefined}
          ignoresMarks={!values.trustDevices || values.trustExceptions.length > 0}
        />
      )}
      <DeviceTrust form={form} values={values} devices={devices} />
      {saved && !same && (
        <p className="text-xs text-muted-foreground">Activity reflects the saved priorities until you save your changes.</p>
      )}
      {saved && data.form.watchPriority && <PriorityAlerts live={live} devices={devices} stale={error !== undefined} />}
      {values.automatic && data.form.automatic ? (
        <Activity
          custom={values.custom}
          full={values.rules.length >= maxRules}
          devices={devices}
          live={live}
          keep={(device) => {
            form.setFieldValue('rules', [newRule(device), ...values.rules]);
            setKept((n) => n + 1);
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
    </>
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
          With multi-queue on, a call or game can wait behind a transfer on the same queue.
          {downloadRisk && ' One download queue can reduce that delay but may limit top speed on fast lines.'}
          {uploadOverride &&
            ' Upload multi-queue is on separately. If your router uses several upload queues, check Advanced → Queue.'}
          {!customBackground && ' To keep multi-queue, you can switch Background transfers to Observe.'}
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

export function PriorityCard({ form, values, data, errors }: PriorityProps): ReactElement {
  const conflict = priorityConflict(data);
  const active = values.automatic || values.custom;
  const wasActive = data.form.automatic || data.form.custom;
  const preview = active && (!wasActive || values.repair);
  const advice = <QueueAdvice form={form} values={values} data={data} errors={errors} />;
  return (
    <Card aria-label="Traffic priorities (DSCP)">
      <CardHeading
        title="Traffic priorities (DSCP)"
        description="Optional. Choose what goes first when the line is busy. You can use either option or both."
      />
      <CardContent>
        <div className="@container">
          <div className="grid divide-y border-t @min-[40rem]:grid-cols-2 @min-[40rem]:divide-x @min-[40rem]:divide-y-0 @min-[40rem]:[&>*:first-child]:pr-6 @min-[40rem]:[&>*:last-child]:pl-6">
            {(['automatic', 'custom'] as const).map((key) => (
              <form.Field key={key} name={key}>
                {(field) => (
                  <FormField
                    field={field}
                    id={key}
                    layout="toggle"
                    label={key === 'automatic' ? 'Automatic traffic priorities' : 'Custom rules and presets'}
                    status={values.enabled ? undefined : 'Needs Smart Queue on.'}
                    hint={
                      key === 'automatic'
                        ? 'Recognise Teams and Zoom calls, file sharing and large downloads.'
                        : 'Set priorities for specific devices, games or services.'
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
                        }}
                      />
                    )}
                  </FormField>
                )}
              </form.Field>
            ))}
          </div>
        </div>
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
                    }}
                  >
                    Use recommended settings
                  </Button>
                )}
              </Note>
            )}
            {preview && (
              <Note tone="info" icon={<InfoIcon />} title="Changes on save">
                Smart Queue will prioritise traffic in both directions and apply each connection’s priority to its replies.
                Turning both switches off restores your previous queue settings.
              </Note>
            )}
            {values.automatic && (
              <>
                <div className="@container">
                  <div className="grid gap-4 @min-[36rem]:grid-cols-2 @min-[36rem]:gap-12">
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
                                ? `Many active peers on one local port: ${swarmText(values)}.`
                                : 'Detect sustained downloads over TCP. UDP downloads stay in Observe.'
                            }
                          />
                        )}
                      </form.Field>
                    ))}
                  </div>
                </div>
                <p className="text-xs text-muted-foreground">
                  <strong>Observe</strong> shows matches without changing priority. <strong>Background</strong> lets other traffic
                  go first when the connection is busy.
                </p>
                <SwarmSettings form={form} values={values} errors={errors} />
              </>
            )}
            {advice}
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
        {!active && advice}
        <PriorityQueueOptions form={form} values={values} data={data} />
      </CardContent>
    </Card>
  );
}
