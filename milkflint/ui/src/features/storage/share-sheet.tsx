import { tx } from '@/i18n/core';
// A shared folder in a side sheet: its name (what computers see), the drive
// or folder it shares, who may open it (the sharing account's password, or
// anyone on the main network) and whether they can change files. A save
// applies at once, as every page's does; the sheet closes once it went
// through and keeps the failure on screen when it didn't.
import { Trash2Icon } from 'lucide-react';
import { type ReactElement, useId, useMemo } from 'react';
import { EditorSheet } from '@/components/editor-sheet';
import { FormField, SegmentedField, SwitchField, TextField } from '@/components/form';
import { Button } from '@/components/ui/button';
import type { Change, Section } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';
import { useSheetForm } from '@/lib/form/use-sheet-form';
import { FolderPicker } from './folder-picker';
import { type Drive, newShare, type Share, shareChanges, shareFormSchema } from './model';

const whoOptions = [
  {
    value: 'password',
    get label(): string {
      return tx('storage', 'page.password');
    },
  },
  {
    value: 'anyone',
    get label(): string {
      return tx('storage', 'page.anyoneOnMyNetwork');
    },
  },
] as const;

export function ShareSheet({
  share,
  shares,
  drives,
  account,
  samba4,
  applying,
  onClose,
  onSubmit,
  onDelete,
}: {
  /** undefined: a new one */
  share: Share | undefined;
  shares: readonly Share[];
  drives: readonly Drive[];
  account: string;
  samba4: readonly Section[];
  applying: boolean;
  onClose: () => void;
  onSubmit: (changes: Change[]) => Promise<string | undefined>;
  onDelete: () => void;
}): ReactElement {
  const id = useId();
  const others = useMemo(() => shares.filter((s) => s.section !== share?.section).map((s) => s.name), [shares, share]);
  const schema = useMemo(() => shareFormSchema(others), [others]);
  const saved = useMemo(() => share ?? newShare(drives, others), [share, drives, others]);
  const {
    settings,
    values: f,
    failed,
    submitting,
  } = useSheetForm({ schema, saved, submit: (v) => onSubmit(shareChanges(v, account, samba4)) });
  const { form } = settings;
  const errors = formErrors(schema, f);

  return (
    <EditorSheet
      title={share === undefined ? tx('storage', 'page.shareAFolder') : share.name}
      description={tx('storage', 'shareSheet.computersAndPhonesOnYourMainNetwork')}
      onClose={onClose}
      focusSheet={share !== undefined}
      status={
        <>
          {share !== undefined && (
            <Button
              variant="ghost"
              className="-ml-2 text-destructive hover:text-destructive"
              disabled={applying}
              onClick={onDelete}
            >
              <Trash2Icon /> {tx('storage', 'shareSheet.stopSharing')}
            </Button>
          )}
          {failed !== undefined && <p className="text-xs font-medium text-destructive">{failed}</p>}
        </>
      }
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            {tx('common', 'cancel')}
          </Button>
          <Button disabled={Object.keys(errors).length > 0 || !settings.dirty || submitting || applying} onClick={settings.save}>
            {share === undefined ? tx('storage', 'shareSheet.shareIt') : tx('common', 'save')}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-5 px-6 py-5">
        <form.Field name="name">
          {(field) => (
            <TextField
              field={field}
              id={`${id}-name`}
              label={tx('storage', 'page.name')}
              layout="stacked"
              showError={f.name !== ''}
              placeholder={tx('storage', 'shareSheet.photos')}
              hint={tx('storage', 'shareSheet.lettersDigitsAndSpacesEachSharedFolder')}
            />
          )}
        </form.Field>
        <form.Field name="path">
          {(field) => (
            <FormField
              field={field}
              id={`${id}-path`}
              label={tx('storage', 'page.folder')}
              layout="stacked"
              hint={tx('storage', 'shareSheet.aWholeDriveOrAFolderOn')}
            >
              {(control) => (
                <FolderPicker
                  id={control.id}
                  drives={drives}
                  value={field.state.value}
                  invalid={control['aria-invalid']}
                  onChange={(path) => {
                    field.handleChange(path);
                  }}
                />
              )}
            </FormField>
          )}
        </form.Field>
        <form.Field name="who">
          {(field) => (
            <SegmentedField
              field={field}
              id={`${id}-who`}
              label={tx('storage', 'shareSheet.whoCanOpenIt')}
              layout="stacked"
              options={whoOptions}
              hint={
                f.who === 'password'
                  ? tx('storage', 'shareSheet.theSharingAccountAndItsPassword', { account })
                  : tx('storage', 'shareSheet.everyDeviceOnYourMainNetworkWithout')
              }
            />
          )}
        </form.Field>
        <form.Field name="write">
          {(field) => (
            <SwitchField
              field={field}
              id={`${id}-write`}
              label={tx('storage', 'page.canChangeFiles')}
              layout="stacked"
              hint={tx('storage', 'shareSheet.offTheyCanOpenAndCopyFiles')}
            />
          )}
        </form.Field>
      </div>
    </EditorSheet>
  );
}
