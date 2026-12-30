import type { ReactElement } from 'react';
import { FormField } from '@/components/form';
import { Input } from '@/components/ui/input';
import type { SettingsFormApi } from '@/lib/form/use-settings-form';
import type { SqmForm } from './model';

/** A speed typed in Mbit/s. */
export function Speed({
  form,
  id,
  label,
}: {
  form: SettingsFormApi<SqmForm>;
  id: 'downloadMbit' | 'uploadMbit' | 'downloadMinMbit' | 'downloadMaxMbit' | 'uploadMinMbit' | 'uploadMaxMbit';
  label: string;
}): ReactElement {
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
