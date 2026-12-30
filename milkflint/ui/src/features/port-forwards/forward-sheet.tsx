import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { formatLocale } from '@/i18n/intl';
// Opening a port: a port forward (fw4 redirect, DNAT from the internet zone)
// edited in a side sheet. It starts from the device, offers common
// services, reserves the device's address so the forward keeps working, and
// shows the section as /etc/config/firewall will hold it. Its form and
// checks are forward-form.ts's; the sheet closes once the save went through
// and keeps the failure on screen when it didn't.
import { ChevronRightIcon, Trash2Icon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useId, useMemo, useState } from 'react';
import { EditorSheet } from '@/components/editor-sheet';
import { FormField, SelectField, TextField } from '@/components/form';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import type { Change } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';
import { useSheetForm } from '@/lib/form/use-sheet-form';
import { fixedOnNetworkOf } from '../clients/reservations';
import { type FirewallData, forwardTargets, homeNetworksOf, reservedOther, unreservedDevice } from '../firewall/api';
import { isInternetZone, isIpv4, type Redirect, wanZone, zonePhrase, zoneTitle } from '../firewall/model';
import { DeviceSelect, SwitchRow } from '../firewall/parts';
import { UciPreview } from '../firewall/sheet-parts';
import { useOpenedSection } from '../firewall/use-opened-section';
import { formOf, forwardChanges, forwardFormSchema, presets, protoLabels, protos, ROUTER, servicesReached } from './forward-form';

/** "I understand", for a choice that opens more than it seems to. */
function Understood({ checked, onChange }: { checked: boolean; onChange: (v: boolean) => void }): ReactElement {
  return (
    <label className="mt-1 flex min-h-6 items-center gap-2 font-medium text-foreground">
      <input
        type="checkbox"
        className="size-4 accent-primary"
        checked={checked}
        onChange={(e) => {
          onChange(e.target.checked);
        }}
      />
      {tx('port-forwards', 'sheet.understood')}
    </label>
  );
}

