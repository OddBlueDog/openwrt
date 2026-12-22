// Smart Queue's settings on the page: the line's speeds and its connection
// type first, then the less often changed ones under More settings, the
// round-trip ones at their foot (./rtt-settings.tsx). The
// expert ones (multi-queue, the upload's ACK filter and memory) are in the
// advanced sheet; the page still offers the ACK filter when the speeds call
// for it, and one CAKE when multi-queue can't run with what's set.
import { InfoIcon, TriangleAlertIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { CardHeading } from '@/components/card-heading';
import { FormField, SelectField, SwitchField } from '@/components/form';
import { MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import type { SettingsFormApi } from '@/lib/form/use-settings-form';
import { ACK_FILTER_RATIO, suggestsAckFilter } from './ack-filter';
import {
  type LatencyTarget,
  latencyTargets,
  type LinkPreset,
  linkPresets,
  presetOverhead,
  type SqmData,
  type SqmErrors,
  type SqmForm,
} from './model';
import { LimitCalculator } from './limit-calculator';
import { QueueMode } from './queue-mode';
import { RttSettings } from './rtt-settings';
import { customLinkLabel, linkNearText, linkUnasked, moreSummary } from './surface';

type Form = SettingsFormApi<SqmForm>;

const isPreset = (v: string): v is LinkPreset => v in linkPresets;
const isLatency = (v: string): v is LatencyTarget => v in latencyTargets;

function Speed({ form, id, label }: { form: Form; id: 'downloadMbit' | 'uploadMbit'; label: string }): ReactElement {
  return (
    <form.Field name={id}>
      {(field) => (
        <FormField field={field} id={id} layout="stacked" label={label}>
          {(control) => (
            <div className="flex items-center gap-2">
              <Input
                {...control}
                inputMode="decimal"
                className="tabular"
                value={field.state.value}
                aria-describedby={[`${id}-unit`, control['aria-describedby']].filter((x) => x !== undefined).join(' ')}
                onChange={(e) => {
                  field.handleChange(e.target.value.trim());
                }}
                onBlur={field.handleBlur}
              />
              <span id={`${id}-unit`} className="shrink-0 text-sm text-muted-foreground">
                Mbit/s
              </span>
            </div>
          )}
        </FormField>
      )}
    </form.Field>
  );
}

function ConnectionType({ form, values, data }: { form: Form; values: SqmForm; data: SqmData }): ReactElement {
  // OpenWrt's own queue comes without compensation: ask, rather than show that as chosen
  const ask = linkUnasked(data) && values.link === 'none';
  const near = values.link === 'custom' && data.form.link === 'custom' ? data.linkNear : undefined;
  return (
    <form.Field name="link">
      {(field) => (
        <FormField
          field={field}
          id="link"
          layout="stacked"
          label="Connection type"
          hint="If unsure, start with Fibre / Ethernet."
          status={
            ((values.link === 'none' && (!ask || values.enabled)) || near !== undefined) && (
              <>
                {values.link === 'none' && (
                  <span className="mt-1 block text-warning">
                    {ask
                      ? 'Choose your connection type before saving to account for the extra bytes on your line.'
                      : 'With no compensation, the queue can build up in your modem instead.'}
                  </span>
                )}
                {near !== undefined && <span className="mt-1 block">{linkNearText(near, data.form.device)}</span>}
              </>
            )
          }
          why={
            <>
              Each kind of line adds bytes of its own to every packet (framing, ATM cells, a PPPoE header). Without them, CAKE
              counts packets as smaller than the line carries them, small ones such as acknowledgements most of all, so the queue
              builds up in your modem instead. Each choice sets sqm’s linklayer, overhead and tcMPU (and CAKE’s ptm for VDSL2);
              the Advanced sheet’s Line tab has them one by one.
            </>
          }
        >
          {(control) => (
            <Select
              value={ask ? '' : field.state.value}
              onValueChange={(v) => {
                field.handleChange(isPreset(v) ? v : 'custom');
              }}
            >
              <SelectTrigger {...control} onBlur={field.handleBlur}>
                <SelectValue placeholder="Choose your connection type" />
              </SelectTrigger>
              <SelectContent>
                {Object.entries(linkPresets).map(([key, p]) => (
                  <SelectItem key={key} value={key}>
                    {p.linklayer === 'none'
                      ? `${p.label} (not recommended)`
                      : `${p.label} · ${presetOverhead(p, values.device)} bytes`}
                  </SelectItem>
                ))}
                {values.link === 'custom' && <SelectItem value="custom">{customLinkLabel(data.linkNear)}</SelectItem>}
              </SelectContent>
            </Select>
          )}
        </FormField>
      )}
    </form.Field>
  );
}

function More({ form, values, data, errors, showMode = false }: SettingsProps): ReactElement {
  const unusual = moreSummary(values, data);
  return (
    <MoreSettings
      summary={unusual.length > 0 ? unusual.join(' · ') : 'Latency target, interface, priorities and round trips'}
      forceOpen={errors.rwndClamp !== undefined || showMode}
    >
      <form.Field name="latency">
        {(field) => (
          <SelectField
            field={field}
            id="latency"
            label="Latency target"
            hint="Choose Low for shorter queues at the cost of some speed."
            why="Low asks big downloads and uploads to slow down sooner, so their queues stay shorter, for a little less speed. CAKE’s rtt, in both directions’ options (iqdisc_opts, eqdisc_opts)."
            options={[
              ...Object.entries(latencyTargets).flatMap(([key, t]) => (isLatency(key) ? [{ value: key, label: t.label }] : [])),
              ...(values.latency === 'custom' ? [{ value: 'custom' as const, label: 'Custom: see Advanced' }] : []),
            ]}
          />
        )}
      </form.Field>
      <form.Field name="device">
        {(field) => (
          <SelectField
            field={field}
            id="device"
            label="Interface"
            hint={
              data.pppoe === undefined
                ? 'Where to shape: your internet (WAN) port.'
                : `Where to shape: with PPPoE, the session’s own device (${data.pppoe}).`
            }
            why={
              data.pppoe === undefined
                ? 'sqm’s interface. The download is shaped on an ifb device sqm-scripts makes for it.'
                : `There CAKE reads the packets inside the PPPoE session; on the port it sees only PPPoE frames. sqm’s interface.`
            }
            // the WAN's device even while a PPPoE session's is down
            options={[
              ...new Set([values.device, ...(data.wanDevice === undefined ? [] : [data.wanDevice]), ...data.devices]),
            ].map((d) => ({ value: d, label: d === data.wanDevice ? `${d} (WAN)` : d }))}
          />
        )}
      </form.Field>
      <QueueMode form={form} values={values} data={data} />
      <RttSettings form={form} values={values} data={data} />
    </MoreSettings>
  );
}

interface SettingsProps {
  form: Form;
  values: SqmForm;
  data: SqmData;
  errors: SqmErrors;
  /** a link asked for the queue's mode, under More settings */
  showMode?: boolean;
}

export function SettingsCard({ form, values, data, errors, showMode }: SettingsProps): ReactElement {
  const ackChanged = values.ackFilter !== data.form.ackFilter;
  const suggestAck = values.enabled && values.ackFilter === 'off' && suggestsAckFilter(values.downloadMbit, values.uploadMbit);
  return (
    <Card>
      <CardHeading
        title="Your line"
        description="Start with 90% of each measured speed to leave room for calls and games."
        action={
          <LimitCalculator
            onUse={(download, upload) => {
              form.setFieldValue('downloadMbit', download);
              form.setFieldValue('uploadMbit', upload);
            }}
          />
        }
      />
      <CardContent>
        <div className="@container divide-y">
          <div className="grid gap-4 pb-4 @min-[28rem]:grid-cols-2 @min-[48rem]:grid-cols-[1fr_1fr_1.3fr] @min-[48rem]:gap-6">
            <Speed form={form} id="downloadMbit" label="Download limit" />
            <Speed form={form} id="uploadMbit" label="Upload limit" />
            <div className="min-w-0 @min-[28rem]:col-span-2 @min-[48rem]:col-span-1">
              <ConnectionType form={form} values={values} data={data} />
            </div>
          </div>
          <form.Field name="perDevice">
            {(field) => (
              <SwitchField
                field={field}
                id="perDevice"
                layout="toggle"
                label="Fair share per device"
                hint="Stop one device taking most of the speed by opening lots of connections."
                why="CAKE’s per-host isolation behind NAT: nat, dual-dsthost and ingress in the download’s options (iqdisc_opts), nat and dual-srchost in the upload’s (eqdisc_opts)."
              />
            )}
          </form.Field>

          {errors.multiQueue !== undefined && (
            <Note tone="destructive" icon={<TriangleAlertIcon />} title="Multi-queue can’t run with this" className="py-3.5">
              <div className="flex flex-col items-start gap-2">
                <span>{errors.multiQueue}</span>
                <Button
                  size="sm"
                  variant="outline"
                  id="multiQueue"
                  onClick={() => {
                    form.setFieldValue('multiQueue', 'off');
                  }}
                >
                  Use one download queue
                </Button>
              </div>
            </Note>
          )}
          {(suggestAck || ackChanged) && (
            <Note
              tone="info"
              icon={<InfoIcon />}
              title={ackChanged ? 'The upload ACK filter turns on when you save' : 'Try the upload ACK filter'}
              className="py-3.5"
            >
              {ackChanged ? (
                'It’s in Advanced (Upload) afterwards, with the rest of CAKE’s options.'
              ) : (
                <div className="flex flex-col items-start gap-2">
                  <span>
                    Your download is over {ACK_FILTER_RATIO} times your upload, so the acknowledgements downloads send back can
                    fill the upload and hold them back. The filter drops the ones a newer one has replaced (CAKE’s ack-filter).
                  </span>
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() => {
                      form.setFieldValue('ackFilter', 'on');
                    }}
                  >
                    Turn the ACK filter on
                  </Button>
                </div>
              )}
            </Note>
          )}
        </div>
        <More form={form} values={values} data={data} errors={errors} showMode={showMode ?? false} />
      </CardContent>
    </Card>
  );
}
