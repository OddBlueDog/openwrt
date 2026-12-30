import { tx } from '@/i18n/core';
// A Wi-Fi name's extra passwords, each with the subnet it leads to: opened
// from Networks & radios (all of them) or from a subnet (its own). Saving
// applies at once, like any editor.
import { PlusIcon, Trash2Icon, TriangleAlertIcon } from 'lucide-react';
import { useQuery } from '@tanstack/react-query';
import { type ReactElement, useMemo } from 'react';
import { EditorSheet } from '@/components/editor-sheet';
import { Field } from '@/components/field';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { useApply } from '@/hooks/use-apply';
import { formErrors } from '@/lib/form/errors';
import { useSheetForm } from '@/lib/form/use-sheet-form';
import { SaveNote } from '../vlans/sheet-parts';
import { JoinButton } from '../wifi-guest/join-button';
import { generateKey } from '../wifi-guest/model';
import { PasswordInput } from '../wifi/security-fields';
import {
  type ExtraPassword,
  passwordChanges,
  passwordsOf,
  passwordsSchema,
  passwordWarnings,
  type PpskData,
  type WifiName,
} from './model';
import { passwordQueries } from './queries';

/** Nothing until the router has answered, or when the name has gone meanwhile. */
export function PasswordsSheet({
  ssid,
  net,
  onClose,
}: {
  ssid: string;
  /** only this subnet's passwords, when opened from it */
  net?: string;
  onClose: () => void;
}): ReactElement | null {
  const { data } = useQuery(passwordQueries.settings());
  const name = data?.names.find((n) => n.ssid === ssid);
  if (data === undefined || name === undefined) return null;
  return <Sheet data={data} name={name} net={net} onClose={onClose} />;
}

function Sheet({
  data,
  name,
  net,
  onClose,
}: {
  data: PpskData;
  name: WifiName;
  net: string | undefined;
  onClose: () => void;
}): ReactElement {
  const { apply } = useApply();
  const saved = useMemo(() => ({ passwords: passwordsOf(data.wireless, name) }), [data, name]);
  const schema = useMemo(() => passwordsSchema(data, name), [data, name]);
  const sheet = useSheetForm({
    schema,
    saved,
    submit: async ({ passwords }) => {
      const end = await apply(passwordChanges(data.wireless, name, passwords));
      if (end.phase === 'failed') return end.message;
      onClose();
      return undefined;
    },
  });
  const { passwords } = sheet.values;
  // a code for one that isn't saved (or whose target subnet moved) would be refused or land on the old subnet
  const works = (p: ExtraPassword): boolean =>
    saved.passwords.some((s) => s.section === p.section && s.key === p.key && s.net === p.net);
  const set = (next: ExtraPassword[]): void => {
    sheet.settings.form.setFieldValue('passwords', next);
  };
  const errors = formErrors(schema, sheet.values);
  const firstError = Object.values(errors)[0];
  const changes = passwordChanges(data.wireless, name, passwords);
  const label = (id: string): string => data.subnets.find((s) => s.id === id)?.label ?? id;
  const target = net ?? data.subnets[0]?.id;

  return (
    <EditorSheet
      title={net === undefined ? tx('ppsk', 'title') : tx('ppsk', 'subnet.row', { ssid: name.ssid })}
      description={
        net === undefined
          ? tx('ppsk', 'description', { ssid: name.ssid })
          : tx('ppsk', 'descriptionSubnet', { ssid: name.ssid, subnet: label(net) })
      }
      onClose={onClose}
      status={
        (sheet.failed ?? firstError) !== undefined && (
          <p className={sheet.failed === undefined ? 'text-xs text-muted-foreground' : 'text-xs font-medium text-destructive'}>
            {sheet.failed ?? firstError}
          </p>
        )
      }
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            {tx('common', 'cancel')}
          </Button>
          <Button disabled={firstError !== undefined || sheet.submitting || changes.length === 0} onClick={sheet.settings.save}>
            {tx('common', 'saveApply')}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-4 px-6 py-4">
        {data.wed && (
          <Note tone="warning" icon={<TriangleAlertIcon />}>
            {tx('ppsk', 'wed')}
          </Note>
        )}
        {passwords.map((p, i) => {
          if (net !== undefined && p.net !== net) return null;
          const id = `ppsk-${String(i)}`;
          const error = errors[`passwords[${String(i)}].key`];
          const netError = errors[`passwords[${String(i)}].net`];
          const edit = (patch: Partial<ExtraPassword>): void => {
            set(passwords.map((o, j) => (j === i ? { ...o, ...patch } : o)));
          };
          return (
            <div
              key={p.section === '' ? id : p.section}
              role="group"
              aria-label={tx('ppsk', 'row', { n: i + 1, subnet: label(p.net) })}
              className="rounded-lg border px-4"
            >
              <Field id={id} label={tx('ppsk', 'password')} error={error}>
                <PasswordInput
                  id={id}
                  value={p.key}
                  invalid={error !== undefined}
                  onChange={(key) => {
                    edit({ key });
                  }}
                  generate={generateKey}
                />
              </Field>
              {net === undefined && (
                <Field id={`${id}-net`} label={tx('ppsk', 'subnetLabel')} error={netError}>
                  <Select
                    value={p.net}
                    onValueChange={(v) => {
                      edit({ net: v });
                    }}
                  >
                    <SelectTrigger id={`${id}-net`}>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      {data.subnets.map((s) => (
                        <SelectItem key={s.id} value={s.id}>
                          {s.label}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </Field>
              )}
              <div className="flex items-center justify-between gap-2 border-t py-3">
                {works(p) ? (
                  <JoinButton
                    label={`${name.ssid} · ${label(p.net)}`}
                    codes={[
                      { key: id, ssid: name.ssid, band: undefined, encryption: 'psk2', password: p.key, hidden: name.hidden },
                    ]}
                  />
                ) : (
                  <span />
                )}
                <Button
                  variant="ghost"
                  className="text-destructive hover:text-destructive"
                  onClick={() => {
                    set(passwords.filter((_, j) => j !== i));
                  }}
                >
                  <Trash2Icon /> {tx('ppsk', 'remove')}
                </Button>
              </div>
            </div>
          );
        })}
        {target !== undefined && !data.wed && (
          <Button
            variant="outline"
            className="self-start"
            onClick={() => {
              set([...passwords, { section: '', net: target, key: generateKey() }]);
            }}
          >
            <PlusIcon /> {tx('ppsk', 'add')}
          </Button>
        )}
        <ul className="flex list-disc flex-col gap-1 pl-4 text-sm text-muted-foreground">
          <li>{tx('ppsk', 'note.together')}</li>
          <li>{tx('ppsk', 'note.move')}</li>
          <li>{tx('ppsk', 'note.wpa2')}</li>
        </ul>
        <SaveNote warnings={passwordWarnings(data.wireless, name, passwords)} />
      </div>
    </EditorSheet>
  );
}
