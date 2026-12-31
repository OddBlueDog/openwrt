import { tx } from '@/i18n/core';
// A device's own MAC address and MTU, and a port's speed, in a side sheet. An
// empty box is what the device has without one. The form and its changes are model.ts's; the
// sheet closes once the save went through and keeps the failure on screen
// when it didn't.
import { InfoIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useId, useMemo } from 'react';
import { EditorSheet } from '@/components/editor-sheet';
import { SelectField, TextField } from '@/components/form';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import type { Change, Section } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';
import { useSheetForm } from '@/lib/form/use-sheet-form';
import { fastest, speedText } from '../dashboard/ports';
import { deviceChanges, deviceForm, deviceFormSchema, type DeviceRow, losesLink, speedChoices } from './model';

/** Automatic is '' in the form, which a drop-down can't have as a choice. */
const AUTOMATIC = 'auto';

/** Automatic, then the speeds. */
function speedOptions(row: DeviceRow): { value: string; label: string }[] {
  const max = fastest(row.live?.['link-supported']);
  const label =
    max === undefined
      ? tx('interfaces', 'deviceSheet.automatic')
      : tx('interfaces', 'deviceSheet.automaticUpTo', { speed: speedText(max) });
  return [{ value: AUTOMATIC, label }, ...speedChoices(row)];
}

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
      description={tx('interfaces', 'deviceSheet.aMACAddressOrMTUOfIts', { kind: row.kind })}
      onClose={onClose}
      focusSheet
      status={failed !== undefined && <p className="text-xs font-medium text-destructive">{failed}</p>}
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            {tx('common', 'cancel')}
          </Button>
          <Button disabled={!valid || !settings.dirty || submitting || applying} onClick={settings.save}>
            {tx('common', 'save')}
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
              label={tx('interfaces', 'deviceSheet.mACAddress')}
              layout="stacked"
              trim
              className="font-mono"
              placeholder={ownMac ?? '02:1a:2b:3c:4d:5e'}
              hint={
                ownMac === undefined
                  ? tx('interfaces', 'deviceSheet.emptyItsOwn')
                  : tx('interfaces', 'deviceSheet.emptyItsOwn2', { ownMac })
              }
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
              hint={tx('interfaces', 'deviceSheet.theLargestPacketItSendsInBytes')}
            />
          )}
        </form.Field>
        {(row.speeds.length > 0 || row.speed !== undefined) && (
          <form.Field name="speed">
            {(field) => (
              <SelectField
                field={{
                  name: field.name,
                  form: field.form,
                  state: { meta: field.state.meta, value: field.state.value === '' ? AUTOMATIC : field.state.value },
                  handleBlur: field.handleBlur,
                  handleChange: (v) => {
                    field.handleChange(v === AUTOMATIC ? '' : v);
                  },
                }}
                id={`${id}-speed`}
                label={tx('interfaces', 'deviceSheet.portSpeed')}
                layout="stacked"
                options={speedOptions(row)}
                hint={tx('interfaces', 'deviceSheet.withASpeedPickedItOffersOnlyThat')}
              />
            )}
          </form.Field>
        )}
        {values.speed !== saved.speed && losesLink(row, values.speed) && (
          <Note tone="warning" icon={<TriangleAlertIcon />}>
            {tx('interfaces', 'deviceSheet.thePluggedInDeviceCantDoThat', { speed: speedText(Number(values.speed)) })}
          </Note>
        )}
        <Note tone="info" icon={<InfoIcon />}>
          {tx('interfaces', 'deviceSheet.savingRestartsWhatRunsOnItSo')}
          {row.internet && tx('interfaces', 'deviceSheet.withANewMACAddressYourProvider')}
        </Note>
      </div>
    </EditorSheet>
  );
}
