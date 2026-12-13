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
  // Preview the managed settings without overwriting a manual draft. If both
  // switches go back off before saving, the original controls are intact.
  const installing = managed && (!(data.form.automatic || data.form.custom) || values.repair);
  const prioritise = installing || (leaving?.prioritise ?? values.prioritise);
  const restoreDscp = installing || (leaving?.restoreDscp ?? values.restoreDscp);
  const locked = managed || leaving !== undefined;
  // Disabling restoration removes the ingress flag it installed. A manual
  // setting that used provider marks all along stays in effect.
  const editingMarks =
    values.restoreDscp !== data.form.restoreDscp || (values.restoreDscp && values.prioritise !== data.form.prioritise);
  const sortDownloads =
    installing || (leaving?.sortDownloads ?? (editingMarks ? restoreDscp : data.squash.squash_ingress === '0'));
  const downloadsTinned = prioritise && sortDownloads;
  const mode = prioritise ? 'By traffic type' : 'Simple';
  const downloads = restoreDscp
    ? downloadsTinned
      ? 'Download priorities kept'
      : 'Priorities for Wi-Fi only'
    : downloadsTinned
      ? 'Provider’s download priorities'
      : 'Download priorities off';
  return (
    <MoreSettings
      title="Queue settings"
      summary={managed && downloadsTinned && restoreDscp ? 'Managed by traffic priorities' : mode + ' · ' + downloads}
    >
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
      <div className="@container">
        <div className="grid gap-4 pt-4 pb-1 @min-[40rem]:grid-cols-2 @min-[40rem]:gap-10">
          <form.Field name="prioritise">
            {(field) => (
              <FormField
                field={field}
                id="mode"
                layout="stacked"
                label="Mode"
                hint={
                  prioritise
                    ? downloadsTinned
                      ? restoreDscp
                        ? 'Use priority marks to put calls and games ahead of file transfers.'
                        : 'Uploads use device marks. Downloads use your provider’s marks until you turn on device priorities.'
                      : 'Use priority marks on uploads. Turn on download priorities to cover replies too.'
                    : 'Share the connection fairly without sorting traffic by priority.'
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
                    value={prioritise ? 'layer' : 'simple'}
                    onValueChange={(v) => {
                      field.handleChange(v === 'layer');
                    }}
                  >
                    <SelectTrigger {...control} onBlur={field.handleBlur}>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="simple">Simple</SelectItem>
                      <SelectItem value="layer">Prioritise by traffic type</SelectItem>
                    </SelectContent>
                  </Select>
                )}
              </FormField>
            )}
          </form.Field>
          <div className="-my-3.5">
            <form.Field name="restoreDscp">
              {(field) => (
                <FormField
                  field={field}
                  id="restoreDscp"
                  layout="toggle"
                  label="Keep devices’ priorities on downloads"
                  hint={
                    prioritise
                      ? 'Apply the priority a device requested to the replies it receives.'
                      : 'Wi-Fi can use the priority a device requested for replies. In Simple mode, Smart Queue treats all priorities equally.'
                  }
                  status={values.enabled ? undefined : 'Needs Smart Queue on.'}
                  why={
                    <>
                      A device can mark a call as urgent or a backup as low priority using DSCP. Replies may lose that mark. This
                      switch copies the outgoing mark back onto replies so Wi-Fi can use it.
                      {prioritise && ' In traffic type mode, CAKE can use it too.'}
                      {!restoreDscp && data.squash.squash_dscp === '0' && (
                        <span className="mt-1 block">
                          Downloads keep your provider’s marks now (set in LuCI). This needs CAKE to clear them, so they’re
                          cleared, and stay so if you turn it off again.
                        </span>
                      )}
                    </>
                  }
                >
                  {(control) => (
                    <Switch
                      {...control}
                      name={field.name}
                      checked={restoreDscp}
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
          </div>
        </div>
      </div>
    </MoreSettings>
  );
}
