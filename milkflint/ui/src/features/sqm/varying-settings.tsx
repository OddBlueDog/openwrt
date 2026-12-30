// The settings of a line whose speed varies (./varying.ts): whether it does,
// its limits and how readily it's slowed, on the card; the threshold and the
// servers asked, under More settings.
import type { ReactElement } from 'react';
import { FormField, SegmentedField, SelectField } from '@/components/form';
import { Input } from '@/components/ui/input';
import type { SettingsFormApi } from '@/lib/form/use-settings-form';
import { tx } from '@/i18n/core';
import type { SqmForm } from './model';
import { Speed } from './speed-field';
import { SENSITIVITIES } from './varying';

type Form = SettingsFormApi<SqmForm>;

export function SpeedMode({ form }: { form: Form }): ReactElement {
  return (
    <form.Field name="speedMode">
      {(field) => (
        <SegmentedField
          field={field}
          id="speedMode"
          layout="stacked"
          label={tx('sqm', 'varying.mode')}
          hint={tx('sqm', 'varying.modeHint')}
          why={tx('sqm', 'varying.modeWhy')}
          options={[
            { value: 'fixed', label: tx('sqm', 'varying.fixed') },
            { value: 'varying', label: tx('sqm', 'varying.varies') },
          ]}
        />
      )}
    </form.Field>
  );
}

export function VaryingSettings({ form, values }: { form: Form; values: SqmForm }): ReactElement {
  const custom = !SENSITIVITIES.some((s) => s.ms === values.delayMs);
  return (
    <div className="grid gap-4 py-4">
      <div className="grid gap-4 @min-[28rem]:grid-cols-2 @min-[48rem]:grid-cols-4 @min-[48rem]:gap-6">
        <Speed form={form} id="downloadMinMbit" label={tx('sqm', 'varying.downloadMin')} />
        <Speed form={form} id="downloadMaxMbit" label={tx('sqm', 'varying.downloadMax')} />
        <Speed form={form} id="uploadMinMbit" label={tx('sqm', 'varying.uploadMin')} />
        <Speed form={form} id="uploadMaxMbit" label={tx('sqm', 'varying.uploadMax')} />
      </div>
      <form.Field name="delayMs">
        {(field) => (
          <SelectField
            field={field}
            id="sensitivity"
            layout="stacked"
            label={tx('sqm', 'varying.sensitivity')}
            hint={tx('sqm', 'varying.sensitivityHint')}
            options={[
              ...SENSITIVITIES.map((s) => ({ value: s.ms, label: s.label })),
              ...(custom ? [{ value: values.delayMs, label: tx('sqm', 'link.option.custom') }] : []),
            ]}
          />
        )}
      </form.Field>
    </div>
  );
}

function TextRow({
  form,
  name,
  label,
  hint,
  numeric = false,
}: {
  form: Form;
  name: 'delayMs' | 'reflectors';
  label: string;
  hint: string;
  numeric?: boolean;
}): ReactElement {
  return (
    <form.Field name={name}>
      {(field) => (
        <FormField field={field} id={name} label={label} hint={hint}>
          {(control) => (
            <Input
              {...control}
              inputMode={numeric ? 'numeric' : 'text'}
              className="tabular"
              value={field.state.value}
              onChange={(e) => {
                field.handleChange(numeric ? e.target.value.trim() : e.target.value);
              }}
              onBlur={field.handleBlur}
            />
          )}
        </FormField>
      )}
    </form.Field>
  );
}

export function VaryingMore({ form }: { form: Form }): ReactElement {
  return (
    <>
      <TextRow form={form} name="delayMs" numeric label={tx('sqm', 'varying.delay')} hint={tx('sqm', 'varying.delayHint')} />
      <TextRow form={form} name="reflectors" label={tx('sqm', 'varying.servers')} hint={tx('sqm', 'varying.serversHint')} />
    </>
  );
}
