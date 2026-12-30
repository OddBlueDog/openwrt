import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useState } from 'react';
import { SwitchField } from '@/components/form';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import type { SettingsFormApi } from '@/lib/form/use-settings-form';
import { formatBitrate } from '@/lib/format';
import type { PriorityStatus } from './api';
import type { PriorityForm } from './model';
import { trustProblem } from './priorities';
import { PriorityDevicePicker } from './priority-device-picker';
import { deviceFor, type PriorityDevice } from './priority-devices';

function summary(trust: boolean, count: number): string {
  if (count === 0) return trust ? tx('priorities', 'priorityTrust.trustAll') : tx('priorities', 'priorityTrust.ignoreAll');
  return (trust ? tx('priorities', 'priorityTrust.trustAllExcept') : tx('priorities', 'priorityTrust.trustOnly')) + String(count);
}

export function DeviceTrust({
  form,
  values,
  devices,
}: {
  form: SettingsFormApi<PriorityForm>;
  values: PriorityForm;
  devices: PriorityDevice[];
}): ReactElement {
  const [draft, edit] = useState<string[]>();
  const [input, setInput] = useState('');
  const { trustDevices, trustExceptions, watchPriority } = values;
  const problem = trustProblem(draft ?? trustExceptions);
  const title = trustDevices
    ? tx('priorities', 'priorityTrust.ignoreMarkingsFrom')
    : tx('priorities', 'priorityTrust.trustMarkingsFrom');
  const names = trustExceptions.map((address) => deviceFor(devices, address)?.name ?? address);
  return (
    <div className="divide-y">
      <p className="pb-4 font-medium">
        <T
          ns="priorities"
          k="priorityTrust.alerts"
          values={{
            value: summary(trustDevices, names.length),
            value2: watchPriority ? tx('priorities', 'priorityRuleReview.on') : tx('priorities', 'priorityRuleReview.off'),
          }}
        />
      </p>
      <form.Field name="trustDevices">
        {(field) => (
          <SwitchField
            field={field}
            layout="toggle"
            id="trust-devices"
            label={tx('priorities', 'priorityTrust.trustDeviceMarkingsByDefault')}
            hint={tx('priorities', 'priorityTrust.letDevicesOnTheMainLANRequest')}
            why={tx('priorities', 'priorityTrust.whyIgnoredMarksBecome')}
          />
        )}
      </form.Field>
      <div className="flex flex-wrap items-center justify-between gap-2 py-3 text-sm">
        <div className="min-w-0 flex-1 basis-48">
          <p className="font-medium">{title}</p>
          <p className="text-xs wrap-anywhere text-muted-foreground">
            {names.length === 0 ? tx('priorities', 'priorityTrust.noExceptions') : names.join(', ')}
          </p>
          {names.length > 0 && (
            <p className="mt-1 text-xs text-muted-foreground">
              {trustDevices
                ? tx('priorities', 'priorityTrust.switchingTheDefaultWillTrustOnlyThese')
                : tx('priorities', 'priorityTrust.switchingTheDefaultWillIgnoreOnlyThese')}
            </p>
          )}
        </div>
        <Button
          type="button"
          variant="outline"
          size="sm"
          onClick={() => {
            edit(trustExceptions);
            setInput('');
          }}
        >
          {tx('priorities', 'priorityTrust.chooseDevices')}
        </Button>
      </div>
      <form.Field name="watchPriority">
        {(field) => (
          <SwitchField
            field={field}
            layout="toggle"
            id="watch-priority"
            label={tx('priorities', 'priorityTrust.highPriorityAlerts')}
            hint={tx('priorities', 'priorityTrust.warnAfter12SecondsOfGamingOr')}
            why={tx('priorities', 'priorityTrust.whyTheRouterChecks')}
          />
        )}
      </form.Field>
      {draft !== undefined && (
        <Dialog
          open
          onOpenChange={(open) => {
            if (!open) edit(undefined);
          }}
        >
          <DialogContent className="max-h-[88dvh] grid-cols-[minmax(0,1fr)] overflow-y-auto p-4 text-sm sm:max-w-xl sm:p-6">
            <DialogHeader>
              <DialogTitle>
                <T ns="priorities" k="priorityTrust.selectedDevices" values={{ title }} />
              </DialogTitle>
              <DialogDescription>
                <T
                  ns="priorities"
                  k="priorityTrust.saveToApplyChanges"
                  values={{
                    value: trustDevices
                      ? tx('priorities', 'priorityTrust.otherMainLANDevicesCanRequestPriority')
                      : tx('priorities', 'priorityTrust.otherMainLANDevicesHaveTheirMarks'),
                  }}
                />
              </DialogDescription>
            </DialogHeader>
            <PriorityDevicePicker
              individual
              devices={devices}
              selected={draft}
              onSelect={edit}
              input={input}
              onInput={setInput}
            />
            {problem !== undefined && (
              <p role="alert" className="text-destructive">
                {problem}
              </p>
            )}
            <DialogFooter>
              <Button
                type="button"
                variant="outline"
                onClick={() => {
                  edit(undefined);
                }}
              >
                {tx('common', 'cancel')}
              </Button>
              <Button
                type="button"
                disabled={problem !== undefined || input.trim() !== ''}
                onClick={() => {
                  form.setFieldValue('trustExceptions', draft);
                  edit(undefined);
                }}
              >
                {tx('priorities', 'priorityTrust.useSelection')}
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      )}
    </div>
  );
}

export function PriorityAlerts({
  live,
  devices,
  stale,
}: {
  live: PriorityStatus | undefined;
  devices: PriorityDevice[];
  stale: boolean;
}): ReactElement | null {
  const watch = live?.watch;
  if (watch === undefined || watch === null) return null;
  if (watch.unavailable || stale)
    return (
      <Note tone="warning" icon={<TriangleAlertIcon />}>
        {tx('priorities', 'priorityTrust.highPriorityAlertsAreUnavailableTheRouter')}
      </Note>
    );
  if (!watch.full && watch.alerts.length === 0) return null;
  return (
    <Note tone="warning" icon={<TriangleAlertIcon />} title={tx('priorities', 'priorityTrust.highPriorityUsage')}>
      <ul aria-label={tx('priorities', 'priorityTrust.highPriorityAlerts')} className="grid max-h-28 gap-1 overflow-y-auto pr-2">
        {watch.alerts.map((a) => {
          const name = deviceFor(devices, a.device)?.name;
          return (
            <li key={a.device + a.priority} className="wrap-anywhere tabular">
              <T
                ns="priorities"
                k="priorityTrust.s"
                values={{
                  value: name === undefined ? a.device : name + ' (' + a.device + ')',
                  value2:
                    a.priority === 'voice' ? tx('priorities', 'priorityMatch.voice') : tx('priorities', 'priorityTrust.gaming'),
                  value3: formatBitrate(a.bps),
                  seconds: a.seconds,
                }}
              />
            </li>
          );
        })}
      </ul>
      {watch.alerts.length > 0 && (
        <p className="mt-1 text-xs">{tx('priorities', 'priorityTrust.checkMatchingRulesAndDeviceTrustTraffic')}</p>
      )}
      {watch.full && <p>{tx('priorities', 'priorityTrust.monitoringIsAtCapacitySomeDevicesMay')}</p>}
    </Note>
  );
}