export function ForwardSheet({
  forward,
  data,
  onClose,
  onSubmit,
  onDelete,
}: {
  forward: Redirect | undefined;
  data: FirewallData;
  onClose: () => void;
  /** applies the changes; the failure's message when that didn't go through */
  onSubmit: (changes: Change[]) => Promise<string | undefined>;
  /** asks first, then deletes the forward (an existing one only) */
  onDelete?: (() => void) | undefined;
}): ReactElement {
  const id = useId();
  const schema = useMemo(() => forwardFormSchema(forward, data), [forward, data]);
  const saved = useMemo(() => formOf(forward, data), [forward, data]);
  const {
    settings,
    values: f,
    failed,
    submitting,
  } = useSheetForm({
    schema,
    saved,
    submit: (values) => onSubmit(forwardChanges(values, forward, data)),
  });
  const { form } = settings;
  const [more, setMore] = useState(
    () => saved.srcIp !== '' || !saved.reflection || saved.dmz || saved.src !== (wanZone(data.cfg)?.name ?? 'wan'),
  );
  // the checks as they stand, whatever was touched: Save stays off until they pass
  const errors = formErrors(schema, f);
  const device = f.ip === ROUTER ? undefined : unreservedDevice(data, f.ip);
  // a device using an address another has reserved: it can't be kept for it (dnsmasq won't start with one address twice)
  const using =
    f.ip === ROUTER ? undefined : data.devices.find((x) => !x.reserved.includes(f.ip) && (x.ip === f.ip || x.now === f.ip));
  const heldBy = using === undefined ? undefined : reservedOther(data, f.ip, using.mac);
  // its fixed address on that network, which keeping this one replaces (one per network)
  const replaces = device === undefined ? undefined : fixedOnNetworkOf(f.ip, device.hosts, homeNetworksOf(data));
  const fromInternet = data.cfg.zones.some((z) => z.name === f.src && isInternetZone(z));
  const from = fromInternet ? tx('port-forwards', 'sheet.from.internet') : zonePhrase(f.src, 'src', data.cfg);
  const services = servicesReached(f);
  const { last, gone } = useOpenedSection(forward?.section, data.sections);
  const problem = gone ?? failed;
  const valid = Object.keys(errors).length === 0;
  const missing = [
    f.ip === '' ? tx('port-forwards', 'sheet.missing.device') : undefined,
    f.name.trim() === '' ? tx('port-forwards', 'sheet.missing.name') : undefined,
    !f.dmz && f.extPort === '' ? tx('port-forwards', 'sheet.missing.port') : undefined,
  ].filter((x) => x !== undefined);
  const changes = forwardChanges(f, forward, data);
  // "Keep" starts on for a device just chosen, not for the one the forward has
  const keepNew = (ip: string): void => {
    if (forward !== undefined) form.setFieldValue('reserve', ip !== saved.ip);
  };
  // a field nobody has typed in yet isn't wrong yet: Save just stays off until it's filled
  const filled = (value: string): boolean => value !== '';

  return (
    <EditorSheet
      title={
        forward === undefined ? tx('port-forwards', 'answer.openPort') : (forward.name ?? tx('port-forwards', 'sheet.title.edit'))
      }
      description={
        fromInternet
          ? tx('port-forwards', 'sheet.description.internet')
          : tx('port-forwards', 'forwardSheet.connectionsFromToTheRouterOnThis', { value: zonePhrase(f.src, 'src', data.cfg) })
      }
      onClose={onClose}
      status={
        <>
          {forward !== undefined && onDelete !== undefined && (
            <Button variant="ghost" className="-ml-2 text-destructive hover:text-destructive" onClick={onDelete}>
              <Trash2Icon /> {tx('port-forwards', 'table.confirm.action')}
            </Button>
          )}
          {problem !== undefined && <p className="text-xs font-medium text-destructive">{problem}</p>}
          {problem === undefined && !valid && (
            <p className="text-xs text-muted-foreground">
              {missing.length > 0
                ? tx('port-forwards', 'forwardSheet.stillNeeded', { value: new Intl.ListFormat(formatLocale()).format(missing) })
                : tx('port-forwards', 'sheet.fix')}
            </p>
          )}
        </>
      }
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            {tx('port-forwards', 'sheet.cancel')}
          </Button>
          <Button
            variant={f.dmz ? 'destructive' : 'default'}
            disabled={!valid || submitting || (forward !== undefined && changes.length === 0)}
            onClick={settings.save}
          >
            {forward === undefined ? tx('port-forwards', 'sheet.save.new') : tx('port-forwards', 'sheet.save.edit')}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-5 px-6 py-5">
        {forward === undefined && (
          <div className="grid gap-2">
            <span id={`${id}-presets`} className="text-sm font-medium">
              {tx('port-forwards', 'sheet.presets')}
            </span>
            <div className="flex flex-wrap gap-1.5" role="group" aria-labelledby={`${id}-presets`}>
              {presets.map((p) => {
                const picked = f.name === p.name && f.extPort === p.port && f.proto === p.proto;
                return (
                  <button
                    key={p.label}
                    type="button"
                    aria-pressed={picked}
                    onClick={() => {
                      form.setFieldValue('name', p.name);
                      form.setFieldValue('proto', p.proto);
                      form.setFieldValue('extPort', p.port);
                      form.setFieldValue('intPort', p.port);
                    }}
                    className={
                      picked
                        ? 'h-8 rounded-md border border-primary bg-primary-subtle px-2.5 text-xs font-medium text-primary-subtle-foreground'
                        : 'h-8 rounded-md border bg-card px-2.5 text-xs text-foreground hover:bg-accent'
                    }
                  >
                    {p.label}
                  </button>
                );
              })}
            </div>
          </div>
        )}
        <form.Field name="ip">
          {(field) => (
            <FormField
              field={field}
              id={`${id}-device`}
              label={tx('port-forwards', 'sheet.device.label')}
              layout="stacked"
              showError={filled(f.ip)}
            >
              {(control) => (
                <>
                  {f.manual ? (
                    <Input
                      {...control}
                      className="font-mono"
                      value={field.state.value}
                      placeholder="192.168.1.20"
                      onChange={(e) => {
                        const ip = e.target.value.trim();
                        field.handleChange(ip);
                        keepNew(ip);
                      }}
                      onBlur={field.handleBlur}
                    />
                  ) : (
                    <DeviceSelect
                      id={control.id}
                      devices={forwardTargets(data).filter((d) => d.ip !== undefined && isIpv4(d.ip) && d.ip !== data.routerIp)}
                      value={field.state.value}
                      by="ip"
                      extra={[{ value: ROUTER, label: tx('port-forwards', 'answer.thisRouter') }]}
                      onChange={(v) => {
                        field.handleChange(v);
                        keepNew(v);
                      }}
                    />
                  )}
                  <button
                    type="button"
                    className="min-h-6 w-fit text-xs link underline-offset-4"
                    onClick={() => {
                      const manual = form.getFieldValue('manual');
                      const ip = form.getFieldValue('ip');
                      form.setFieldValue('manual', !manual);
                      form.setFieldValue('ip', manual ? '' : ip === ROUTER ? '' : ip);
                    }}
                  >
                    {f.manual ? tx('port-forwards', 'sheet.device.pick') : tx('port-forwards', 'sheet.device.type')}
                  </button>
                </>
              )}
            </FormField>
          )}
        </form.Field>
        {device !== undefined && errors['ip'] === undefined && (
          <SwitchRow
            id={`${id}-reserve`}
            boxed
            checked={f.reserve}
            onChange={(v) => {
              form.setFieldValue('reserve', v);
            }}
            title={tx('port-forwards', 'forwardSheet.keepFor', {
              ip: f.ip,
              value: device.name ?? tx('port-forwards', 'forwardSheet.thisDevice'),
            })}
            hint={
              replaces === undefined
                ? tx('port-forwards', 'sheet.reserve.hint')
                : tx('port-forwards', 'forwardSheet.soTheDeviceGetsTheSameAddress', { replaces })
            }
            why={tx('port-forwards', 'forward-sheet.why')}
          />
        )}
        {heldBy !== undefined && errors['ip'] === undefined && (
          <p className="text-xs text-muted-foreground">
            {f.ip} {tx('port-forwards', 'forwardSheet.isTheFixedAddressOf')} {heldBy}
            {tx('port-forwards', 'forwardSheet.soItCantBeKeptFor')}{' '}
            {using?.name ?? tx('port-forwards', 'forwardSheet.theDeviceUsingItNow')}.
          </p>
        )}
        <form.Field name="name">
          {(field) => (
            <TextField
              field={field}
              id={`${id}-name`}
              label={tx('port-forwards', 'table.column.name')}
              layout="stacked"
              showError={filled(f.name)}
              placeholder={tx('port-forwards', 'sheet.name.placeholder')}
            />
          )}
        </form.Field>
        {!f.dmz && (
          <div className="grid gap-1.5">
            <div className="grid gap-3 sm:grid-cols-3">
              <form.Field name="proto">
                {(field) => (
                  <SelectField
                    field={field}
                    id={`${id}-proto`}
                    label={tx('port-forwards', 'sheet.proto.label')}
                    layout="stacked"
                    options={protos.map((k) => ({ value: k, label: protoLabels[k] }))}
                  />
                )}
              </form.Field>
              <form.Field name="extPort">
                {(field) => (
                  <FormField
                    field={field}
                    id={`${id}-ext`}
                    label={tx('port-forwards', 'table.column.internetPort')}
                    layout="stacked"
                    showError={filled(f.extPort)}
                  >
                    {(control) => (
                      <Input
                        {...control}
                        inputMode="numeric"
                        className="tabular"
                        value={field.state.value}
                        placeholder="25565"
                        onChange={(e) => {
                          const extPort = e.target.value.trim();
                          const intPort = form.getFieldValue('intPort');
                          // the device's port follows while it's empty or the same
                          if (intPort === '' || intPort === field.state.value) form.setFieldValue('intPort', extPort);
                          field.handleChange(extPort);
                        }}
                        onBlur={field.handleBlur}
                      />
                    )}
                  </FormField>
                )}
              </form.Field>
              <form.Field name="intPort">
                {(field) => (
                  <TextField
                    field={field}
                    id={`${id}-int`}
                    label={tx('port-forwards', 'sheet.intPort.label')}
                    layout="stacked"
                    showError={filled(f.intPort)}
                    inputMode="numeric"
                    className="tabular"
                    placeholder={f.extPort === '' ? tx('port-forwards', 'sheet.intPort.same') : f.extPort}
                    trim
                  />
                )}
              </form.Field>
            </div>
            <p className="text-xs text-muted-foreground">{tx('port-forwards', 'sheet.ports.help')}</p>
            <p className="text-xs text-muted-foreground">{tx('port-forwards', 'sheet.ports.warning')}</p>
          </div>
        )}
        {services.length > 0 && (
          <Alert variant="destructive">
            <TriangleAlertIcon />
            <AlertTitle>
              <T
                ns="port-forwards"
                k="forwardSheet.thisOpensTheRoutersTo"
                values={{ value: new Intl.ListFormat(formatLocale()).format(services), from }}
              />
            </AlertTitle>
            <AlertDescription>
              {tx('port-forwards', 'sheet.router.description')}
              <Understood
                checked={f.routerConfirmed}
                onChange={(v) => {
                  form.setFieldValue('routerConfirmed', v);
                }}
              />
            </AlertDescription>
          </Alert>
        )}
        <div className="flex flex-col gap-4">
          <button
            type="button"
            aria-expanded={more}
            aria-controls={`${id}-more`}
            className="flex min-h-6 w-fit items-center gap-1 text-sm font-medium text-muted-foreground hover:text-foreground"
            onClick={() => {
              setMore((m) => !m);
            }}
          >
            <ChevronRightIcon
              className={
                more ? 'size-4 rotate-90 transition-transform duration-fast' : 'size-4 transition-transform duration-fast'
              }
            />{' '}
            {tx('port-forwards', 'sheet.more')}
          </button>
          <div id={`${id}-more`} hidden={!more} className="grid gap-5 border-l-2 pl-4">
            <form.Field name="srcIp">
              {(field) => (
                <TextField
                  field={field}
                  id={`${id}-src-ip`}
                  label={tx('port-forwards', 'table.column.onlyFrom')}
                  layout="stacked"
                  hint={tx('port-forwards', 'sheet.srcIp.hint')}
                  why={tx('port-forwards', 'forward-sheet.why.WritesSrcIpFw4Takes')}
                  showError={filled(f.srcIp)}
                  className="font-mono"
                  placeholder={tx('port-forwards', 'sheet.srcIp.placeholder')}
                />
              )}
            </form.Field>
            <SwitchRow
              id={`${id}-reflection`}
              checked={f.reflection}
              onChange={(v) => {
                form.setFieldValue('reflection', v);
              }}
              title={tx('port-forwards', 'sheet.reflection.title')}
              hint={tx('port-forwards', 'sheet.reflection.hint')}
              why={tx('port-forwards', 'forward-sheet.why.OffItWorksFromOutside')}
            />
            <form.Field name="src">
              {(field) => (
                <SelectField
                  field={field}
                  id={`${id}-src`}
                  label={tx('port-forwards', 'sheet.src.label')}
                  layout="stacked"
                  hint={tx('port-forwards', 'sheet.src.hint')}
                  why={tx('port-forwards', 'forward-sheet.why.WritesSrcTheFirewallZone')}
                  options={[
                    ...data.cfg.zones.map((z) => ({ value: z.name, label: zoneTitle(z.name, data.cfg) })),
                    ...(data.cfg.zones.some((z) => z.name === f.src) ? [] : [{ value: f.src, label: f.src }]),
                  ]}
                />
              )}
            </form.Field>
            <SwitchRow
              id={`${id}-dmz`}
              checked={f.dmz}
              onChange={(v) => {
                form.setFieldValue('dmz', v);
                form.setFieldValue('dmzConfirmed', false);
              }}
              title={tx('port-forwards', 'sheet.dmz.title')}
              hint={tx('port-forwards', 'sheet.dmz.hint')}
              why={tx('port-forwards', 'forward-sheet.why.WritesProtoAllWithNo')}
            />
            {f.dmz && f.ip === ROUTER && (
              <Alert variant="destructive">
                <TriangleAlertIcon />
                <AlertTitle>{tx('port-forwards', 'sheet.dmz.router.title')}</AlertTitle>
                <AlertDescription>
                  <T ns="port-forwards" k="sheet.dmz.router.description" values={{ from }} />
                </AlertDescription>
              </Alert>
            )}
            {f.dmz && f.ip !== ROUTER && (
              <Alert variant="destructive">
                <TriangleAlertIcon />
                <AlertTitle>
                  <T ns="port-forwards" k="sheet.dmz.device.title" values={{ from }} />
                </AlertTitle>
                <AlertDescription>
                  {tx('port-forwards', 'sheet.dmz.device.description')}
                  <Understood
                    checked={f.dmzConfirmed}
                    onChange={(v) => {
                      form.setFieldValue('dmzConfirmed', v);
                    }}
                  />
                </AlertDescription>
              </Alert>
            )}
          </div>
        </div>
        {fromInternet && <p className="text-xs text-muted-foreground">{tx('port-forwards', 'sheet.test')}</p>}
      </div>
      <div className="border-t px-6 py-5">
        <UciPreview type="redirect" original={last} changes={changes} />
      </div>
    </EditorSheet>
  );
}
