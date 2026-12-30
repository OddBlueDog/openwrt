import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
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
import { Speed } from './speed-field';
import { customLinkLabel, linkNearText, linkUnasked, moreSummary } from './surface';
import { SpeedMode, VaryingMore, VaryingSettings } from './varying-settings';

type Form = SettingsFormApi<SqmForm>;

const isPreset = (v: string): v is LinkPreset => v in linkPresets;
const isLatency = (v: string): v is LatencyTarget => v in latencyTargets;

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
          label={tx('sqm', 'link.label')}
          hint={tx('sqm', 'settings.ifUnsureStartWithFibreEthernet')}
          status={
            ((values.link === 'none' && (!ask || values.enabled)) || near !== undefined) && (
              <>
                {values.link === 'none' && (
                  <span className="mt-1 block text-warning">
                    {ask ? tx('sqm', 'settings.chooseYourConnectionTypeBeforeSavingTo') : tx('sqm', 'link.noCompensation')}
                  </span>
                )}
                {near !== undefined && <span className="mt-1 block">{linkNearText(near, data.form.device)}</span>}
              </>
            )
          }
          why={<>{tx('sqm', 'link.why')}</>}
        >
          {(control) => (
            <Select
              value={ask ? '' : field.state.value}
              onValueChange={(v) => {
                field.handleChange(isPreset(v) ? v : 'custom');
              }}
            >
              <SelectTrigger {...control} onBlur={field.handleBlur}>
                <SelectValue placeholder={tx('sqm', 'link.placeholder')} />
              </SelectTrigger>
              <SelectContent>
                {Object.entries(linkPresets).map(([key, p]) => (
                  <SelectItem key={key} value={key}>
                    {p.linklayer === 'none'
                      ? tx('sqm', 'settings.notRecommended', { label: p.label })
                      : tx('sqm', 'settings.bytes', { label: p.label, value: presetOverhead(p, values.device) })}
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
      summary={unusual.length > 0 ? unusual.join(' · ') : tx('sqm', 'settings.latencyTargetInterfacePrioritiesAndRoundTrips')}
      forceOpen={errors.rwndClamp !== undefined || errors.delayMs !== undefined || errors.reflectors !== undefined || showMode}
    >
      {values.speedMode === 'varying' && <VaryingMore form={form} />}
      <form.Field name="latency">
        {(field) => (
          <SelectField
            field={field}
            id="latency"
            label={tx('sqm', 'latency.label')}
            hint={tx('sqm', 'settings.chooseLowForShorterQueuesAtThe')}
            why={tx('sqm', 'latency.why')}
            options={[
              ...Object.entries(latencyTargets).flatMap(([key, t]) => (isLatency(key) ? [{ value: key, label: t.label }] : [])),
              ...(values.latency === 'custom' ? [{ value: 'custom' as const, label: tx('sqm', 'link.option.custom') }] : []),
            ]}
          />
        )}
      </form.Field>
      <form.Field name="device">
        {(field) => (
          <SelectField
            field={field}
            id="device"
            label={tx('sqm', 'device.label')}
            hint={data.pppoe === undefined ? tx('sqm', 'device.hint') : tx('sqm', 'device.hintPppoe', { pppoe: data.pppoe })}
            why={data.pppoe === undefined ? tx('sqm', 'device.why') : tx('sqm', 'device.whyPppoe')}
            // the WAN's device even while a PPPoE session's is down
            options={[
              ...new Set([values.device, ...(data.wanDevice === undefined ? [] : [data.wanDevice]), ...data.devices]),
            ].map((d) => ({ value: d, label: d === data.wanDevice ? tx('sqm', 'settings.wAN', { d }) : d }))}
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
  const varying = values.speedMode === 'varying';
  const suggestAck = values.enabled && values.ackFilter === 'off' && suggestsAckFilter(values.downloadMbit, values.uploadMbit);
  return (
    <Card>
      <CardHeading
        title={tx('sqm', 'line.title')}
        description={tx('sqm', 'settings.startWith90OfEachMeasuredSpeed')}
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
          <div className="pb-4">
            <SpeedMode form={form} />
          </div>
          <div className="grid gap-4 py-4 @min-[28rem]:grid-cols-2 @min-[48rem]:grid-cols-[1fr_1fr_1.3fr] @min-[48rem]:gap-6">
            <Speed
              form={form}
              id="downloadMbit"
              label={varying ? tx('sqm', 'varying.downloadTypical') : tx('sqm', 'page.downloadLimit')}
            />
            <Speed
              form={form}
              id="uploadMbit"
              label={varying ? tx('sqm', 'varying.uploadTypical') : tx('sqm', 'page.uploadLimit')}
            />
            <div className="min-w-0 @min-[28rem]:col-span-2 @min-[48rem]:col-span-1">
              <ConnectionType form={form} values={values} data={data} />
            </div>
          </div>
          {varying && <VaryingSettings form={form} values={values} />}
          <form.Field name="perDevice">
            {(field) => (
              <SwitchField
                field={field}
                id="perDevice"
                layout="toggle"
                label={tx('sqm', 'more.perDevice')}
                hint={tx('sqm', 'settings.stopOneDeviceTakingMostOfThe')}
                why={tx('sqm', 'perDevice.why')}
              />
            )}
          </form.Field>

          {errors.multiQueue !== undefined && (
            <Note tone="destructive" icon={<TriangleAlertIcon />} title={tx('sqm', 'line.multiQueue.title')} className="py-3.5">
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
                  {tx('sqm', 'settings.useOneDownloadQueue')}
                </Button>
              </div>
            </Note>
          )}
          {(suggestAck || ackChanged) && (
            <Note
              tone="info"
              icon={<InfoIcon />}
              title={ackChanged ? tx('sqm', 'line.ack.changedTitle') : tx('sqm', 'line.ack.suggestTitle')}
              className="py-3.5"
            >
              {ackChanged ? (
                tx('sqm', 'line.ack.changed')
              ) : (
                <div className="flex flex-col items-start gap-2">
                  <span>
                    <T ns="sqm" k="settings.yourDownloadIsOverTimesYourUpload" values={{ ACK_FILTER_RATIO }} />
                  </span>
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() => {
                      form.setFieldValue('ackFilter', 'on');
                    }}
                  >
                    {tx('sqm', 'line.ack.turnOn')}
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
