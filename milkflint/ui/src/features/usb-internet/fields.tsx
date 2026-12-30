// The settings of a connection over USB, in the Internet page's card and in
// Multi-WAN's sheet. The fields take values and a setter rather than a form,
// so either page's form can hold them.
import type { ReactElement } from 'react';
import { explain } from '@/components/explain';
import { type FieldOf, SelectField, SwitchField, TextField } from '@/components/form';
import { tx } from '@/i18n/core';
import { isModem, type UsbForm, usbErrors } from './model';

/** The values typed or chosen as text. */
type TextKey = 'apn' | 'apnUser' | 'apnPassword' | 'apnAuth' | 'pin';

/** How a page's form takes each value: by kind, as TanStack types a setter by its field. */
export interface UsbSetters {
  text: (key: TextKey, value: string) => void;
  ipType: (value: UsbForm['ipType']) => void;
  roaming: (value: boolean) => void;
}

export function UsbFields({
  values,
  formId,
  set,
  section,
  layout = 'row',
}: {
  values: UsbForm;
  formId: string;
  set: UsbSetters;
  /** the network section the values are saved in, for "Why?" */
  section: string;
  layout?: 'row' | 'stacked';
}): ReactElement | null {
  if (!isModem(values.usbKind)) return null;
  const errors = usbErrors(values);
  const field = <K extends keyof UsbForm>(key: K, change: (value: UsbForm[K]) => void): FieldOf<UsbForm[K]> => ({
    name: key,
    form: { formId },
    state: { value: values[key], meta: { errors: errors[key] === undefined ? [] : [errors[key]] } },
    handleChange: change,
    handleBlur: () => undefined,
  });
  const text = (key: TextKey): FieldOf<string> =>
    field(key, (value) => {
      set.text(key, value);
    });
  const option = (name: string): string => `network.${section}.${name}`;
  const toggle = layout === 'row' ? 'row' : 'toggle';
  return (
    <>
      <TextField
        field={text('apn')}
        layout={layout}
        id="apn"
        label={tx('usb-internet', 'apn.label')}
        {...explain(tx('usb-internet', 'apn.explain'), [option('apn')])}
        // a sheet's empty field isn't wrong yet
        showError={layout === 'row' || values.apn !== ''}
        autoComplete="off"
        autoCapitalize="none"
        spellCheck={false}
        trim
      />
      <TextField
        field={text('apnUser')}
        layout={layout}
        id="apnUser"
        label={tx('usb-internet', 'user.label')}
        {...explain(tx('usb-internet', 'user.explain'), [option('username'), option('password')])}
        autoComplete="off"
        trim
      />
      {values.apnUser !== '' && (
        <>
          <TextField
            field={text('apnPassword')}
            layout={layout}
            id="apnPassword"
            label={tx('usb-internet', 'password.label')}
            type="password"
            autoComplete="new-password"
          />
          <SelectField
            field={text('apnAuth')}
            layout={layout}
            id="apnAuth"
            label={tx('usb-internet', 'auth.label')}
            {...explain(tx('usb-internet', 'auth.explain'), [option('auth')])}
            options={[
              { value: 'pap', label: 'PAP' },
              { value: 'chap', label: 'CHAP' },
              // one LuCI set
              ...(['pap', 'chap'].includes(values.apnAuth) ? [] : [{ value: values.apnAuth, label: values.apnAuth }]),
            ]}
          />
        </>
      )}
      <TextField
        field={text('pin')}
        layout={layout}
        id="simPin"
        label={tx('usb-internet', 'pin.label')}
        {...explain(tx('usb-internet', 'pin.explain'), [])}
        type="password"
        inputMode="numeric"
        autoComplete="off"
        className="max-w-40 tabular"
        trim
      />
      <SelectField
        field={field('ipType', set.ipType)}
        layout={layout}
        id="ipType"
        label={tx('usb-internet', 'ip.label')}
        {...explain(tx('usb-internet', 'ip.explain'), [option('pdptype')])}
        options={[
          { value: 'ipv4v6', label: tx('usb-internet', 'ip.both') },
          { value: 'ipv4', label: 'IPv4' },
          { value: 'ipv6', label: 'IPv6' },
        ]}
      />
      <SwitchField
        field={field('roaming', set.roaming)}
        layout={toggle}
        id="roaming"
        label={tx('usb-internet', 'roaming.label')}
        {...explain(tx('usb-internet', 'roaming.explain'), [option('allow_roaming')])}
      />
    </>
  );
}
