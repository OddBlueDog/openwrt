import { tx } from '@/i18n/core';
// The line's speed, typed on the traffic map: what "full" is measured
// against. Each way on its own, in Mbit/s; one left empty follows Smart
// Queue's limit, so with Smart Queue on there's nothing to type. Kept on the
// router, the same for every device; it limits nothing.
import { InfoIcon } from 'lucide-react';
import { type ReactElement, useId, useMemo } from 'react';
import { EditorSheet } from '@/components/editor-sheet';
import { TextField } from '@/components/form';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { formErrors } from '@/lib/form/errors';
import { useSheetForm } from '@/lib/form/use-sheet-form';
import { formatBitrate } from '@/lib/format';
import { errorMessage } from '@/lib/utils';
import { useSaveLineSpeed } from '../queries';
import { lineForm, lineFormSchema, lineSpeedFrom, mbit } from './line-form';
import type { LineSpeed } from './model';

const WAYS = [
  {
    name: 'down',
    get label(): string {
      return tx('dashboard', 'lineSpeed.downloadMbitS');
    },
  },
  {
    name: 'up',
    get label(): string {
      return tx('dashboard', 'lineSpeed.uploadMbitS');
    },
  },
] as const;

export function LineSpeedSheet({
  typed,
  smartQueue,
  onClose,
}: {
  typed: LineSpeed;
  /** The limits Smart Queue runs at, bit/s, while it's on. */
  smartQueue: { down: number | undefined; up: number | undefined };
  onClose: () => void;
}): ReactElement {
  const id = useId();
  const saved = useMemo(() => lineForm(typed), [typed]);
  const { mutateAsync } = useSaveLineSpeed();
  const {
    settings,
    values: f,
    failed,
    submitting,
  } = useSheetForm({
    schema: lineFormSchema,
    saved,
    submit: async (values) => {
      try {
        await mutateAsync(lineSpeedFrom(values));
      } catch (e) {
        return errorMessage(e);
      }
      onClose();
      return undefined;
    },
  });
  const { form } = settings;
  const errors = formErrors(lineFormSchema, f);
  return (
    <EditorSheet
      title={tx('dashboard', 'lineSpeed.lineSpeed')}
      description={tx('dashboard', 'lineSpeed.howMuchYourInternetConnectionCanCarry')}
      onClose={onClose}
      status={failed !== undefined && <p className="text-xs font-medium text-destructive">{failed}</p>}
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            {tx('common', 'cancel')}
          </Button>
          <Button disabled={Object.keys(errors).length > 0 || !settings.dirty || submitting} onClick={settings.save}>
            {tx('common', 'save')}
          </Button>
        </>
      }
    >
      <form
        noValidate
        className="flex flex-col gap-5 px-6 py-5"
        onSubmit={(e) => {
          e.preventDefault();
          settings.save();
        }}
      >
        {WAYS.map(({ name, label }) => {
          const limit = smartQueue[name];
          return (
            <form.Field key={name} name={name}>
              {(field) => (
                <TextField
                  field={field}
                  id={`${id}-${name}`}
                  label={label}
                  layout="stacked"
                  trim
                  inputMode="decimal"
                  className="tabular"
                  placeholder={limit === undefined ? undefined : mbit(limit / 1000)}
                  hint={
                    limit === undefined
                      ? tx('dashboard', 'lineSpeed.whatYourProviderSellsYouOrWhat')
                      : tx('dashboard', 'lineSpeed.emptySmartQueuesLimit', { value: formatBitrate(limit) })
                  }
                />
              )}
            </form.Field>
          );
        })}
        {/* Enter saves from either box */}
        <button type="submit" hidden aria-hidden="true" tabIndex={-1} />
        <Note tone="info" icon={<InfoIcon />}>
          {tx('dashboard', 'lineSpeed.onlyTheTrafficMapUsesThisIt')}
        </Note>
      </form>
    </EditorSheet>
  );
}
