// Side sheet to add or edit one Dynamic DNS hostname (/etc/config/ddns).
// Each curated provider asks only for its own credentials in plain words,
// mapping down to standard OpenWrt ddns-scripts options.
import { useQuery } from '@tanstack/react-query';
import { EyeIcon, EyeOffIcon, RefreshCwIcon, ScrollTextIcon, Trash2Icon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useId, useMemo, useState } from 'react';
import { EditorSheet } from '@/components/editor-sheet';
import { explain } from '@/components/explain';
import { FormField, SegmentedField, SelectField, SwitchField, TextField } from '@/components/form';
import { MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { ChoiceCards, type ChoiceOption } from '@/components/page-kit';
import { SearchSelect } from '@/components/search-select';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import type { Change, Section } from '@/lib/api/uci';
import { formatDuration } from '@/lib/format';
import { formErrors } from '@/lib/form/errors';
import { useSheetForm } from '@/lib/form/use-sheet-form';
import {
  type DdnsEntry,
  type DdnsForm,
  ddnsFormSchema,
  type DdnsProvider,
  type DdnsStatus,
  emptyForm,
  entryState,
  formOf,
  moreSettingsSummary,
  PROVIDERS,
  resolvedHostname,
  toSaveChanges,
} from './model';
import { ddnsQueries, useUpdateDdns } from './queries';

function SecretInput({
  id,
  name,
  value,
  placeholder,
  invalid,
  describedBy,
  onChange,
  onBlur,
}: {
  id: string;
  name: string;
  value: string;
  placeholder: string;
  invalid: boolean;
  describedBy?: string | undefined;
  onChange: (value: string) => void;
  onBlur: () => void;
}): ReactElement {
  const [shown, setShown] = useState(false);
  return (
    <div className="relative">
      <Input
        id={id}
        name={name}
        type={shown ? 'text' : 'password'}
        autoComplete="off"
        spellCheck={false}
        className="pr-10 font-mono"
        value={value}
        placeholder={placeholder}
        aria-invalid={invalid || undefined}
        aria-describedby={describedBy}
        onChange={(e) => {
          onChange(e.target.value);
        }}
        onBlur={onBlur}
      />
      <button
        type="button"
        aria-label={shown ? 'Hide secret' : 'Show secret'}
        onClick={() => {
          setShown((s) => !s);
        }}
        className="absolute top-1/2 right-1.5 inline-flex size-7 -translate-y-1/2 cursor-pointer items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
      >
        {shown ? <EyeOffIcon className="size-4" /> : <EyeIcon className="size-4" />}
      </button>
    </div>
  );
}

function missingFields(f: DdnsForm): string[] {
  const out: string[] = [];
  if (f.provider === 'desec') {
    if (f.hostname.trim() === '') out.push('hostname');
    if (f.password.trim() === '') out.push('token');
  } else if (f.provider === 'duckdns') {
    if (f.duckSubdomain.trim() === '') out.push('subdomain');
    if (f.password.trim() === '') out.push('token');
  } else if (f.provider === 'dynu') {
    if (f.hostname.trim() === '') out.push('hostname');
    if (f.username.trim() === '') out.push('username');
    if (f.password.trim() === '') out.push('password');
  } else if (f.provider === 'cloudflare') {
    if (f.cfZone.trim() === '') out.push('domain');
    if (f.password.trim() === '') out.push('API token');
  } else {
    if (f.hostname.trim() === '') out.push('hostname');
    if (f.customMode === 'url' && f.updateUrl.trim() === '') out.push('update URL');
    if (f.customMode === 'service' && f.serviceName.trim() === '') out.push('provider');
  }
  return out;
}

const providerChoices: readonly ChoiceOption<DdnsProvider>[] = PROVIDERS.map((p) => ({
  value: p.id,
  label: p.label,
  hint: p.hint,
}));

export function DdnsSheet({
  entry,
  initialProvider = 'desec',
  sections,
  availableServices,
  status,
  onClose,
  onSubmit,
  onDelete,
}: {
  entry: DdnsEntry | undefined;
  initialProvider?: DdnsProvider | undefined;
  sections: readonly Section[];
  availableServices: readonly string[];
  status: DdnsStatus | undefined;
  onClose: () => void;
  /** Applies the UCI changes and syncs ddns; returns an error message on failure. */
  onSubmit: (changes: Change[]) => Promise<string | undefined>;
  /** Opens delete confirmation for an existing entry. */
  onDelete?: (() => void) | undefined;
}): ReactElement {
  const id = useId();
  const saved = useMemo(() => (entry === undefined ? emptyForm(initialProvider) : formOf(entry)), [entry, initialProvider]);
  const {
    settings,
    values: f,
    failed,
    submitting,
  } = useSheetForm({
    schema: ddnsFormSchema,
    saved,
    submit: (values) => onSubmit(toSaveChanges(values, entry, sections)),
  });
  const { form } = settings;
  const [showLog, setShowLog] = useState(false);
  const updateNow = useUpdateDdns();
  const logQuery = useQuery({
    ...ddnsQueries.log(entry?.section ?? ''),
    enabled: entry !== undefined && showLog,
  });

  const errors = formErrors(ddnsFormSchema, f);
  const valid = Object.keys(errors).length === 0;
  const missing = missingFields(f);
  const changes = toSaveChanges(f, entry, sections);
  const filled = (value: string): boolean => value.trim() !== '';
  const previewHost = resolvedHostname(f);
  const moreError = errors['checkMinutes'] !== undefined || errors['forceHours'] !== undefined;
  const live = entry === undefined ? undefined : entryState(entry, status);
  const cloudflareMissing =
    f.provider === 'cloudflare' && availableServices.length > 0 && !availableServices.includes('cloudflare.com-v4');

  const serviceOptions = useMemo(() => {
    const set = new Set(availableServices);
    if (f.serviceName.trim() !== '') set.add(f.serviceName.trim());
    return [...set].sort().map((s) => ({ value: s, label: s }));
  }, [availableServices, f.serviceName]);

  return (
    <EditorSheet
      title={entry === undefined ? 'Add hostname' : entry.hostname !== '' ? entry.hostname : entry.section}
      description={
        entry === undefined
          ? 'Pick a provider and enter the hostname and credentials.'
          : `Section ${entry.section} in /etc/config/ddns.`
      }
      onClose={onClose}
      status={
        <>
          {entry !== undefined && onDelete !== undefined && (
            <Button variant="ghost" className="-ml-2 text-destructive hover:text-destructive" onClick={onDelete}>
              <Trash2Icon /> Delete
            </Button>
          )}
          {failed !== undefined && <p className="text-xs font-medium text-destructive">{failed}</p>}
          {failed === undefined && !valid && (
            <p className="text-xs text-muted-foreground">
              {missing.length > 0
                ? `Still needed: ${new Intl.ListFormat('en-GB').format(missing)}.`
                : 'Fix what’s marked to save.'}
            </p>
          )}
        </>
      }
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button disabled={!valid || submitting || (entry !== undefined && changes.length === 0)} onClick={settings.save}>
            {entry === undefined ? 'Add hostname' : 'Save'}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-5 px-6 py-5">
        {entry !== undefined && live !== undefined && (
          <div className="flex flex-col gap-2.5 rounded-lg border bg-muted/40 px-3.5 py-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="flex flex-wrap items-center gap-2">
                <Badge
                  variant={
                    live.tone === 'ok'
                      ? 'success'
                      : live.tone === 'error'
                        ? 'destructive'
                        : live.tone === 'stopped'
                          ? 'warning'
                          : live.tone === 'waiting'
                            ? 'outline'
                            : 'secondary'
                  }
                >
                  {live.label}
                </Badge>
                {live.ip !== undefined && <span className="font-mono text-xs text-foreground">{live.ip}</span>}
                {live.ageSeconds !== undefined && (
                  <span className="text-xs text-muted-foreground tabular">
                    {live.ageSeconds < 60 ? 'just now' : `${formatDuration(live.ageSeconds)} ago`}
                  </span>
                )}
              </div>
              <div className="flex items-center gap-1.5">
                {entry.enabled && (
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    disabled={updateNow.isPending}
                    onClick={() => {
                      updateNow.mutate(entry.section);
                    }}
                  >
                    <RefreshCwIcon className={updateNow.isPending ? 'animate-spin' : undefined} />
                    Update now
                  </Button>
                )}
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  aria-expanded={showLog}
                  onClick={() => {
                    setShowLog((v) => !v);
                  }}
                >
                  <ScrollTextIcon /> Log
                </Button>
              </div>
            </div>
            {live.error !== undefined && <p className="font-mono text-xs break-words text-destructive">{live.error}</p>}
            {updateNow.error !== null && <p className="text-xs text-destructive">{updateNow.error.message}</p>}
            {showLog && (
              <div className="mt-1 max-h-48 overflow-auto rounded-md border bg-card p-2.5 font-mono text-xs text-muted-foreground">
                {logQuery.isLoading ? (
                  'Loading log…'
                ) : logQuery.error !== null ? (
                  `Could not read log: ${logQuery.error.message}`
                ) : (logQuery.data?.length ?? 0) === 0 ? (
                  'No log entries yet.'
                ) : (
                  <pre className="break-all whitespace-pre-wrap">{logQuery.data?.join('\n')}</pre>
                )}
              </div>
            )}
          </div>
        )}

        {entry === undefined ? (
          <div className="grid gap-2">
            <span className="text-sm font-medium">Provider</span>
            <ChoiceCards
              label="Provider"
              value={f.provider}
              options={providerChoices}
              columns={2}
              onChange={(next) => {
                form.setFieldValue('provider', next);
              }}
            />
          </div>
        ) : (
          <form.Field name="provider">
            {(field) => (
              <SelectField
                field={field}
                id={`${id}-provider`}
                label="Provider"
                layout="stacked"
                options={PROVIDERS.map((p) => ({ value: p.id, label: p.label }))}
              />
            )}
          </form.Field>
        )}

        {cloudflareMissing && (
          <Note tone="warning" icon={<TriangleAlertIcon />}>
            Cloudflare needs the <span className="font-mono">ddns-scripts-cloudflare</span> package installed on the router.
          </Note>
        )}

        {f.provider === 'desec' && (
          <>
            <form.Field name="hostname">
              {(field) => (
                <TextField
                  field={field}
                  id={`${id}-desec-host`}
                  label="Hostname"
                  layout="stacked"
                  showError={filled(f.hostname)}
                  className="font-mono"
                  placeholder="home.dedyn.io"
                  trim
                  {...explain('Your dedyn.io hostname or custom domain on deSEC.', [
                    'ddns.<section>.lookup_host',
                    'ddns.<section>.domain',
                    'ddns.<section>.username',
                  ])}
                />
              )}
            </form.Field>
            <form.Field name="password">
              {(field) => (
                <FormField
                  field={field}
                  id={`${id}-desec-token`}
                  label="Token"
                  layout="stacked"
                  showError={filled(f.password)}
                  {...explain('Create a token under Token Management in deSEC.', ['ddns.<section>.password'])}
                >
                  {(control) => (
                    <SecretInput
                      id={control.id}
                      name={field.name}
                      value={field.state.value}
                      placeholder="Paste your deSEC token"
                      invalid={control['aria-invalid'] === true}
                      describedBy={control['aria-describedby']}
                      onChange={(v) => {
                        field.handleChange(v);
                      }}
                      onBlur={field.handleBlur}
                    />
                  )}
                </FormField>
              )}
            </form.Field>
          </>
        )}

        {f.provider === 'duckdns' && (
          <>
            <div className="grid gap-1.5">
              <form.Field name="duckSubdomain">
                {(field) => (
                  <TextField
                    field={field}
                    id={`${id}-duck-sub`}
                    label="Subdomain"
                    layout="stacked"
                    showError={filled(f.duckSubdomain)}
                    className="font-mono"
                    placeholder="myhome"
                    trim
                    {...explain('The name before .duckdns.org (pasting the full name works too).', [
                      'ddns.<section>.domain',
                      'ddns.<section>.lookup_host',
                    ])}
                  />
                )}
              </form.Field>
              {previewHost !== '' && <p className="font-mono text-xs text-muted-foreground">Updates {previewHost}</p>}
            </div>
            <form.Field name="password">
              {(field) => (
                <FormField
                  field={field}
                  id={`${id}-duck-token`}
                  label="Token"
                  layout="stacked"
                  showError={filled(f.password)}
                  {...explain('Shown at the top of duckdns.org after you sign in.', ['ddns.<section>.password'])}
                >
                  {(control) => (
                    <SecretInput
                      id={control.id}
                      name={field.name}
                      value={field.state.value}
                      placeholder="Paste your DuckDNS token"
                      invalid={control['aria-invalid'] === true}
                      describedBy={control['aria-describedby']}
                      onChange={(v) => {
                        field.handleChange(v);
                      }}
                      onBlur={field.handleBlur}
                    />
                  )}
                </FormField>
              )}
            </form.Field>
          </>
        )}

        {f.provider === 'dynu' && (
          <>
            <form.Field name="hostname">
              {(field) => (
                <TextField
                  field={field}
                  id={`${id}-dynu-host`}
                  label="Hostname"
                  layout="stacked"
                  showError={filled(f.hostname)}
                  className="font-mono"
                  placeholder="home.freeddns.org"
                  trim
                  {...explain('Your Dynu subdomain or custom domain.', ['ddns.<section>.lookup_host', 'ddns.<section>.domain'])}
                />
              )}
            </form.Field>
            <form.Field name="username">
              {(field) => (
                <TextField
                  field={field}
                  id={`${id}-dynu-user`}
                  label="Username"
                  layout="stacked"
                  showError={filled(f.username)}
                  placeholder="Dynu username"
                  trim
                  {...explain('Your Dynu account username.', ['ddns.<section>.username'])}
                />
              )}
            </form.Field>
            <form.Field name="password">
              {(field) => (
                <FormField
                  field={field}
                  id={`${id}-dynu-pass`}
                  label="Password"
                  layout="stacked"
                  showError={filled(f.password)}
                  {...explain('Your Dynu account password or IP update password.', ['ddns.<section>.password'])}
                >
                  {(control) => (
                    <SecretInput
                      id={control.id}
                      name={field.name}
                      value={field.state.value}
                      placeholder="Dynu password"
                      invalid={control['aria-invalid'] === true}
                      describedBy={control['aria-describedby']}
                      onChange={(v) => {
                        field.handleChange(v);
                      }}
                      onBlur={field.handleBlur}
                    />
                  )}
                </FormField>
              )}
            </form.Field>
          </>
        )}

        {f.provider === 'cloudflare' && (
          <>
            <div className="grid gap-1.5">
              <div className="grid gap-x-4 gap-y-5 sm:grid-cols-2">
                <form.Field name="cfZone">
                  {(field) => (
                    <TextField
                      field={field}
                      id={`${id}-cf-zone`}
                      label="Domain (zone)"
                      layout="stacked"
                      showError={filled(f.cfZone)}
                      className="font-mono"
                      placeholder="example.com"
                      trim
                      {...explain('The root domain managed in Cloudflare.', ['ddns.<section>.domain'])}
                    />
                  )}
                </form.Field>
                <form.Field name="cfSubdomain">
                  {(field) => (
                    <TextField
                      field={field}
                      id={`${id}-cf-sub`}
                      label="Subdomain"
                      layout="stacked"
                      showError={filled(f.cfSubdomain)}
                      className="font-mono"
                      placeholder="home (empty for root)"
                      trim
                      {...explain(
                        'Leave empty to update the root domain itself. Create the A or AAAA record in Cloudflare first.',
                        ['ddns.<section>.domain', 'ddns.<section>.lookup_host'],
                      )}
                    />
                  )}
                </form.Field>
              </div>
              {previewHost !== '' && <p className="font-mono text-xs text-muted-foreground">Updates {previewHost}</p>}
            </div>
            <form.Field name="password">
              {(field) => (
                <FormField
                  field={field}
                  id={`${id}-cf-token`}
                  label={f.cfAuthEmail !== '' ? 'Global API key' : 'API token'}
                  layout="stacked"
                  showError={filled(f.password)}
                  {...explain('An API token with Zone DNS Edit permission for this domain.', [
                    'ddns.<section>.username',
                    'ddns.<section>.password',
                  ])}
                >
                  {(control) => (
                    <SecretInput
                      id={control.id}
                      name={field.name}
                      value={field.state.value}
                      placeholder="Paste your Cloudflare API token"
                      invalid={control['aria-invalid'] === true}
                      describedBy={control['aria-describedby']}
                      onChange={(v) => {
                        field.handleChange(v);
                      }}
                      onBlur={field.handleBlur}
                    />
                  )}
                </FormField>
              )}
            </form.Field>
          </>
        )}

        {f.provider === 'custom' && (
          <>
            <form.Field name="customMode">
              {(field) => (
                <SegmentedField
                  field={field}
                  id={`${id}-custom-mode`}
                  label="Setup method"
                  layout="stacked"
                  options={[
                    { value: 'url', label: 'Custom URL' },
                    { value: 'service', label: 'OpenWrt provider' },
                  ]}
                />
              )}
            </form.Field>
            {f.customMode === 'service' ? (
              <form.Field name="serviceName">
                {(field) => (
                  <FormField
                    field={field}
                    id={`${id}-svc-name`}
                    label="OpenWrt provider"
                    layout="stacked"
                    showError={filled(f.serviceName)}
                    {...explain('Any provider installed in /usr/share/ddns/default.', ['ddns.<section>.service_name'])}
                  >
                    {(control) =>
                      serviceOptions.length > 0 ? (
                        <SearchSelect
                          id={control.id}
                          options={serviceOptions}
                          value={field.state.value}
                          placeholder="Search installed providers"
                          onChange={(v) => {
                            field.handleChange(v);
                          }}
                        />
                      ) : (
                        <Input
                          {...control}
                          className="font-mono"
                          value={field.state.value}
                          placeholder="dynv6.com"
                          onChange={(e) => {
                            field.handleChange(e.target.value.trim());
                          }}
                          onBlur={field.handleBlur}
                        />
                      )
                    }
                  </FormField>
                )}
              </form.Field>
            ) : (
              <form.Field name="updateUrl">
                {(field) => (
                  <TextField
                    field={field}
                    id={`${id}-custom-url`}
                    label="Update URL"
                    layout="stacked"
                    showError={filled(f.updateUrl)}
                    className="font-mono"
                    placeholder="https://example.com/update?host=[DOMAIN]&ip=[IP]"
                    trim
                    {...explain('Placeholders: [DOMAIN], [IP], [USERNAME] and [PASSWORD].', ['ddns.<section>.update_url'])}
                  />
                )}
              </form.Field>
            )}
            <form.Field name="hostname">
              {(field) => (
                <TextField
                  field={field}
                  id={`${id}-custom-host`}
                  label="Hostname"
                  layout="stacked"
                  showError={filled(f.hostname)}
                  className="font-mono"
                  placeholder="home.example.com"
                  trim
                  {...explain('Checked in DNS to see when an update is needed.', [
                    'ddns.<section>.lookup_host',
                    'ddns.<section>.domain',
                  ])}
                />
              )}
            </form.Field>
            <div className="grid gap-x-4 gap-y-5 sm:grid-cols-2">
              <form.Field name="username">
                {(field) => (
                  <TextField
                    field={field}
                    id={`${id}-custom-user`}
                    label="Username"
                    layout="stacked"
                    placeholder="Optional"
                    trim
                    {...explain('Leave empty if your provider only uses a token.', ['ddns.<section>.username'])}
                  />
                )}
              </form.Field>
              <form.Field name="password">
                {(field) => (
                  <FormField
                    field={field}
                    id={`${id}-custom-pass`}
                    label="Password or token"
                    layout="stacked"
                    {...explain('Leave empty if the token is already in the URL.', ['ddns.<section>.password'])}
                  >
                    {(control) => (
                      <SecretInput
                        id={control.id}
                        name={field.name}
                        value={field.state.value}
                        placeholder="Optional"
                        invalid={control['aria-invalid'] === true}
                        describedBy={control['aria-describedby']}
                        onChange={(v) => {
                          field.handleChange(v);
                        }}
                        onBlur={field.handleBlur}
                      />
                    )}
                  </FormField>
                )}
              </form.Field>
            </div>
          </>
        )}

        <div className="border-t pt-1">
          <form.Field name="enabled">
            {(field) => (
              <SwitchField
                field={field}
                id={`${id}-enabled`}
                label="Enabled"
                hint="Turn off to keep these settings without running updates."
                why={
                  <>
                    Writes <span className="font-mono">enabled</span>. When every hostname is off, the DDNS service stops and
                    stays off at boot.
                  </>
                }
              />
            )}
          </form.Field>
        </div>

        <MoreSettings summary={moreSettingsSummary(f)} forceOpen={moreError} layout="stacked">
          <form.Field name="ipVersion">
            {(field) => (
              <SegmentedField
                field={field}
                id={`${id}-ipv`}
                label="IP version"
                layout="stacked"
                options={[
                  { value: 'ipv4', label: 'IPv4' },
                  { value: 'ipv6', label: 'IPv6' },
                ]}
                {...explain('To update both IPv4 and IPv6, add a second hostname entry.', [
                  'ddns.<section>.use_ipv6',
                  'ddns.<section>.interface',
                ])}
              />
            )}
          </form.Field>
          <form.Field name="ipSource">
            {(field) => (
              <SegmentedField
                field={field}
                id={`${id}-ip-src`}
                label="Find address from"
                layout="stacked"
                options={[
                  { value: 'network', label: 'Internet port' },
                  { value: 'web', label: 'Ask the internet' },
                ]}
                {...explain('Use Ask the internet if this router sits behind another router.', [
                  'ddns.<section>.ip_source',
                  'ddns.<section>.ip_network',
                ])}
              />
            )}
          </form.Field>
          <div className="grid gap-x-4 gap-y-5 sm:grid-cols-2">
            <form.Field name="checkMinutes">
              {(field) => (
                <TextField
                  field={field}
                  id={`${id}-check`}
                  label="Check every (min)"
                  layout="stacked"
                  inputMode="numeric"
                  className="tabular"
                  trim
                  {...explain('How often to check if your address changed.', [
                    'ddns.<section>.check_interval',
                    'ddns.<section>.check_unit',
                  ])}
                />
              )}
            </form.Field>
            <form.Field name="forceHours">
              {(field) => (
                <TextField
                  field={field}
                  id={`${id}-force`}
                  label="Force update (hours)"
                  layout="stacked"
                  inputMode="numeric"
                  className="tabular"
                  trim
                  {...explain('Refreshes periodically even when unchanged (1–720 hours).', [
                    'ddns.<section>.force_interval',
                    'ddns.<section>.force_unit',
                  ])}
                />
              )}
            </form.Field>
          </div>
          {f.provider === 'custom' && f.customMode === 'url' && (
            <form.Field name="useHttps">
              {(field) => (
                <SwitchField
                  field={field}
                  id={`${id}-https`}
                  label="Use HTTPS"
                  layout="stacked"
                  hint="Encrypts the update request."
                  why={
                    <>
                      Writes <span className="font-mono">use_https</span>. Turn off only for a plain HTTP endpoint.
                    </>
                  }
                />
              )}
            </form.Field>
          )}
        </MoreSettings>
      </div>
    </EditorSheet>
  );
}
