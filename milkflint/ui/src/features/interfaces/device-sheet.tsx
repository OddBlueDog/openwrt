// A device's own MAC address and MTU, in a side sheet. An empty box is what
// the device has without one. The form and its changes are model.ts's; the
// sheet closes once the save went through and keeps the failure on screen
// when it didn't.
import { InfoIcon } from 'lucide-react';
import { type ReactElement, useId, useMemo } from 'react';
import { EditorSheet } from '@/components/editor-sheet';
import { TextField } from '@/components/form';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import type { Change, Section } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';
import { useSheetForm } from '@/lib/form/use-sheet-form';
import { deviceChanges, deviceForm, deviceFormSchema, type DeviceRow } from './model';

export function DeviceSheet({
  row,
  network,
  applying,
  onClose,
  onSubmit,
}: {
  row: DeviceRow;
  network: readonly Section[];
  applying: boolean;
  onClose: () => void;
  /** applies the changes; the failure's message when that didn't go through */
  onSubmit: (changes: Change[]) => Promise<string | undefined>;
}): ReactElement {
  const id = useId();
  const saved = useMemo(() => deviceForm(row), [row]);
  const { settings, values, failed, submitting } = useSheetForm({
    schema: deviceFormSchema,
    saved,
    submit: (v) => onSubmit(deviceChanges(row, v, network)),
  });
  const { form } = settings;
  const valid = Object.keys(formErrors(deviceFormSchema, values)).length === 0;
  // while one is set here, what netifd shows is that one, not the device's own
  const ownMac = row.macaddr === undefined ? row.live?.macaddr : undefined;
  const ownMtu = row.mtu === undefined ? row.live?.mtu : undefined;

  return (
    <EditorSheet
      title={row.name}
      description={`${row.kind}: a MAC address or MTU of its own, in place of the one it has.`}
      onClose={onClose}
      focusSheet
      status={failed !== undefined && <p className="text-xs font-medium text-destructive">{failed}</p>}
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button disabled={!valid || !settings.dirty || submitting || applying} onClick={settings.save}>
            Save
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-5 px-6 py-5">
        <form.Field name="macaddr">
          {(field) => (
            <TextField
              field={field}
              id={`${id}-mac`}
              label="MAC address"
              layout="stacked"
              trim
              className="font-mono"
              placeholder={ownMac ?? '02:1a:2b:3c:4d:5e'}
              hint={ownMac === undefined ? 'Empty: its own.' : `Empty: its own, ${ownMac}.`}
            />
          )}
        </form.Field>
        <form.Field name="mtu">
          {(field) => (
            <TextField
              field={field}
              id={`${id}-mtu`}
              label="MTU"
              layout="stacked"
              trim
              inputMode="numeric"
              className="tabular"
              placeholder={ownMtu === undefined ? '1500' : String(ownMtu)}
              hint="The largest packet it sends, in bytes. Empty: what it has without one, usually 1500."
            />
          )}
        </form.Field>
        <Note tone="info" icon={<InfoIcon />}>
          Saving restarts what runs on it, so its connections drop for a moment.
          {row.internet && ' With a new MAC address, your provider may give the router a new internet address.'}
        </Note>
      </div>
    </EditorSheet>
  );
}
