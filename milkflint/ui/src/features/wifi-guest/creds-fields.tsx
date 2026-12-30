import { listFormat } from '@/i18n/intl';
import { T, tx } from '@/i18n';
// A network's Wi-Fi fields, shared by Guest Wi-Fi and Subnets & VLANs: its
// name, security and password, and the bands it's on. Each "Why?" names the
// UCI options the control writes.
import { Link } from '@tanstack/react-router';
import { CheckIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { explain } from '@/components/explain';
import { Field } from '@/components/field';
import { Input } from '@/components/ui/input';
import { pageLink } from '@/lib/router';
import { cn } from '@/lib/utils';
import { SecurityFields } from '../wifi/security-fields';
import { bandLabel, type Creds, generateKey, type Radio } from './model';

/** `option` of each access point, as the "Why?" lists them. */
const apOptions = (aps: readonly string[], option: string): string[] => aps.map((a) => `wireless.${a}.${option}`);

/** A network name, security and password: a network's own, or one band's. */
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
  return (
    <>
      <Field
        id={`${at}-ssid`}
        label={tx('wifi-guest', 'ssid.label')}
        error={ssidError}
        {...explain(tx('wifi-guest', 'ssid.hint'), apOptions(aps, 'ssid'))}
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
      <SecurityFields
        at={at}
        network={creds}
        aps={aps}
        error={keyError}
        generate={generateKey}
        onPassword={(key) => {
          set({ key });
        }}
        onSecurity={(v) => {
          // A cipher chosen in LuCI belongs to the mode it was chosen for.
          set({ encryption: v, cipher: v === saved.encryption ? saved.cipher : '' });
        }}
      />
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
    <Field id={id} label={tx('wifi-guest', 'bands.label')} error={error} {...explain(why, apOptions(aps, 'disabled'))}>
      <div className="flex flex-wrap gap-2" role="group" aria-label={tx('wifi-guest', 'bands.label')}>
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
          <T
            ns="wifi-guest"
            k="credsFields.offBands"
            values={{
              bands: listFormat().format(offBands.map((r) => bandLabel(r.band))),
              page: (
                <Link {...pageLink('wifi')} className="font-medium underline underline-offset-2">
                  {tx('menu', 'page.wifi.title')}
                </Link>
              ),
            }}
          />
        </p>
      )}
    </Field>
  );
}
