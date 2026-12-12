import type { ReactElement } from 'react';
import { FormField } from '@/components/form';
import { MoreSettings } from '@/components/more-settings';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import type { SettingsFormApi } from '@/lib/form/use-settings-form';
import type { SqmData, SqmForm } from './model';
import { queueAfterOff } from './priorities';

export function PriorityQueueOptions({
  form,
  values,
  data,
}: {
  form: SettingsFormApi<SqmForm>;
  values: SqmForm;
  data: SqmData;
}): ReactElement {
  const managed = values.automatic || values.custom;
  // both switches turned off, not saved yet: the save puts these two back as
  // they were before priorities, so that's what shows, and they can't be
  // changed in the same save (the form still holds what priorities set)
  const leaving = !managed && (data.form.automatic || data.form.custom) ? queueAfterOff(data) : undefined;
  const prioritise = leaving?.prioritise ?? values.prioritise;
  const restoreDscp = leaving?.restoreDscp ?? values.restoreDscp;
  const locked = managed || leaving !== undefined;
  const downloadsTinned = restoreDscp || data.squash.squash_ingress === '0';
  const mode = prioritise ? 'By traffic type' : 'Simple';
  const downloads = restoreDscp ? 'Download priorities kept' : 'Download priorities off';
  return (
    <MoreSettings title="Queue settings" summary={mode + ' · ' + downloads}>
      {managed && (
        <p className="py-3 text-xs text-muted-foreground">
          Smart Queue manages these settings while either priority switch is on.
        </p>
      )}
      {leaving !== undefined && (
        <p className="py-3 text-xs text-muted-foreground">
          Saving puts these back as they were before traffic priorities were turned on. Change them after you save.
        </p>
      )}
      <form.Field name="prioritise">
        {(field) => (
          <FormField
            field={field}
            id="mode"
            label="Mode"
            hint={
              prioritise
                ? 'Calls and games go ahead of downloads and backups.'
                : 'One fair queue for everything. Best for most homes.'
            }
            why={
              prioritise
                ? downloadsTinned
                  ? 'CAKE uses DSCP marks to group uploads and downloads by priority with layer_cake.qos.'
                  : 'CAKE uses DSCP marks to group uploads by priority with layer_cake.qos. Turn on Keep devices’ priorities on downloads to apply the same priorities to replies.'
                : 'CAKE shares the line fairly between connections with piece_of_cake.qos. Small flows such as calls and games still go first.'
            }
          >
            {(control) => (
              <Select
                disabled={locked}
                value={(leaving?.prioritise ?? field.state.value) ? 'layer' : 'simple'}
                onValueChange={(v) => {
                  field.handleChange(v === 'layer');
                }}
              >
                <SelectTrigger {...control} onBlur={field.handleBlur}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="simple">Simple (piece_of_cake)</SelectItem>
                  <SelectItem value="layer">Prioritise by traffic type (layer_cake)</SelectItem>
                </SelectContent>
              </Select>
            )}
          </FormField>
        )}
      </form.Field>
      <form.Field name="restoreDscp">
        {(field) => (
          <FormField
            field={field}
            id="restoreDscp"
            label="Keep devices’ priorities on downloads"
            hint={values.enabled ? 'Downloads get back the priority mark their connection was sent with.' : undefined}
            status={values.enabled ? undefined : 'Needs Smart Queue on.'}
            why={
              <>
                Devices mark what they send as calls, video or background transfers (DSCP), but the marks don’t survive the way
                back from the internet. This puts each connection’s mark back on its downloads, so Wi-Fi sends a call’s ahead of
                other traffic and a backup’s behind it
                {prioritise ? ', and Prioritise by traffic type applies to downloads as well' : ''}. Sets
                milkflint.cake.dscp_restore, with sqm’s squash_dscp and squash_ingress.
                {!restoreDscp && data.squash.squash_dscp === '0' && (
                  <span className="mt-1 block">
                    Downloads keep your provider’s marks now (set in LuCI). This needs CAKE to clear them, so they’re cleared, and
                    stay so if you turn it off again.
                  </span>
                )}
              </>
            }
          >
            {(control) => (
              <Switch
                {...control}
                name={field.name}
                checked={leaving?.restoreDscp ?? field.state.value}
                disabled={!values.enabled || locked}
                onCheckedChange={(checked) => {
                  field.handleChange(checked);
                }}
                onBlur={field.handleBlur}
              />
            )}
          </FormField>
        )}
      </form.Field>
    </MoreSettings>
  );
}
