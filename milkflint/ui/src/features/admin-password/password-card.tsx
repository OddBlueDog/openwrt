import { tx } from '@/i18n/core';
// The admin (root) password: set, or changed, for these pages, LuCI and
// SSH's password logins. A fresh install has none.
import { LoaderCircleIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { CardHeading } from '@/components/card-heading';
import { TextField } from '@/components/form';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardFooter } from '@/components/ui/card';
import type { ApplyState } from '@/hooks/use-apply';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import type { AdminPassword } from '@/lib/session';
import { errorMessage } from '@/lib/utils';
import { EMPTY_PASSWORD, passwordFormSchema } from './model';
import { useSetPassword } from './queries';

export function PasswordCard({
  password,
  where,
  onResult,
}: {
  password: AdminPassword;
  /** Where it's asked for: "here, in LuCI and over SSH". */
  where: string;
  onResult: (s: ApplyState) => void;
}): ReactElement {
  const change = useSetPassword();
  const settings = useSettingsForm({
    schema: passwordFormSchema,
    saved: EMPTY_PASSWORD,
    onSave: async ({ pw }) => {
      onResult({ phase: 'applying' });
      try {
        await change.mutateAsync(pw);
        settings.discard();
        onResult({
          phase: 'done',
          nothingChanged: false,
          note: tx('admin-password', 'passwordCard.useItTheNextTimeYouSign', { where }),
        });
      } catch (err) {
        onResult({ phase: 'failed', message: errorMessage(err) });
      }
    },
  });
  const { form } = settings;
  const { pw, again } = useFormValues(form);
  const busy = change.isPending;
  const none = password === 'none';

  return (
    <Card>
      <CardHeading
        title={none ? tx('admin-password', 'password.title.set') : tx('admin-password', 'password.title.change')}
        description={tx('admin-password', 'passwordCard.theRootAccountsPasswordForSigningIn', { where })}
      />
      <form
        className="flex flex-col gap-4"
        onSubmit={(e) => {
          e.preventDefault();
          if (pw.length >= 8 && again === pw && !busy) settings.save();
        }}
      >
        <CardContent className="divide-y border-t">
          <form.Field
            name="pw"
            listeners={{
              onChange: () => {
                onResult({ phase: 'idle' });
              },
            }}
          >
            {(field) => (
              <TextField
                field={field}
                id="pw-new"
                label={tx('admin-password', 'password.new.label')}
                hint={tx('admin-password', 'password.new.hint')}
                showError={pw !== ''}
                type="password"
                autoComplete="new-password"
              />
            )}
          </form.Field>
          <form.Field name="again">
            {(field) => (
              <TextField
                field={field}
                id="pw-again"
                label={tx('admin-password', 'password.again.label')}
                showError={again !== ''}
                type="password"
                autoComplete="new-password"
              />
            )}
          </form.Field>
        </CardContent>
        <CardFooter className="justify-end">
          <Button type="submit" disabled={pw.length < 8 || again !== pw || busy}>
            {busy && <LoaderCircleIcon className="animate-spin" />}
            {none ? tx('admin-password', 'password.button.set') : tx('admin-password', 'password.button.change')}
          </Button>
        </CardFooter>
      </form>
    </Card>
  );
}
