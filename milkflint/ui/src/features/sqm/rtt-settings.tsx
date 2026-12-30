import { tx } from '@/i18n/core';
// Smart Queue's round-trip settings, at the foot of More settings: the
// measurement's switch, and indented under it the setting that uses it,
// which can't be changed until it's on (./rtt.ts). Beside each, while it's
// on, what sch_cake is doing now (milkflint.cake_rtt).
import { type ReactElement, type ReactNode, useId } from 'react';
import { type ControlProps, FormField } from '@/components/form';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import { firstError } from '@/lib/form/errors';
import type { SettingsFormApi } from '@/lib/form/use-settings-form';
import { useLive } from '@/lib/query/use-live';
import { downloadTargetMs, type SqmData, type SqmForm } from './model';
import { sqmQueries } from './queries';
import {
  rttTrackLabelText,
  rwndLabelText,
  type RttChoice,
  rttSwitched,
  rttTrackNow,
  rwndLeftOut,
  rwndNow,
  rwndOptions,
  rwndTooHigh,
} from './rtt';
import { rttIdle } from './surface';

type Form = SettingsFormApi<SqmForm>;

const needsTrackText = (): string => tx('sqm', 'rttSettings.needsOn', { RTT_TRACK_LABEL: rttTrackLabelText() });

// Radix's Select can't hold '' as a value
const OFF = 'off';

/** Lines under a setting's label, each on its own */
function Lines({ lines }: { lines: (string | undefined)[] }): ReactNode {
  const shown = lines.filter((l): l is string => l !== undefined);
  if (shown.length === 0) return undefined;
  return shown.map((l) => (
    <span key={l} className="block">
      {l}
    </span>
  ));
}

function Choices({
  value,
  options,
  disabled,
  control,
  onChange,
  onBlur,
}: {
  value: string;
  options: RttChoice[];
  disabled: boolean;
  control: ControlProps;
  onChange: (value: string) => void;
  onBlur: () => void;
}): ReactElement {
  return (
    <Select
      value={value === '' ? OFF : value}
      disabled={disabled}
      onValueChange={(v) => {
        onChange(v === OFF ? '' : v);
      }}
    >
      <SelectTrigger {...control} onBlur={onBlur}>
        <SelectValue />
      </SelectTrigger>
      <SelectContent>
        {options.map((o) => (
          <SelectItem key={o.value} value={o.value === '' ? OFF : o.value} disabled={o.disabled}>
            {o.label}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}

export function RttSettings({ form, values, data }: { form: Form; values: SqmForm; data: SqmData }): ReactElement {
  const id = useId();
  const saved = data.form;
  // what sch_cake has now: often while something is saved on, now and then
  // otherwise (one turned on by hand shows as in use)
  const savedOn = saved.rttTrack || saved.rwndClamp !== '';
  const live = useLive(sqmQueries.rtt(savedOn ? 2000 : 10_000)).data;
  const idle = rttIdle(values, data);
  const target = downloadTargetMs(values.latency, data.iqdiscOpts);
  const savedTarget = downloadTargetMs(saved.latency, data.iqdiscOpts);
  const needs = values.rttTrack ? undefined : needsTrackText();
  return (
    <section aria-labelledby={`${id}-title`}>
      <div className="flex flex-col gap-1 pt-3.5">
        <h3 id={`${id}-title`} className="text-sm font-semibold">
          {tx('sqm', 'rttSettings.roundTrips')}
        </h3>
        <p className="text-xs text-muted-foreground">{tx('sqm', 'rttSettings.eachTakesEffectAtOnceWithoutRestarting')}</p>
      </div>
      <div className="divide-y">
        <form.Field name="rttTrack">
          {(field) => (
            <FormField
              field={field}
              id="rttTrack"
              label={rttTrackLabelText()}
              hint={tx('sqm', 'rttSettings.timesEachTCPConnectionsTripToIts')}
              why={<>{tx('sqm', 'rttSettings.onItsOwnItChangesNothingCAKE')}</>}
              status={<Lines lines={[idle, rttTrackNow(saved.rttTrack, live)]} />}
            >
              {(control) => (
                <Switch
                  {...control}
                  name={field.name}
                  checked={field.state.value}
                  // one that's on can still go off
                  disabled={idle !== undefined && !field.state.value}
                  onCheckedChange={(on) => {
                    const now = form.store.state.values;
                    const next = rttSwitched(now, on);
                    field.handleChange(on);
                    if (next.rwndClamp !== now.rwndClamp) form.setFieldValue('rwndClamp', next.rwndClamp);
                  }}
                  onBlur={field.handleBlur}
                />
              )}
            </FormField>
          )}
        </form.Field>
        <div
          role="group"
          aria-label={tx('sqm', 'rttSettings.theSettingThatUses', { RTT_TRACK_LABEL: rttTrackLabelText() })}
          className="flex flex-col border-l-2 border-border/60 pl-3"
        >
          <div className="divide-y">
            <form.Field name="rwndClamp">
              {(field) => (
                <FormField
                  field={field}
                  id="rwndClamp"
                  label={rwndLabelText()}
                  hint={tx('sqm', 'rttSettings.asksEachDownloadsServerToSendNo')}
                  why={<>{tx('sqm', 'rttSettings.aServerSendsAsMuchAsYour')}</>}
                  status={
                    <Lines
                      lines={[
                        needs,
                        // one saved so before (by hand) that this save leaves alone gets a note: the check
                        // doesn't stop the save; else which of the choices can't be picked here, if any
                        values.rttTrack && firstError(field.state.meta.errors) === undefined
                          ? (rwndTooHigh(values.rwndClamp, target) ?? rwndLeftOut(target))
                          : undefined,
                        rwndNow(saved, live, savedTarget),
                      ]}
                    />
                  }
                >
                  {(control) => (
                    <Choices
                      value={field.state.value}
                      options={rwndOptions(field.state.value, target)}
                      disabled={!values.rttTrack}
                      control={control}
                      onChange={(v) => {
                        field.handleChange(v);
                      }}
                      onBlur={field.handleBlur}
                    />
                  )}
                </FormField>
              )}
            </form.Field>
          </div>
        </div>
      </div>
    </section>
  );
}
