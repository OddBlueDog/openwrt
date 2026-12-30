import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// Keep the same order and guidance on each band and in the guest and subnet editors.
import { EyeIcon, EyeOffIcon, LockKeyholeOpenIcon, RefreshCwIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useState } from 'react';
import { explain } from '@/components/explain';
import { Field } from '@/components/field';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { SECURITY_PLAIN } from './model';
import { securityOptions } from './security';

interface PasswordProps {
  id: string;
  value: string;
  invalid: boolean;
  onChange: (value: string) => void;
  generate: (() => string) | undefined;
}

/** A password with show and, where one can be made up, Generate. */
export function PasswordInput({ id, value, invalid, onChange, generate }: PasswordProps): ReactElement {
  const [show, setShow] = useState(false);
  return (
    <div className="flex gap-2">
      <div className="relative min-w-0 flex-1">
        <Input
          id={id}
          type={show ? 'text' : 'password'}
          autoComplete="new-password"
          value={value}
          className="pr-10 font-mono"
          aria-invalid={invalid}
          aria-describedby={invalid ? id + '-error' : undefined}
          onChange={(e) => {
            onChange(e.target.value);
          }}
        />
        <button
          type="button"
          onClick={() => {
            setShow((v) => !v);
          }}
          className="absolute inset-y-0 right-0 flex w-10 cursor-pointer items-center justify-center rounded-r-lg text-muted-foreground hover:text-foreground"
          aria-label={show ? tx('wifi', 'password.hide') : tx('wifi', 'password.show')}
          aria-pressed={show}
        >
          {show ? <EyeOffIcon className="size-4" /> : <EyeIcon className="size-4" />}
        </button>
      </div>
      {generate !== undefined && (
        <Button
          type="button"
          variant="outline"
          size="icon"
          aria-label={tx('wifi', 'securityFields.makeUpANewPassword')}
          title={tx('wifi', 'securityFields.makeUpANewPassword')}
          onClick={() => {
            onChange(generate());
            setShow(true);
          }}
        >
          <RefreshCwIcon />
        </Button>
      )}
    </div>
  );
}

export function SecurityFields({
  at,
  aps,
  network,
  error,
  securityError,
  onSecurity,
  onPassword,
  generate,
}: {
  at: string;
  aps: readonly string[];
  network: { encryption: string; cipher: string; key: string };
  error: string | undefined;
  /** why the security chosen can't be saved */
  securityError?: string | undefined;
  onSecurity: (value: string) => void;
  onPassword: (value: string) => void;
  generate?: () => string;
}): ReactElement {
  const { encryption, cipher, key } = network;
  const open = encryption === 'none';
  const security = securityOptions.find((o) => o.value === encryption);
  const securityId = at + '-security';
  const warningId = securityId + '-warning';
  const passwordId = at + '-key';
  const options = (option: string): string[] => aps.map((a) => 'wireless.' + a + '.' + option);
  const securityHint =
    security === undefined
      ? tx('wifi', 'setOutside')
      : security.hint + tx('wifi', 'securityFields.openWrtCallsThis') + security.label + ' (' + security.value + ').';
  return (
    <>
      <Field
        id={securityId}
        label={tx('wifi', 'security.label')}
        error={securityError}
        {...(open ? {} : explain(securityHint, options('encryption')))}
      >
        <Select value={encryption} onValueChange={onSecurity}>
          <SelectTrigger
            id={securityId}
            aria-describedby={open ? warningId : undefined}
            className={open ? 'border-warning' : undefined}
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {securityOptions.map((o) => (
              <SelectItem key={o.value} value={o.value}>
                {SECURITY_PLAIN[o.value] ?? o.label}
              </SelectItem>
            ))}
            {security === undefined && (
              <SelectItem value={encryption}>
                <T ns="wifi" k="securityFields.setElsewhere" values={{ encryption, value: cipher === '' ? '' : '+' + cipher }} />
              </SelectItem>
            )}
          </SelectContent>
        </Select>
        {open && (
          <div
            id={warningId}
            role="status"
            className="flex items-start gap-2 rounded-lg bg-warning-subtle px-3 py-2 text-xs leading-5 text-warning"
          >
            <TriangleAlertIcon aria-hidden className="mt-0.5 size-4 shrink-0" />
            <p>
              <strong className="font-semibold">{tx('wifi', 'securityFields.anyoneNearbyCanJoin')}</strong>{' '}
              {tx('wifi', 'securityFields.chooseWPA2WPA3OrWPA3ThenSet')}
            </p>
          </div>
        )}
      </Field>
      <Field
        id={passwordId}
        label={tx('wifi', 'key.label')}
        error={open ? undefined : error}
        {...(open ? {} : explain(tx('wifi', 'securityFields.8To63CharactersDevicesAlreadyJoined'), options('key')))}
      >
        {open ? (
          <div className="relative">
            <LockKeyholeOpenIcon
              aria-hidden
              className="pointer-events-none absolute top-1/2 left-3 size-4 -translate-y-1/2 text-warning"
            />
            <Input
              id={passwordId}
              type="text"
              disabled
              autoComplete="off"
              value=""
              placeholder={tx('wifi', 'securityFields.noPasswordOnOpenWiFi')}
              className="pl-9 text-xs"
              aria-describedby={warningId}
            />
          </div>
        ) : (
          <PasswordInput id={passwordId} value={key} invalid={error !== undefined} onChange={onPassword} generate={generate} />
        )}
      </Field>
    </>
  );
}
