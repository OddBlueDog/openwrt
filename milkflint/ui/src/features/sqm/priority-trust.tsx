import { TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useState } from 'react';
import { SwitchField } from '@/components/form';
import { MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import type { SettingsFormApi } from '@/lib/form/use-settings-form';
import { formatBitrate } from '@/lib/format';
import type { PriorityStatus } from './api';
import type { SqmForm } from './model';
import { trustProblem } from './priorities';
import { PriorityDevicePicker } from './priority-device-picker';
import { deviceFor, type PriorityDevice } from './priority-devices';

function summary(trust: boolean, count: number): string {
  if (count === 0) return trust ? 'Trust all' : 'Ignore all';
  return (trust ? 'Trust all except ' : 'Trust only ') + String(count);
}

export function DeviceTrust({
  form,
  values,
  devices,
}: {
  form: SettingsFormApi<SqmForm>;
  values: SqmForm;
  devices: PriorityDevice[];
}): ReactElement {
  const [draft, edit] = useState<string[]>();
  const [input, setInput] = useState('');
  const { trustDevices, trustExceptions, watchPriority } = values;
  const problem = trustProblem(draft ?? trustExceptions);
  const title = trustDevices ? 'Ignore markings from' : 'Trust markings from';
  const names = trustExceptions.map((address) => deviceFor(devices, address)?.name ?? address);
  return (
    <MoreSettings
      title="Device trust and alerts"
      summary={summary(trustDevices, names.length) + (watchPriority ? ' · Alerts on' : ' · Alerts off')}
    >
      <form.Field name="trustDevices">
        {(field) => (
          <SwitchField
            field={field}
            layout="toggle"
            id="trust-devices"
            label="Trust device markings by default"
            hint="On the main LAN, explicit rules run first. Ignored markings become Normal before gaming presets and automatic detection. Guest policy stays separate."
            why="Trust lets a device request priority with DSCP. Automatic priorities still clear network control marks. Changing the default reverses what happens to the selected exceptions."
          />
        )}
      </form.Field>
      <div className="flex flex-wrap items-center justify-between gap-2 py-3 text-sm">
        <div className="min-w-0 flex-1 basis-48">
          <p className="font-medium">{title}</p>
          <p className="text-xs wrap-anywhere text-muted-foreground">{names.length === 0 ? 'No exceptions' : names.join(', ')}</p>
          {names.length > 0 && (
            <p className="mt-1 text-xs text-muted-foreground">
              {trustDevices ? 'All other main LAN devices are trusted.' : 'All other main LAN markings are ignored.'}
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
          Choose devices
        </Button>
      </div>
      <form.Field name="watchPriority">
        {(field) => (
          <SwitchField
            field={field}
            layout="toggle"
            id="watch-priority"
            label="High priority alerts"
            hint="Warn when a device sends at least 2 Mbit/s of Gaming or Voice traffic for 12 seconds. Alerts never slow or block traffic."
            why="Checks outgoing LAN bytes by MAC address every four seconds, including marks assigned by rules. A busy call can trigger an alert. Review the device and matching rules before changing trust."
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
              <DialogTitle>{title} selected devices</DialogTitle>
              <DialogDescription>
                {trustDevices
                  ? 'Other main LAN devices can request priority.'
                  : 'Other main LAN devices have their marks cleared.'}{' '}
                Save Smart Queue to apply changes.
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
                Cancel
              </Button>
              <Button
                type="button"
                disabled={problem !== undefined || input.trim() !== ''}
                onClick={() => {
                  form.setFieldValue('trustExceptions', draft);
                  edit(undefined);
                }}
              >
                Use selection
              </Button>
            </DialogFooter>
          </DialogContent>
        </Dialog>
      )}
    </MoreSettings>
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
        High priority alerts aren’t available now: the router couldn’t read its per-device counters. Priorities themselves still
        apply.
      </Note>
    );
  if (!watch.full && watch.alerts.length === 0) return null;
  return (
    <Note tone="warning" icon={<TriangleAlertIcon />} title="High priority usage">
      {watch.alerts.map((a) => {
        const name = deviceFor(devices, a.device)?.name;
        return (
          <p key={a.device + a.priority} className="wrap-anywhere tabular">
            {name === undefined ? a.device : name + ' (' + a.device + ')'} · {a.priority === 'voice' ? 'Voice' : 'Gaming'} ·{' '}
            {formatBitrate(a.bps)} · {a.seconds} s
          </p>
        );
      })}
      {watch.alerts.length > 0 && (
        <p className="mt-1 text-xs">Check matching rules and device trust. Traffic continues unchanged.</p>
      )}
      {watch.full && <p>Monitoring is at capacity. Some devices may be missing.</p>}
    </Note>
  );
}
