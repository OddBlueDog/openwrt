// Every VLANs sheet's form: the whole page's settings (VLANs and networks),
// starting from the router's with the sheet's own start (a network added, a
// guest network given its VLAN), checked as a whole, so a VLAN ID or address
// can't clash with one the sheet doesn't show. Saving writes what differs
// from the router, in one apply.
import { useMemo } from 'react';
import type { Change } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';
import { useSheetForm } from '@/lib/form/use-sheet-form';
import { saveChanges, toForm, type VlanData, type VlanForm, vlanFormSchema } from './model';
import { pageHost } from '@/lib/router-url';
import { type RiskEnv, saveRisks } from './risks';

export interface VlanSheet {
  values: VlanForm;
  /** what the router has */
  saved: VlanForm;
  set: (next: VlanForm) => void;
  /** every field's error, by TanStack Form's name (`nets[0].ipaddr`, `vlans[2].vid`) */
  errors: Partial<Record<string, string>>;
  /** the first error, for the footer: it may be on a field this sheet doesn't show */
  firstError: string | undefined;
  changes: Change[];
  /** what saving does to devices, and what it could leave without an address, the router or DNS */
  warnings: string[];
  /** how saving could lose this page: Save asks first */
  lockouts: string[];
  failed: string | undefined;
  submitting: boolean;
  save: () => void;
}

export function useVlanSheet(
  data: VlanData,
  start: (saved: VlanForm) => VlanForm,
  submit: (changes: Change[]) => Promise<string | undefined>,
  env: Omit<RiskEnv, 'here'> = {},
): VlanSheet {
  const saved = useMemo(() => toForm(data), [data]);
  // the sheet's start is fixed when it opens: a refresh under it keeps the edits
  // eslint-disable-next-line react-hooks/exhaustive-deps -- start runs once, on the router's settings as the sheet opened
  const first = useMemo(() => start(saved), []);
  const schema = useMemo(() => vlanFormSchema(data), [data]);
  const sheet = useSheetForm({
    schema,
    saved: first,
    submit: (values) => submit(saveChanges(values, saved, data)),
  });
  const { values } = sheet;
  const errors = formErrors(schema, values);
  const { form } = sheet.settings;
  return {
    values,
    saved,
    set: (next) => {
      form.setFieldValue('vlans', next.vlans);
      form.setFieldValue('nets', next.nets);
    },
    errors,
    firstError: Object.values(errors)[0],
    changes: saveChanges(values, saved, data),
    ...saveRisks(values, saved, data, { ...env, here: pageHost() }),
    failed: sheet.failed,
    submitting: sheet.submitting,
    save: sheet.settings.save,
  };
}
