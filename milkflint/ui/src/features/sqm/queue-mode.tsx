import { tx } from '@/i18n/core';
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
  const mode = prioritise ? tx('sqm', 'queueMode.byTrafficType') : tx('sqm', 'queueMode.simple');
  const downloads = restoreDscp
    ? downloadsTinned
      ? tx('sqm', 'queueMode.downloadPrioritiesKept')
      : tx('sqm', 'queueMode.prioritiesForWiFiOnly')
    : downloadsTinned
      ? tx('sqm', 'queueMode.providersDownloadPriorities')
      : tx('sqm', 'queueMode.downloadPrioritiesOff');
  return (
    <div className="grid gap-5 py-3.5 text-sm">
      <div className="grid gap-1">
        <p className="font-medium">
          {managed && downloadsTinned && restoreDscp ? tx('sqm', 'queueMode.setByTrafficPriorities') : mode + ' · ' + downloads}
        </p>
        {managed && (
          <p className="text-muted-foreground">
            <Link {...pageLink('priorities')} className="font-medium link">
              {tx('sqm', 'page.trafficPriorities')}
            </Link>{' '}
            {downloadsTinned && restoreDscp
              ? tx('sqm', 'queueMode.needsTheQueueToSortByMark')
              : tx('sqm', 'queueMode.isOnButTheseWereChangedSince')}
          </p>
        )}
      </div>
      <form.Field name="prioritise">
        {(field) => (
          <FormField
            field={field}
            id="mode"
            layout="stacked"
            label={tx('sqm', 'mode.label')}
            hint={
              prioritise
                ? downloadsTinned
                  ? restoreDscp
                    ? tx('sqm', 'queueMode.usePriorityMarksToPutCallsAnd')
                    : tx('sqm', 'queueMode.uploadsUseDeviceMarksDownloadsUseYour')
                  : tx('sqm', 'queueMode.usePriorityMarksOnUploadsOnly')
                : tx('sqm', 'queueMode.shareTheConnectionFairlyWithoutSortingTraffic')
            }
            why={
              prioritise
                ? downloadsTinned
                  ? tx('sqm', 'queueMode.cAKEUsesDSCPMarksToGroupUploads')
                  : tx('sqm', 'queueMode.cAKEUsesDSCPMarksToGroupUploads2')
                : tx('sqm', 'queueMode.cAKESharesTheLineFairlyBetweenConnections')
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
                  <SelectItem value="simple">{tx('sqm', 'queueMode.simple')}</SelectItem>
                  <SelectItem value="layer">{tx('sqm', 'more.prioritise')}</SelectItem>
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
              label={tx('sqm', 'dscp.label')}
              hint={
                prioritise
                  ? tx('sqm', 'queueMode.giveRepliesTheSamePriorityAsThe')
                  : tx('sqm', 'queueMode.wiFiCanUseThePriorityA')
              }
              status={values.enabled ? undefined : tx('sqm', 'dscp.needsOn')}
              why={
                <>
                  {tx('sqm', 'queueMode.aDeviceCanMarkACallAs')}
                  {prioritise && tx('sqm', 'queueMode.inTrafficTypeModeCAKECanUse')}
                  {!restoreDscp && data.squash.squash_dscp === '0' && (
                    <span className="mt-1 block">{tx('sqm', 'dscp.providerMarks')}</span>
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
