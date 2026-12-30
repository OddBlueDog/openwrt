import { tx } from '@/i18n/core';
// A subnet's sheet's way to the extra passwords: one row per Wi-Fi name,
// "Extra password on <name>", opening the same editor for this subnet's own.
import { type ReactElement, useState } from 'react';
import { explain } from '@/components/explain';
import { Field } from '@/components/field';
import { LoadError } from '@/components/page-states';
import { Button } from '@/components/ui/button';
import { useRead } from '@/lib/query/use-read';
import { passwordsOf } from './model';
import { PasswordsSheet } from './passwords-sheet';
import { passwordQueries } from './queries';

export function SubnetPasswords({ net, isNew }: { net: string; isNew: boolean }): ReactElement | null {
  const { data, error, refresh } = useRead(passwordQueries.settings());
  const [open, setOpen] = useState<string>();
  if (data === undefined) return error === undefined ? null : <LoadError error={error} retry={refresh} />;
  return (
    <>
      {data.names.map((name, i) => {
        const count = passwordsOf(data.wireless, name).filter((p) => p.net === net).length;
        const id = `ppsk-${net}-${String(i)}`;
        const label = tx('ppsk', 'subnet.row', { ssid: name.ssid });
        return (
          <Field
            key={name.ssid}
            id={id}
            trailing
            label={label}
            {...explain(
              tx('ppsk', 'subnet.hint'),
              name.ifaces.map((i) => `wireless.${i}.encryption`),
            )}
            {...(isNew ? { status: tx('ppsk', 'subnet.saveFirst') } : {})}
          >
            <Button
              id={id}
              variant="outline"
              size="sm"
              disabled={isNew}
              aria-label={label}
              onClick={() => {
                setOpen(name.ssid);
              }}
            >
              {count === 0 ? tx('ppsk', 'card.add') : tx('ppsk', 'subnet.edit', { count })}
            </Button>
          </Field>
        );
      })}
      {open !== undefined && (
        <PasswordsSheet
          ssid={open}
          net={net}
          onClose={() => {
            setOpen(undefined);
          }}
        />
      )}
    </>
  );
}
