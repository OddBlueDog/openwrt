import { tx } from '@/i18n/core';
// The UPS's panel, opened from Home's widget and from About: what it says
// now, what the router does at a power cut, and the numbers as the UPS sends
// them, folded away.
import { useSuspenseQuery } from '@tanstack/react-query';
import { TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useId, useMemo, useState } from 'react';
import { EditorSheet } from '@/components/editor-sheet';
import { NumberField, SwitchField } from '@/components/form';
import { type Disclosure, MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { useApply } from '@/hooks/use-apply';
import type { Section } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';
import { useSheetForm } from '@/lib/form/use-sheet-form';
import { useLive } from '@/lib/query/use-live';
import type { UpsStatus } from './api';
import { timeLeft, toChanges, toForm, upsFigures, upsFormSchema, upsState, upsWarnings } from './model';
import { upsQueries } from './queries';

export function UpsSheet({ status, onClose }: { status: UpsStatus; onClose: () => void }): ReactElement {
  const { data: sections } = useSuspenseQuery(upsQueries.settings());
  // as it opened: a refresh meanwhile doesn't change the form under the user's hands
  const [opened] = useState(sections);
  return <UpsEditor status={status} sections={opened} onClose={onClose} />;
}

function UpsEditor({ status, sections, onClose }: { status: UpsStatus; sections: Section[]; onClose: () => void }): ReactElement {
  const id = useId();
  const saved = useMemo(() => toForm(sections), [sections]);
  const { apply } = useApply();
  const { settings, values, failed, submitting } = useSheetForm({
    schema: upsFormSchema,
    saved,
    submit: async (form) => {
      const done = await apply(toChanges(sections, form));
      if (done.phase === 'failed') return done.message;
      onClose();
      return undefined;
    },
  });
  const { form } = settings;
  const errors = formErrors(upsFormSchema, values);
  return (
    <EditorSheet
      title={tx('ups', 'title')}
      description={status.name === '' ? tx('ups', 'state.lost') : status.name}
      onClose={onClose}
      focusSheet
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
      <UpsReadings status={status} />
      <form
        noValidate
        className="flex flex-col gap-5 border-t px-6 py-5"
        onSubmit={(e) => {
          e.preventDefault();
          settings.save();
        }}
      >
        <h3 className="text-sm font-semibold">{tx('ups', 'cut.title')}</h3>
        <form.Field name="flush">
          {(field) => (
            <SwitchField
              field={field}
              id={`${id}-flush`}
              layout="toggle"
              label={tx('ups', 'cut.flush')}
              hint={tx('ups', 'cut.flushHint')}
            />
          )}
        </form.Field>
        <form.Field name="unmount">
          {(field) => (
            <SwitchField
              field={field}
              id={`${id}-unmount`}
              layout="toggle"
              label={tx('ups', 'cut.unmount')}
              hint={tx('ups', 'cut.unmountHint')}
            />
          )}
        </form.Field>
        <form.Field name="percent">
          {(field) => (
            <NumberField
              field={field}
              id={`${id}-percent`}
              label={tx('ups', 'cut.percent')}
              hint={tx('ups', 'cut.lowHint')}
              layout="stacked"
              min={5}
              max={95}
              integer
            />
          )}
        </form.Field>
        <form.Field name="minutes">
          {(field) => (
            <NumberField
              field={field}
              id={`${id}-minutes`}
              label={tx('ups', 'cut.minutes')}
              layout="stacked"
              min={1}
              max={120}
              integer
            />
          )}
        </form.Field>
        <p className="text-sm text-muted-foreground">{tx('ups', 'cut.staysOn')}</p>
        <RawReadings status={status} />
        <button type="submit" hidden aria-hidden="true" tabIndex={-1} />
      </form>
    </EditorSheet>
  );
}

function UpsReadings({ status }: { status: UpsStatus }): ReactElement {
  const state = upsState(status);
  const left = timeLeft(status);
  const rows = [
    ...upsFigures(status),
    ...(status.serial === '' ? [] : [{ id: 'serial', label: tx('ups', 'figure.serial'), value: status.serial }]),
    ...(status.source === 'usb' ? [] : [{ id: 'source', label: tx('ups', 'figure.source'), value: status.source }]),
  ];
  return (
    <div className="flex flex-col gap-4 px-6 py-5">
      <p className="text-lg font-semibold">
        {state.label}
        {left !== undefined && <span className="font-normal text-muted-foreground"> · {left}</span>}
        {status.charging === true && status.power === 'mains' && (
          <span className="font-normal text-muted-foreground"> · {tx('ups', 'charging')}</span>
        )}
      </p>
      {upsWarnings(status).map((text) => (
        <Note key={text} tone="warning" icon={<TriangleAlertIcon />}>
          {text}
        </Note>
      ))}
      {rows.length > 0 && (
        <dl className="divide-y text-sm">
          {rows.map((r) => (
            <div key={r.id} className="flex items-baseline justify-between gap-6 py-2">
              <dt className="text-muted-foreground">{r.label}</dt>
              <dd className="min-w-0 text-right font-medium break-words tabular">{r.value}</dd>
            </div>
          ))}
        </dl>
      )}
    </div>
  );
}

/** Read only while it's unfolded. */
function RawReadings({ status }: { status: UpsStatus }): ReactElement | null {
  const disclosure: Disclosure = useState(false);
  if (status.source !== 'usb' || status.link !== 'connected') return null;
  return (
    <MoreSettings title={tx('ups', 'raw.title')} summary={undefined} disclosure={disclosure} layout="stacked">
      {disclosure[0] && <RawList />}
    </MoreSettings>
  );
}

function RawList(): ReactElement {
  const { data } = useLive(upsQueries.readings());
  return (
    <>
      <p className="text-sm text-muted-foreground">{tx('ups', 'raw.description')}</p>
      <ul className="flex flex-col gap-1 font-mono text-xs">
        {(data ?? []).map((r, i) => (
          <li key={i} className="flex justify-between gap-4">
            <span className="min-w-0 break-words text-muted-foreground">{r.usage}</span>
            <span className="tabular">{r.value}</span>
          </li>
        ))}
      </ul>
    </>
  );
}
