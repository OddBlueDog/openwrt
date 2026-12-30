import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { formatLocale } from '@/i18n/intl';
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
import { label } from '../multi-wan/model';
import {
  type Connections,
  type DdnsEntry,
  type DdnsForm,
  ddnsFormSchema,
  type DdnsProvider,
  type DdnsStatus,
  emptyForm,
  entryState,
  followsLinks,
  formOf,
  isMissingInterface,
  linkOptions,
  moreSettingsSummary,
  PROVIDERS,
  resolvedHostname,
  toSaveChanges,
} from './model';
import { ddnsQueries, useUpdateDdns } from './queries';

const ddnsSyntax = {
  cloudflarePackage: 'ddns-scripts-cloudflare',
  dedyn: 'home.dedyn.io',
  subdomain: 'myhome',
  freeddns: 'home.freeddns.org',
  domain: 'example.com',
  provider: 'dynv6.com',
  customUrl: 'https://example.com/update?host=[DOMAIN]&ip=[IP]',
  hostname: 'home.example.com',
  enabledOption: 'enabled',
  httpsOption: 'use_https',
} as const;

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
        aria-label={shown ? tx('ddns', 'ddnsSheet.hideSecret') : tx('ddns', 'ddnsSheet.showSecret')}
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
  const need = (field: 'hostname' | 'token' | 'subdomain' | 'username' | 'password' | 'domain' | 'provider'): void => {
    out.push(tx('ddns', 'ddnsSheet.neededField', { field }));
  };
  if (f.provider === 'desec') {
    if (f.hostname.trim() === '') need('hostname');
    if (f.password.trim() === '') need('token');
  } else if (f.provider === 'duckdns') {
    if (f.duckSubdomain.trim() === '') need('subdomain');
    if (f.password.trim() === '') need('token');
  } else if (f.provider === 'dynu') {
    if (f.hostname.trim() === '') need('hostname');
    if (f.username.trim() === '') need('username');
    if (f.password.trim() === '') need('password');
  } else if (f.provider === 'cloudflare') {
    if (f.cfZone.trim() === '') need('domain');
    if (f.password.trim() === '') out.push(tx('ddns', 'ddnsSheet.aPIToken'));
  } else {
    if (f.hostname.trim() === '') need('hostname');
    if (f.customMode === 'url' && f.updateUrl.trim() === '') out.push(tx('ddns', 'ddnsSheet.updateURL'));
    if (f.customMode === 'service' && f.serviceName.trim() === '') need('provider');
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
  connections,
  knownInterfaces,
  availableServices,
  status,
  onClose,
  onSubmit,
  onDelete,
}: {
  entry: DdnsEntry | undefined;
  initialProvider?: DdnsProvider | undefined;
  sections: readonly Section[];
  connections: Connections;
  knownInterfaces?: readonly string[] | undefined;
  availableServices: readonly string[];
  status: DdnsStatus | undefined;
  onClose: () => void;
  /** Applies the UCI changes and syncs ddns; returns an error message on failure. */
  onSubmit: (changes: Change[]) => Promise<string | undefined>;
  /** Opens delete confirmation for an existing entry. */
  onDelete?: (() => void) | undefined;
}): ReactElement {
  const id = useId();
  const saved = useMemo(
    () => (entry === undefined ? emptyForm(initialProvider, connections) : formOf(entry, connections)),
    [entry, initialProvider, connections],
  );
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
  const missingIface = isMissingInterface(f, knownInterfaces);
  const moreError = errors['checkMinutes'] !== undefined || errors['forceHours'] !== undefined || missingIface;
  const links = linkOptions(f.ipVersion, entry, connections);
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
      title={entry === undefined ? tx('ddns', 'ddnsSheet.addHostname') : entry.hostname !== '' ? entry.hostname : entry.section}
      description={
        entry === undefined
          ? tx('ddns', 'ddnsSheet.pickAProviderAndEnterTheHostname')
          : tx('ddns', 'ddnsSheet.sectionInEtcConfigDdns', { section: entry.section })
      }
      onClose={onClose}
      status={
        <>
          {entry !== undefined && onDelete !== undefined && (
            <Button variant="ghost" className="-ml-2 text-destructive hover:text-destructive" onClick={onDelete}>
              <Trash2Icon /> {tx('ddns', 'ddnsSheet.delete')}
            </Button>
          )}
          {failed !== undefined && <p className="text-xs font-medium text-destructive">{failed}</p>}
          {failed === undefined && !valid && (
            <p className="text-xs text-muted-foreground">
              {missing.length > 0
                ? tx('ddns', 'ddnsSheet.stillNeeded', { value: new Intl.ListFormat(formatLocale()).format(missing) })
                : tx('ddns', 'ddnsSheet.fixWhatsMarkedToSave')}
            </p>
          )}
        </>
      }
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            {tx('common', 'cancel')}
          </Button>
          <Button disabled={!valid || submitting || (entry !== undefined && changes.length === 0)} onClick={settings.save}>
            {entry === undefined ? tx('ddns', 'ddnsSheet.addHostname') : tx('common', 'save')}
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
                    {live.ageSeconds < 60
                      ? tx('ddns', 'ddnsSheet.justNow')
                      : tx('ddns', 'ddnsSheet.ago', { value: formatDuration(live.ageSeconds) })}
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
                    {tx('ddns', 'ddnsSheet.updateNow')}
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
                  <ScrollTextIcon /> {tx('ddns', 'ddnsSheet.log')}
                </Button>
              </div>
            </div>
            {live.error !== undefined && <p className="font-mono text-xs break-words text-destructive">{live.error}</p>}
            {updateNow.error !== null && <p className="text-xs text-destructive">{updateNow.error.message}</p>}
            {showLog && (
              <div className="mt-1 max-h-48 overflow-auto rounded-md border bg-card p-2.5 font-mono text-xs text-muted-foreground">
                {logQuery.isLoading ? (
                  tx('ddns', 'ddnsSheet.loadingLog')
                ) : logQuery.error !== null ? (
                  tx('ddns', 'ddnsSheet.couldNotReadLog', { message: logQuery.error.message })
                ) : (logQuery.data?.length ?? 0) === 0 ? (
                  tx('ddns', 'ddnsSheet.noLogEntriesYet')
                ) : (
                  <pre className="break-all whitespace-pre-wrap">{logQuery.data?.join('\n')}</pre>
                )}
              </div>
            )}
          </div>
        )}

        {entry === undefined ? (
          <div className="grid gap-2">
            <span className="text-sm font-medium">{tx('ddns', 'ddnsSheet.provider')}</span>
            <ChoiceCards
              label={tx('ddns', 'ddnsSheet.provider')}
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
                label={tx('ddns', 'ddnsSheet.provider')}
                layout="stacked"
                options={PROVIDERS.map((p) => ({ value: p.id, label: p.label }))}
              />
            )}
          </form.Field>
        )}

        {cloudflareMissing && (
          <Note tone="warning" icon={<TriangleAlertIcon />}>
            {tx('ddns', 'ddnsSheet.cloudflareNeedsThe')} <span className="font-mono">{ddnsSyntax.cloudflarePackage}</span>{' '}
            {tx('ddns', 'ddnsSheet.packageInstalledOnTheRouter')}
          </Note>
        )}

        {f.provider === 'desec' && (
          <>
            <form.Field name="hostname">
              {(field) => (
                <TextField
                  field={field}
                  id={`${id}-desec-host`}
                  label={tx('ddns', 'ddnsSheet.hostname')}
                  layout="stacked"
                  showError={filled(f.hostname)}
                  className="font-mono"
                  placeholder={ddnsSyntax.dedyn}
                  trim
                  {...explain(tx('ddns', 'ddnsSheet.yourDedynIoHostnameOrCustomDomain'), [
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
                  label={tx('ddns', 'ddnsSheet.token')}
                  layout="stacked"
                  showError={filled(f.password)}
                  {...explain(tx('ddns', 'ddnsSheet.createATokenUnderTokenManagementIn'), ['ddns.<section>.password'])}
                >
                  {(control) => (
                    <SecretInput
                      id={control.id}
                      name={field.name}
                      value={field.state.value}
                      placeholder={tx('ddns', 'ddnsSheet.pasteYourDeSECToken')}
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
                    label={tx('ddns', 'ddnsSheet.subdomain')}
                    layout="stacked"
                    showError={filled(f.duckSubdomain)}
                    className="font-mono"
                    placeholder={ddnsSyntax.subdomain}
                    trim
                    {...explain(tx('ddns', 'ddnsSheet.theNameBeforeDuckdnsOrgPastingThe'), [
                      'ddns.<section>.domain',
                      'ddns.<section>.lookup_host',
                    ])}
                  />
                )}
              </form.Field>
              {previewHost !== '' && (
                <p className="font-mono text-xs text-muted-foreground">
                  <T ns="ddns" k="ddnsSheet.updates" values={{ previewHost }} />
                </p>
              )}
            </div>
            <form.Field name="password">
              {(field) => (
                <FormField
                  field={field}
                  id={`${id}-duck-token`}
                  label={tx('ddns', 'ddnsSheet.token')}
                  layout="stacked"
                  showError={filled(f.password)}
                  {...explain(tx('ddns', 'ddnsSheet.shownAtTheTopOfDuckdnsOrg'), ['ddns.<section>.password'])}
                >
                  {(control) => (
                    <SecretInput
                      id={control.id}
                      name={field.name}
                      value={field.state.value}
                      placeholder={tx('ddns', 'ddnsSheet.pasteYourDuckDNSToken')}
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
                  label={tx('ddns', 'ddnsSheet.hostname')}
                  layout="stacked"
                  showError={filled(f.hostname)}
                  className="font-mono"
                  placeholder={ddnsSyntax.freeddns}
                  trim
                  {...explain(tx('ddns', 'ddnsSheet.yourDynuSubdomainOrCustomDomain'), [
                    'ddns.<section>.lookup_host',
                    'ddns.<section>.domain',
                  ])}
                />
              )}
            </form.Field>
            <form.Field name="username">
              {(field) => (
                <TextField
                  field={field}
                  id={`${id}-dynu-user`}
                  label={tx('ddns', 'ddnsSheet.username')}
                  layout="stacked"
                  showError={filled(f.username)}
                  placeholder={tx('ddns', 'ddnsSheet.dynuUsername')}
                  trim
                  {...explain(tx('ddns', 'ddnsSheet.yourDynuAccountUsername'), ['ddns.<section>.username'])}
                />
              )}
            </form.Field>
            <form.Field name="password">
              {(field) => (
                <FormField
                  field={field}
                  id={`${id}-dynu-pass`}
                  label={tx('ddns', 'ddnsSheet.password')}
                  layout="stacked"
                  showError={filled(f.password)}
                  {...explain(tx('ddns', 'ddnsSheet.yourDynuAccountPasswordOrIPUpdate'), ['ddns.<section>.password'])}
                >
                  {(control) => (
                    <SecretInput
                      id={control.id}
                      name={field.name}
                      value={field.state.value}
                      placeholder={tx('ddns', 'ddnsSheet.dynuPassword')}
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
                      label={tx('ddns', 'ddnsSheet.domainZone')}
                      layout="stacked"
                      showError={filled(f.cfZone)}
                      className="font-mono"
                      placeholder={ddnsSyntax.domain}
                      trim
                      {...explain(tx('ddns', 'ddnsSheet.theRootDomainManagedInCloudflare'), ['ddns.<section>.domain'])}
                    />
                  )}
                </form.Field>
                <form.Field name="cfSubdomain">
                  {(field) => (
                    <TextField
                      field={field}
                      id={`${id}-cf-sub`}
                      label={tx('ddns', 'ddnsSheet.subdomain')}
                      layout="stacked"
                      showError={filled(f.cfSubdomain)}
                      className="font-mono"
                      placeholder={tx('ddns', 'ddnsSheet.homeEmptyForRoot')}
                      trim
                      {...explain(tx('ddns', 'ddnsSheet.leaveEmptyToUpdateTheRootDomain'), [
                        'ddns.<section>.domain',
                        'ddns.<section>.lookup_host',
                      ])}
                    />
                  )}
                </form.Field>
              </div>
              {previewHost !== '' && (
                <p className="font-mono text-xs text-muted-foreground">
                  <T ns="ddns" k="ddnsSheet.updates" values={{ previewHost }} />
                </p>
              )}
            </div>
            <form.Field name="password">
              {(field) => (
                <FormField
                  field={field}
                  id={`${id}-cf-token`}
                  label={f.cfAuthEmail !== '' ? tx('ddns', 'ddnsSheet.globalAPIKey') : tx('ddns', 'ddnsSheet.aPIToken')}
                  layout="stacked"
                  showError={filled(f.password)}
                  {...explain(tx('ddns', 'ddnsSheet.anAPITokenWithZoneDNSEdit'), [
                    'ddns.<section>.username',
                    'ddns.<section>.password',
                  ])}
                >
                  {(control) => (
                    <SecretInput
                      id={control.id}
                      name={field.name}
                      value={field.state.value}
                      placeholder={tx('ddns', 'ddnsSheet.pasteYourCloudflareAPIToken')}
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
                  label={tx('ddns', 'ddnsSheet.setupMethod')}
                  layout="stacked"
                  options={[
                    { value: 'url', label: tx('ddns', 'ddnsSheet.customURL') },
                    { value: 'service', label: tx('ddns', 'ddnsSheet.openWrtProvider') },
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
                    label={tx('ddns', 'ddnsSheet.openWrtProvider')}
                    layout="stacked"
                    showError={filled(f.serviceName)}
                    {...explain(tx('ddns', 'ddnsSheet.anyProviderInstalledInUsrShareDdns'), ['ddns.<section>.service_name'])}
                  >
                    {(control) =>
                      serviceOptions.length > 0 ? (
                        <SearchSelect
                          id={control.id}
                          options={serviceOptions}
                          value={field.state.value}
                          placeholder={tx('ddns', 'ddnsSheet.searchInstalledProviders')}
                          onChange={(v) => {
                            field.handleChange(v);
                          }}
                        />
                      ) : (
                        <Input
                          {...control}
                          className="font-mono"
                          value={field.state.value}
                          placeholder={ddnsSyntax.provider}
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
                    label={tx('ddns', 'ddnsSheet.updateURL2')}
                    layout="stacked"
                    showError={filled(f.updateUrl)}
                    className="font-mono"
                    placeholder={ddnsSyntax.customUrl}
                    trim
                    {...explain(tx('ddns', 'ddnsSheet.placeholdersDOMAINIPUSERNAMEAndPASSWORD'), ['ddns.<section>.update_url'])}
                  />
                )}
              </form.Field>
            )}
            <form.Field name="hostname">
              {(field) => (
                <TextField
                  field={field}
                  id={`${id}-custom-host`}
                  label={tx('ddns', 'ddnsSheet.hostname')}
                  layout="stacked"
                  showError={filled(f.hostname)}
                  className="font-mono"
                  placeholder={ddnsSyntax.hostname}
                  trim
                  {...explain(tx('ddns', 'ddnsSheet.checkedInDNSToSeeWhenAn'), [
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
                    label={tx('ddns', 'ddnsSheet.username')}
                    layout="stacked"
                    placeholder={tx('ddns', 'ddnsSheet.optional')}
                    trim
                    {...explain(tx('ddns', 'ddnsSheet.leaveEmptyIfYourProviderOnlyUses'), ['ddns.<section>.username'])}
                  />
                )}
              </form.Field>
              <form.Field name="password">
                {(field) => (
                  <FormField
                    field={field}
                    id={`${id}-custom-pass`}
                    label={tx('ddns', 'ddnsSheet.passwordOrToken')}
                    layout="stacked"
                    {...explain(tx('ddns', 'ddnsSheet.leaveEmptyIfTheTokenIsAlready'), ['ddns.<section>.password'])}
                  >
                    {(control) => (
                      <SecretInput
                        id={control.id}
                        name={field.name}
                        value={field.state.value}
                        placeholder={tx('ddns', 'ddnsSheet.optional')}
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
                label={tx('ddns', 'ddnsSheet.enabled')}
                hint={tx('ddns', 'ddnsSheet.turnOffToKeepTheseSettingsWithout')}
                why={
                  <>
                    {tx('ddns', 'ddnsSheet.writes')} <span className="font-mono">{ddnsSyntax.enabledOption}</span>
                    {tx('ddns', 'ddnsSheet.whenEveryHostnameIsOffTheDDNS')}
                  </>
                }
              />
            )}
          </form.Field>
        </div>

        <MoreSettings summary={moreSettingsSummary(f)} forceOpen={moreError} layout="stacked">
          <form.Field
            name="ipVersion"
            listeners={{
              onChange: ({ value }) => {
                form.setFieldValue('interfaceName', linkOptions(value, entry, connections)[0]);
              },
            }}
          >
            {(field) => (
              <SegmentedField
                field={field}
                id={`${id}-ipv`}
                label={tx('ddns', 'ddnsSheet.iPVersion')}
                layout="stacked"
                options={[
                  { value: 'ipv4', label: 'IPv4' },
                  { value: 'ipv6', label: 'IPv6' },
                ]}
                {...explain(tx('ddns', 'ddnsSheet.toUpdateBothIPv4AndIPv6Add'), [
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
                label={tx('ddns', 'ddnsSheet.findAddressFrom')}
                layout="stacked"
                options={[
                  { value: 'network', label: tx('ddns', 'ddnsSheet.internetPort') },
                  { value: 'web', label: tx('ddns', 'ddnsSheet.askTheInternet') },
                ]}
                {...explain(
                  followsLinks(f.ipVersion, connections)
                    ? tx('ddns', 'ddnsSheet.askTheInternetFollowsMultiWAN')
                    : tx('ddns', 'ddnsSheet.useAskTheInternetIfThisRouter'),
                  ['ddns.<section>.ip_source', 'ddns.<section>.ip_network'],
                )}
              />
            )}
          </form.Field>
          {f.ipSource === 'web' && connections.shared.includes(f.ipVersion) && (
            <Note tone="warning" icon={<TriangleAlertIcon />}>
              {tx('ddns', 'ddnsSheet.multiWANSharesConnections')}
            </Note>
          )}
          {missingIface && (
            <Note tone="warning" icon={<TriangleAlertIcon />}>
              {tx('ddns', 'model.missingInterface', { name: f.interfaceName })}
            </Note>
          )}
          {f.ipSource === 'network' && links.length > 1 && (
            <form.Field name="interfaceName">
              {(field) => (
                <SelectField
                  field={field}
                  id={`${id}-link`}
                  label={tx('ddns', 'ddnsSheet.connection')}
                  layout="stacked"
                  options={links.map((name) => ({ value: name, label: label({ name }) }))}
                  {...explain(tx('ddns', 'ddnsSheet.theHostnameKeepsToThisConnection'), [
                    'ddns.<section>.interface',
                    'ddns.<section>.ip_network',
                  ])}
                />
              )}
            </form.Field>
          )}
          <div className="grid gap-x-4 gap-y-5 sm:grid-cols-2">
            <form.Field name="checkMinutes">
              {(field) => (
                <TextField
                  field={field}
                  id={`${id}-check`}
                  label={tx('ddns', 'ddnsSheet.checkEveryMin')}
                  layout="stacked"
                  inputMode="numeric"
                  className="tabular"
                  trim
                  {...explain(tx('ddns', 'ddnsSheet.howOftenToCheckIfYourAddress'), [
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
                  label={tx('ddns', 'ddnsSheet.forceUpdateHours')}
                  layout="stacked"
                  inputMode="numeric"
                  className="tabular"
                  trim
                  {...explain(tx('ddns', 'ddnsSheet.refreshesPeriodicallyEvenWhenUnchanged1720'), [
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
                  label={tx('ddns', 'ddnsSheet.useHTTPS')}
                  layout="stacked"
                  hint={tx('ddns', 'ddnsSheet.encryptsTheUpdateRequest')}
                  why={
                    <>
                      {tx('ddns', 'ddnsSheet.writes')} <span className="font-mono">{ddnsSyntax.httpsOption}</span>
                      {tx('ddns', 'ddnsSheet.turnOffOnlyForAPlainHTTP')}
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
