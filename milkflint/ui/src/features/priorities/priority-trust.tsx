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
  if (count === 0) return trust ? 'Trust all' : 'Ignore all';
  return (trust ? 'Trust all except ' : 'Trust only ') + String(count);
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
  const title = trustDevices ? 'Ignore markings from' : 'Trust markings from';
  const names = trustExceptions.map((address) => deviceFor(devices, address)?.name ?? address);
  return (
    <div className="divide-y">
      <p className="pb-4 font-medium">
        {summary(trustDevices, names.length)} · Alerts {watchPriority ? 'on' : 'off'}
      </p>
      <form.Field name="trustDevices">
        {(field) => (
          <SwitchField
            field={field}
            layout="toggle"
            id="trust-devices"
            label="Trust device markings by default"
            hint="Let devices on the main LAN request priority after explicit rules run."
            why="Ignored marks become Normal before gaming presets and automatic detection. Automatic priorities clear network control marks. Guest policy stays separate."
          />
        )}
      </form.Field>
      <div className="flex flex-wrap items-center justify-between gap-2 py-3 text-sm">
        <div className="min-w-0 flex-1 basis-48">
          <p className="font-medium">{title}</p>
          <p className="text-xs wrap-anywhere text-muted-foreground">{names.length === 0 ? 'No exceptions' : names.join(', ')}</p>
          {names.length > 0 && (
            <p className="mt-1 text-xs text-muted-foreground">
              {trustDevices
                ? 'Switching the default will trust only these devices.'
                : 'Switching the default will ignore only these devices.'}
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
            hint="Warn after 12 seconds of Gaming or Voice traffic at 2 Mbit/s or more."
            why="The router checks each device every four seconds, including marks set by rules. A busy call can trigger an alert. Alerts never slow or block traffic."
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
                Save to apply changes.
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
        High priority alerts are unavailable. The router couldn’t read device counters. Priorities still apply.
      </Note>
    );
  if (!watch.full && watch.alerts.length === 0) return null;
  return (
    <Note tone="warning" icon={<TriangleAlertIcon />} title="High priority usage">
      <ul aria-label="High priority alerts" className="grid max-h-28 gap-1 overflow-y-auto pr-2">
        {watch.alerts.map((a) => {
          const name = deviceFor(devices, a.device)?.name;
          return (
            <li key={a.device + a.priority} className="wrap-anywhere tabular">
              {name === undefined ? a.device : name + ' (' + a.device + ')'} · {a.priority === 'voice' ? 'Voice' : 'Gaming'} ·{' '}
              {formatBitrate(a.bps)} · {a.seconds} s
            </li>
          );
        })}
      </ul>
      {watch.alerts.length > 0 && (
        <p className="mt-1 text-xs">Check matching rules and device trust. Traffic continues unchanged.</p>
      )}
      {watch.full && <p>Monitoring is at capacity. Some devices may be missing.</p>}
    </Note>
  );
}
