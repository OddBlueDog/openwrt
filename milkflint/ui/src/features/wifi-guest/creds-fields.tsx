// A network's Wi-Fi fields, shared by Guest Wi-Fi and Subnets & VLANs: its
// name, password and security, and the bands it's on. Each "Why?" names the
// UCI options the control writes.
import { Link } from '@tanstack/react-router';
import { CheckIcon, EyeIcon, EyeOffIcon, RefreshCwIcon } from 'lucide-react';
import { type ReactElement, useState } from 'react';
import { explain } from '@/components/explain';
import { Field } from '@/components/field';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { pageLink } from '@/lib/router';
import { cn } from '@/lib/utils';
import { SECURITY_PLAIN } from '../wifi/model';
import { securityOptions } from '../wifi/security';
import { bandLabel, type Creds, generateKey, type Radio } from './model';

/** `option` of each access point, as the "Why?" lists them. */
const apOptions = (aps: readonly string[], option: string): string[] => aps.map((a) => `wireless.${a}.${option}`);

export function PasswordInput({
  id,
  value,
  invalid,
  onChange,
  onGenerate,
}: {
  id: string;
  value: string;
  invalid: boolean;
  onChange: (v: string) => void;
  onGenerate: () => void;
}): ReactElement {
  const [show, setShow] = useState(false);
  return (
    <div className="flex gap-2">
      <div className="relative flex-1">
        <Input
          id={id}
          type={show ? 'text' : 'password'}
          autoComplete="new-password"
          value={value}
          className="pr-10 font-mono"
          aria-invalid={invalid}
          aria-describedby={invalid ? `${id}-error` : undefined}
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
          aria-label={show ? 'Hide password' : 'Show password'}
          aria-pressed={show}
        >
          {show ? <EyeOffIcon className="size-4" /> : <EyeIcon className="size-4" />}
        </button>
      </div>
      <Button
        variant="outline"
        size="icon"
        aria-label="Make up a new password"
        title="Make up a new password"
        onClick={() => {
          onGenerate();
          setShow(true);
        }}
      >
        <RefreshCwIcon />
      </Button>
    </div>
  );
}

/** A network name, password and security: a network's own, or one band's. */
export function CredsFields({
  at,
  creds,
  saved,
  ssidError,
  keyError,
  aps,
  onChange,
}: {
  /** the fields' id prefix */
  at: string;
  creds: Creds;
  /** as on the router, for a cipher set in LuCI */
  saved: Creds;
  ssidError: string | undefined;
  keyError: string | undefined;
  /** the access points these are written to */
  aps: readonly string[];
  onChange: (c: Creds) => void;
}): ReactElement {
  const set = (patch: Partial<Creds>): void => {
    onChange({ ...creds, ...patch });
  };
  const security = securityOptions.find((o) => o.value === creds.encryption);
  return (
    <>
      <Field
        id={`${at}-ssid`}
        label="Wi-Fi name"
        error={ssidError}
        {...explain('The name devices see in their list of Wi-Fi networks. 1 to 32 characters.', apOptions(aps, 'ssid'))}
      >
        <Input
          id={`${at}-ssid`}
          value={creds.ssid}
          maxLength={32}
          aria-invalid={ssidError !== undefined}
          aria-describedby={ssidError === undefined ? undefined : `${at}-ssid-error`}
          onChange={(e) => {
            set({ ssid: e.target.value });
          }}
        />
      </Field>
      {creds.encryption !== 'none' && (
        <Field
          id={`${at}-key`}
          label="Password"
          error={keyError}
          {...explain(
            '8 to 63 characters. A new one locks out every device that has the old, until it joins again with the new.',
            apOptions(aps, 'key'),
          )}
        >
          <PasswordInput
            id={`${at}-key`}
            value={creds.key}
            invalid={keyError !== undefined}
            onChange={(key) => {
              set({ key });
            }}
            onGenerate={() => {
              set({ key: generateKey() });
            }}
          />
        </Field>
      )}
      <Field
        id={`${at}-security`}
        label="Security"
        {...explain(
          `${security?.hint ?? 'Set outside this page.'}${security === undefined ? '' : ` In OpenWrt’s terms: ${security.label} (${security.value}).`}`,
          apOptions(aps, 'encryption'),
        )}
      >
        <Select
          value={creds.encryption}
          onValueChange={(v) => {
            // a cipher chosen in LuCI belongs to the mode it was chosen for
            set({ encryption: v, cipher: v === saved.encryption ? saved.cipher : '' });
          }}
        >
          <SelectTrigger id={`${at}-security`}>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {securityOptions.map((o) => (
              <SelectItem key={o.value} value={o.value}>
                {SECURITY_PLAIN[o.value] ?? o.label}
              </SelectItem>
            ))}
            {security === undefined && <SelectItem value={creds.encryption}>{creds.encryption} (set elsewhere)</SelectItem>}
          </SelectContent>
        </Select>
      </Field>
    </>
  );
}

/** The bands a network broadcasts on, as toggles, saying which are off in Networks & radios. */
export function BandsField({
  id,
  radios,
  bands,
  error,
  why,
  aps,
  onChange,
}: {
  id: string;
  radios: readonly Radio[];
  bands: Record<string, boolean>;
  error: string | undefined;
  why: string;
  /** the access points a band's toggle writes */
  aps: readonly string[];
  onChange: (bands: Record<string, boolean>) => void;
}): ReactElement {
  const offBands = radios.filter((r) => bands[r.name] === true && !r.on);
  return (
    <Field id={id} label="Bands" error={error} {...explain(why, apOptions(aps, 'disabled'))}>
      <div className="flex flex-wrap gap-2" role="group" aria-label="Bands">
        {radios.map((r) => {
          const on = bands[r.name] === true;
          return (
            <button
              key={r.name}
              type="button"
              aria-pressed={on}
              onClick={() => {
                onChange({ ...bands, [r.name]: !on });
              }}
              className={cn(
                'flex h-9 cursor-pointer items-center gap-2 rounded-lg border px-3 text-sm transition-colors duration-fast',
                on
                  ? 'border-primary bg-primary-subtle font-medium text-primary-subtle-foreground'
                  : 'bg-card text-muted-foreground hover:bg-accent hover:text-foreground',
              )}
            >
              {on ? <CheckIcon className="size-4" aria-hidden /> : <span className="size-4" aria-hidden />}
              {bandLabel(r.band)}
            </button>
          );
        })}
      </div>
      {offBands.length > 0 && (
        <p className="text-xs text-warning">
          {offBands.map((r) => bandLabel(r.band)).join(' and ')} {offBands.length === 1 ? 'is' : 'are'} off in{' '}
          <Link {...pageLink('wifi')} className="font-medium underline underline-offset-2">
            Networks &amp; radios
          </Link>
          : this network starts there once {offBands.length === 1 ? 'it’s' : 'they’re'} on.
        </p>
      )}
    </Field>
  );
}
