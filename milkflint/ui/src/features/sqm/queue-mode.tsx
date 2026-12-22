// Whether the queue sorts by mark, and whether replies get their mark back.
// Traffic priorities sets both while it's on (./managed.ts).
import { Link } from '@tanstack/react-router';
import type { ReactElement } from 'react';
import { FormField } from '@/components/form';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Switch } from '@/components/ui/switch';
import type { SettingsFormApi } from '@/lib/form/use-settings-form';
import { pageLink } from '@/lib/router';
import type { SqmData, SqmForm } from './model';

export function QueueMode({
  form,
  values,
  data,
}: {
  form: SettingsFormApi<SqmForm>;
  values: SqmForm;
  data: SqmData;
}): ReactElement {
  const managed = data.priorities.on;
  // The next save sets this queue up for them: show what it will be.
  const installing = managed && !data.priorities.attached;
  const prioritise = installing || values.prioritise;
  const restoreDscp = installing || values.restoreDscp;
  // Disabling restoration removes the ingress flag it installed. A manual
  // setting that used provider marks all along stays in effect.
  const editingMarks =
    values.restoreDscp !== data.form.restoreDscp || (values.restoreDscp && values.prioritise !== data.form.prioritise);
  const sortDownloads = installing || (editingMarks ? restoreDscp : data.squash.squash_ingress === '0');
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
    <div className="grid gap-5 py-3.5 text-sm">
      <div className="grid gap-1">
        <p className="font-medium">
          {managed && downloadsTinned && restoreDscp ? 'Set by Traffic priorities' : mode + ' · ' + downloads}
        </p>
        {managed && (
          <p className="text-muted-foreground">
            <Link {...pageLink('priorities')} className="font-medium link">
              Traffic priorities
            </Link>{' '}
            {downloadsTinned && restoreDscp
              ? 'needs the queue to sort by mark, and puts these back when you turn it off.'
              : 'is on, but these were changed since. Use its recommended settings there, or turn it off to choose here.'}
          </p>
        )}
      </div>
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
                    : 'Uploads use device marks. Downloads use your provider’s marks.'
                  : 'Use priority marks on uploads only.'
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
                disabled={managed}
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
      <div className="border-t">
        <form.Field name="restoreDscp">
          {(field) => (
            <FormField
              field={field}
              id="restoreDscp"
              layout="toggle"
              label="Keep devices’ priorities on downloads"
              hint={
                prioritise
                  ? 'Give replies the same priority as the outgoing traffic.'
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
                      Downloads keep your provider’s marks now (set in LuCI). This needs CAKE to clear them, so they’re cleared,
                      and stay so if you turn it off again.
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
                  disabled={!values.enabled || managed}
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
  );
}
