import { tx } from '@/i18n/core';
// The Internet page: the connection as it is now first (online or not, the
// address, how long, the DNS servers the provider gave), live from netifd
// every 5 s, then how the router connects: the everyday settings, client ID
// and VLAN ID. When Multi-WAN or additional WAN-zone connections exist
// (`mfwan_lan*`, `wan2`, ...), a switcher lets you view and configure each one
// in standard LuCI-compatible UCI.
import { useSuspenseQuery } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { type ReactElement, useEffect, useMemo, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { CopyButton } from '@/components/copy-button';
import { explain } from '@/components/explain';
import { FormField, FormSaveBar, SelectField, SwitchField, TextField } from '@/components/form';
import { PageHeader } from '@/components/layout/page-header';
import { PageBoundary } from '@/components/page-boundary';
import { Answer, AnswerCell, Figure, GoLink } from '@/components/page-kit';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { type ApplyState, useApply } from '@/hooks/use-apply';
import { ipv4, type NetworkInterface, PPP_ERRORS, USER_REQUEST, wanIpv6 } from '@/lib/api/network';
import type { Change } from '@/lib/api/uci';
import type { Mwan3HealthMap } from '@/lib/api/uplinks';
import { formatDuration } from '@/lib/format';
import { firstError } from '@/lib/form/errors';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { useLive } from '@/lib/query/use-live';
import { pageLink } from '@/lib/router';
import { cn } from '@/lib/utils';
import { UsbFields } from '../usb-internet/fields';
import { isModem, netDevice, withPlugged } from '../usb-internet/model';
import { UsbPanel } from '../usb-internet/panel';
import { useConnectModem, usbQueries } from '../usb-internet/queries';
import { type ClientIdMode, hexToText, textToHex } from './client-id';
import {
  type InternetConnection,
  type InternetForm,
  internetFormSchema,
  sqmQueueStops,
  sqmQueueTo,
  toChanges,
  type WanRole,
} from './model';
import { internetQueries } from './queries';

const protoLabels: Record<string, string> = {
  get dhcp(): string {
    return tx('internet', 'proto.dhcp');
  },
  pppoe: 'PPPoE',
  get static(): string {
    return tx('internet', 'proto.static');
  },
  get usb(): string {
    return tx('internet', 'proto.usb');
  },
};

function roleLabel(role: WanRole | undefined): string | undefined {
  if (role === 'primary') return tx('internet', 'connections.primary');
  if (role === 'backup') return tx('internet', 'connections.backup');
  if (role === 'balanced') return tx('internet', 'connections.balanced');
  return undefined;
}

/** A value in mono that wraps anywhere, for addresses in a sentence. */
function Mono({ children }: { children: string }): ReactElement {
  return <span className="font-mono text-xs break-all text-foreground">{children}</span>;
}

/** Live netifd + mwan3 state summary for one WAN connection. */
function connectionLiveState(
  connection: InternetConnection,
  interfaces: readonly NetworkInterface[] | undefined,
  health: Mwan3HealthMap | null | undefined,
): {
  wan: NetworkInterface | undefined;
  up: boolean;
  healthOffline: boolean;
} {
  const wan =
    interfaces?.find((i) => i.interface === connection.iface) ?? interfaces?.find((i) => i.interface === `${connection.iface}_4`);
  const up = wan?.up === true;
  const h = health?.[connection.iface] ?? health?.[`${connection.iface}_4`];
  const healthOffline =
    up && h !== undefined && ['offline', 'disabled', 'disconnecting', 'error'].includes(h.status.toLowerCase());
  return { wan, up, healthOffline };
}

/** The selected connection now, live from netifd: online or not, its address, how long, its DNS servers. */
function InternetAnswer({
  connection,
  interfaces,
  error,
  health,
  multiWan,
}: {
  connection: InternetConnection;
  interfaces: readonly NetworkInterface[] | undefined;
  error: unknown;
  health: Mwan3HealthMap | null | undefined;
  multiWan: boolean;
}): ReactElement {
  const proto = connection.form.proto;
  const { wan, up, healthOffline } = connectionLiveState(connection, interfaces, health);
  // pppd keeps looking for a server without reporting anything, and a stop
  // (USER_REQUEST) leaves its code behind: neither says what's wrong
  const code = up || proto !== 'pppoe' ? undefined : wan?.errors?.[0]?.code;
  const reason =
    code !== undefined && code !== USER_REQUEST ? (PPP_ERRORS[code] ?? tx('internet', 'ppp.other', { code })) : undefined;
  const trying = proto === 'pppoe' && !up && wan?.pending === true && reason === undefined;
  const gateway = wan?.route?.find((r) => r.target === '0.0.0.0')?.nexthop;
  // many providers give the router no IPv6 address of its own, only a range for the devices
  const v6Candidates = [connection.ipv6Iface, `${connection.iface}_6`, connection.iface].flatMap((name) =>
    (interfaces ?? []).filter((i) => i.interface === name),
  );
  const v6 = wanIpv6(v6Candidates);
  const address = ipv4(wan);
  const [ip, prefix] = address?.split('/') ?? [];
  const dns = wan?.['dns-server'] ?? [];
  const reading = interfaces === undefined;
  const deviceLabel =
    wan?.l3_device ??
    wan?.device ??
    (connection.form.vlan !== '' ? `${connection.form.port}.${connection.form.vlan}` : connection.form.port);

  const state = reading ? (
    <span className="text-sm text-muted-foreground">
      {error === undefined ? tx('internet', 'answer.state.reading') : tx('internet', 'answer.state.readFailed')}
    </span>
  ) : healthOffline ? (
    <Badge variant="warning">{tx('internet', 'connections.healthFailed')}</Badge>
  ) : up ? (
    <Badge variant="success">{tx('internet', 'answer.state.online')}</Badge>
  ) : trying ? (
    <Badge variant="warning">{tx('internet', 'answer.state.connecting')}</Badge>
  ) : (
    <Badge variant="destructive">{tx('internet', 'answer.state.notConnected')}</Badge>
  );
  const protoText = protoLabels[proto] ?? proto;
  const stateText = reading
    ? error === undefined
      ? tx('internet', 'answer.state.reading.text')
      : tx('internet', 'answer.state.readFailed.text')
    : healthOffline
      ? tx('internet', 'connections.healthFailedText')
      : up
        ? proto === 'usb'
          ? tx('internet', 'page.throughTheUSBPort')
          : connection.iface === 'wan' && connection.form.vlan === ''
            ? tx('internet', 'page.throughTheWANPort', { value: protoText })
            : tx('internet', 'connections.throughPort', {
                value: protoText,
                device: deviceLabel !== '' ? deviceLabel : connection.label,
              })
        : (reason ??
          (trying
            ? tx('internet', 'answer.state.trying.text')
            : proto === 'usb'
              ? tx('internet', 'answer.state.down.usb')
              : tx('internet', 'answer.state.down.text')));

  return (
    <Answer columns={4} label={tx('internet', 'answer.label')}>
      <AnswerCell title={tx('internet', 'answer.connection.title')} value={state}>
        <span className={cn(reason !== undefined && 'text-foreground')}>{stateText}</span>
      </AnswerCell>
      <AnswerCell
        title={tx('internet', 'answer.address.title')}
        value={
          <>
            <Figure>{ip ?? '—'}</Figure>
            {ip !== undefined && <CopyButton value={ip} label={tx('internet', 'page.iPv4Address')} size="sm" />}
          </>
        }
      >
        <span className="flex flex-col gap-0.5">
          {ip === undefined ? (
            <span>{tx('internet', 'answer.address.none')}</span>
          ) : (
            <>
              {prefix !== undefined && (
                <span>
                  {tx('internet', 'page.subnet')} <Mono>{`/${prefix}`}</Mono>
                </span>
              )}
              <span className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5">
                <span className="shrink-0">{tx('internet', 'static.gateway.label')}</span>
                {gateway === undefined ? (
                  '—'
                ) : (
                  <span className="inline-flex max-w-full min-w-0 items-center gap-1">
                    <Mono>{gateway}</Mono>
                    <CopyButton value={gateway} label={tx('internet', 'page.gatewayAddress')} />
                  </span>
                )}
              </span>
            </>
          )}
          {v6.address !== undefined && (
            <span className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5">
              <span className="shrink-0">IPv6</span>
              <span className="inline-flex max-w-full min-w-0 items-center gap-1">
                <Mono>{v6.address}</Mono>
                <CopyButton value={v6.address.split('/')[0] ?? v6.address} label={tx('internet', 'page.iPv6Address')} />
              </span>
            </span>
          )}
          {v6.range !== undefined && (
            <span className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5">
              <span className="shrink-0">{tx('internet', 'page.iPv6Range')}</span>
              <span className="inline-flex max-w-full min-w-0 items-center gap-1">
                <Mono>{v6.range}</Mono>
                <CopyButton value={v6.range} label={tx('internet', 'page.iPv6Range')} />
              </span>
            </span>
          )}
          {v6.address === undefined && v6.range === undefined && ip !== undefined && (
            <span>{tx('internet', 'answer.address.ipv6None')}</span>
          )}
        </span>
      </AnswerCell>
      <AnswerCell
        title={tx('internet', 'answer.uptime.title')}
        action={
          <GoLink to={pageLink('multi-wan')}>
            {multiWan ? tx('internet', 'connections.manageMultiWan') : tx('internet', 'page.setUpMultiWAN')}
          </GoLink>
        }
        value={<Figure>{up && wan?.uptime !== undefined ? formatDuration(wan.uptime) : '—'}</Figure>}
      >
        {up ? tx('internet', 'answer.uptime.up') : tx('internet', 'answer.uptime.down')}
      </AnswerCell>
      <AnswerCell
        title={tx('internet', 'answer.dns.title')}
        value={<Figure>{dns.length === 0 ? '—' : tx('internet', 'answer.dns.servers', { count: dns.length })}</Figure>}
        action={<GoLink to={pageLink('dns')}>{tx('internet', 'answer.dns.link')}</GoLink>}
      >
        <span className="flex flex-col gap-0.5">
          {dns.length > 0 && <Mono>{dns.join(', ')}</Mono>}
          <span>{proto === 'static' ? tx('internet', 'answer.dns.static') : tx('internet', 'answer.dns.provider')}</span>
        </span>
      </AnswerCell>
    </Answer>
  );
}

/** Switcher shown only when the router has 2+ configurable WAN connections. */
function ConnectionSwitcher({
  connections,
  activeIface,
  interfaces,
  health,
  onSelect,
}: {
  connections: readonly InternetConnection[];
  activeIface: string;
  interfaces: readonly NetworkInterface[] | undefined;
  health: Mwan3HealthMap | null | undefined;
  onSelect: (iface: string) => void;
}): ReactElement {
  return (
    <div role="tablist" aria-label={tx('internet', 'connections.label')} className="flex flex-wrap gap-2">
      {connections.map((c) => {
        const selected = c.iface === activeIface;
        const { up, healthOffline } = connectionLiveState(c, interfaces, health);
        const role = roleLabel(c.role);
        const cable = c.form.vlan !== '' ? `${c.form.port}.${c.form.vlan}` : c.form.port;
        const dev = c.form.proto === 'usb' ? netDevice(c.form) : cable;
        const dotClass =
          interfaces === undefined
            ? 'bg-muted-foreground/40'
            : healthOffline
              ? 'bg-warning'
              : up
                ? 'bg-success'
                : 'bg-destructive';
        return (
          <button
            key={c.iface}
            type="button"
            role="tab"
            aria-selected={selected}
            onClick={() => {
              onSelect(c.iface);
            }}
            className={cn(
              'flex cursor-pointer items-center gap-2.5 rounded-lg border px-3.5 py-2 text-left text-sm transition-colors',
              selected
                ? 'border-ring bg-card text-foreground shadow-xs ring-1 ring-ring/30'
                : 'border-border bg-muted/40 text-muted-foreground hover:bg-card hover:text-foreground',
            )}
          >
            <span className={cn('size-2 shrink-0 rounded-full', dotClass)} aria-hidden="true" />
            <span className="flex min-w-0 flex-col">
              <span className="flex items-center gap-1.5 font-medium">
                <span>{c.label}</span>
                {role !== undefined && (
                  <Badge variant={c.role === 'primary' ? 'success' : 'secondary'} className="h-5 px-1.5 text-xs">
                    {role}
                  </Badge>
                )}
              </span>
              {dev !== '' && <span className="font-mono text-xs text-muted-foreground">{dev}</span>}
            </span>
          </button>
        );
      })}
    </div>
  );
}

/** Settings editor for a single WAN connection, keyed by `connection.iface`. */
function ConnectionEditor({
  connection,
  multiple,
  apply,
  busy,
  onDirtyChange,
}: {
  connection: InternetConnection;
  multiple: boolean;
  apply: (changes: readonly Change[]) => Promise<ApplyState>;
  busy: boolean;
  onDirtyChange: (dirty: boolean) => void;
}): ReactElement {
  const data = connection.form;
  const iface = connection.iface;
  const ipv6Iface = connection.ipv6Iface;
  const connect = useConnectModem();
  // the USB port is only read once a USB connection is in question (wan only)
  const [usbChosen, setUsbChosen] = useState(connection.canUsb && data.proto === 'usb');
  const usb = useLive({ ...usbQueries.status(), enabled: connection.canUsb && usbChosen }).data;
  const saved = useMemo<InternetForm>(() => (connection.canUsb ? withPlugged(data, usb) : data), [connection.canUsb, data, usb]);
  const settings = useSettingsForm({
    schema: internetFormSchema,
    saved,
    onSave: async (values) => {
      const end = await apply(toChanges(values, saved));
      // the PIN goes to the router once the settings are in place, and only there
      if (end.phase === 'done' && values.proto === 'usb' && isModem(values.usbKind))
        connect.mutate(values.pin === '' ? {} : { pin: values.pin });
      return end;
    },
  });
  const { form, dirty } = settings;
  useEffect(() => {
    onDirtyChange(dirty);
  }, [dirty, onDirtyChange]);
  const values = useFormValues(form);
  if (connection.canUsb && values.proto === 'usb' && !usbChosen) setUsbChosen(true);
  // Smart Queue's queue going with the connection, to PPPoE's session or a modem
  const queueTo = sqmQueueTo(values, saved);
  const queueStops = sqmQueueStops(values, saved);
  // switch how the client ID is typed, keeping the same bytes
  const setClientIdMode = (mode: ClientIdMode): void => {
    if (values.clientIdMode === mode) return;
    const value = mode === 'hex' ? textToHex(values.clientId) : (hexToText(values.clientId) ?? values.clientId);
    form.setFieldValue('clientIdMode', mode);
    form.setFieldValue('clientId', value);
  };
  const baseProtos = connection.canUsb ? ['dhcp', 'pppoe', 'static', 'usb'] : ['dhcp', 'pppoe', 'static'];
  const protoOptions = [
    { value: 'dhcp', label: tx('internet', 'proto.dhcp') },
    { value: 'pppoe', label: tx('internet', 'proto.pppoe') },
    { value: 'static', label: tx('internet', 'proto.static') },
    ...(connection.canUsb ? [{ value: 'usb', label: tx('internet', 'proto.usb') }] : []),
    ...(baseProtos.includes(values.proto)
      ? []
      : [{ value: values.proto, label: tx('internet', 'proto.other', { proto: values.proto }) }]),
  ];
  const defaultVlanSection = iface === 'wan' ? 'wan_vlan' : `${iface}_vlan`;

  return (
    <>
      <Card>
        <CardHeading
          title={multiple ? tx('internet', 'settings.titleFor', { name: connection.label }) : tx('internet', 'settings.title')}
          description={tx('internet', 'settings.description')}
        />
        <CardContent className="flex flex-col">
          <div className="divide-y border-t">
            <form.Field name="proto">
              {(field) => (
                <SelectField
                  field={field}
                  id="proto"
                  label={tx('internet', 'proto.label')}
                  {...explain(
                    queueStops
                      ? tx('internet', 'page.smartQueueTurnsOff')
                      : queueTo === undefined
                        ? tx('internet', 'proto.explain')
                        : tx('internet', 'page.smartQueueMovesToWithItWhere', { queueTo }),
                    [`network.${iface}.proto`],
                  )}
                  options={protoOptions}
                />
              )}
            </form.Field>
            {connection.canUsb && values.proto === 'usb' && (
              <>
                <UsbPanel
                  status={usb}
                  kind={values.usbKind}
                  connect={connect}
                  onUse={(kind, device) => {
                    form.setFieldValue('usbKind', kind);
                    form.setFieldValue('usbDevice', device);
                  }}
                />
                <form.Field name="usbKind">
                  {(field) =>
                    field.state.meta.errors.length === 0 ? null : (
                      <p className="py-3 text-sm font-medium text-destructive">{firstError(field.state.meta.errors)}</p>
                    )
                  }
                </form.Field>
                <UsbFields
                  values={values}
                  formId={form.formId}
                  section={iface}
                  set={{
                    text: (key, value) => {
                      form.setFieldValue(key, value);
                    },
                    ipType: (value) => {
                      form.setFieldValue('ipType', value);
                    },
                    roaming: (value) => {
                      form.setFieldValue('roaming', value);
                    },
                  }}
                />
              </>
            )}
            {values.proto === 'pppoe' && (
              <>
                <form.Field name="username">
                  {(field) => (
                    <TextField
                      field={field}
                      id="username"
                      label={tx('internet', 'username.label')}
                      {...explain(tx('internet', 'username.explain'), [`network.${iface}.username`, `network.${iface}.password`])}
                      autoComplete="off"
                    />
                  )}
                </form.Field>
                <form.Field name="password">
                  {(field) => (
                    <TextField
                      field={field}
                      id="password"
                      label={tx('internet', 'password.label')}
                      type="password"
                      autoComplete="new-password"
                    />
                  )}
                </form.Field>
              </>
            )}
            {values.proto === 'static' &&
              (['ipaddr', 'netmask', 'gateway'] as const).map((key) => (
                <form.Field key={key} name={key}>
                  {(field) => (
                    <TextField
                      field={field}
                      id={key}
                      label={
                        key === 'ipaddr'
                          ? tx('internet', 'static.ipaddr.label')
                          : key === 'netmask'
                            ? tx('internet', 'static.netmask.label')
                            : tx('internet', 'static.gateway.label')
                      }
                      {...(key === 'ipaddr'
                        ? explain(tx('internet', 'static.explain'), [
                            `network.${iface}.ipaddr`,
                            `network.${iface}.netmask`,
                            `network.${iface}.gateway`,
                          ])
                        : {})}
                      className="font-mono"
                      trim
                    />
                  )}
                </form.Field>
              ))}
            {values.proto === 'static' && (
              <form.Field name="staticDns">
                {(field) => (
                  <TextField
                    field={field}
                    id="staticDns"
                    label={tx('internet', 'answer.dns.title')}
                    hint={tx('internet', 'staticDns.hint')}
                    status={
                      <>
                        {tx('internet', 'page.toUseOthersSee')}{' '}
                        <Link {...pageLink('dns')} className="font-medium text-foreground underline underline-offset-2">
                          DNS
                        </Link>
                        .
                      </>
                    }
                    why={explain('', [`network.${iface}.dns`, `network.${iface}.peerdns`]).why}
                    className="font-mono"
                    placeholder="203.0.113.53, 203.0.113.54"
                  />
                )}
              </form.Field>
            )}
            {/* a modem's IPv6 is its IP version */}
            {!(values.proto === 'usb' && values.usbKind !== 'phone') && (
              <form.Field name="ipv6">
                {(field) => (
                  <SwitchField
                    field={field}
                    id="ipv6"
                    label="IPv6"
                    {...explain(
                      tx('internet', 'ipv6.explain'),
                      values.proto === 'pppoe'
                        ? [`network.${ipv6Iface}.disabled`, `network.${iface}.ipv6`]
                        : [`network.${ipv6Iface}.disabled`],
                      <p>
                        {tx('internet', 'page.howYourDevicesGetIPv6AddressesIs')}{' '}
                        <Link {...pageLink('ipv6')} className="font-medium underline underline-offset-2">
                          {tx('internet', 'page.iPv6Page')}
                        </Link>
                        .
                      </p>,
                    )}
                  />
                )}
              </form.Field>
            )}
            {/* every setting shown: the client ID and VLAN are rarely needed, but when they are, they're the ones to find */}
            {values.proto === 'dhcp' && (
              <form.Field name="clientId">
                {(field) => (
                  <FormField
                    field={field}
                    id="clientid"
                    label={tx('internet', 'clientId.label')}
                    {...explain(tx('internet', 'clientId.explain'), [`network.${iface}.clientid`])}
                  >
                    {(control) => (
                      <div className="flex gap-2">
                        <Input
                          {...control}
                          className={cn('min-w-0', values.clientIdMode === 'hex' && 'font-mono')}
                          autoComplete="off"
                          spellCheck={false}
                          placeholder={values.clientIdMode === 'text' ? 'aabbcc123456@skydsl|aabbccdd' : '61:62:63'}
                          value={field.state.value}
                          onChange={(e) => {
                            field.handleChange(e.target.value);
                          }}
                          onBlur={field.handleBlur}
                        />
                        <div
                          role="group"
                          aria-label={tx('internet', 'clientId.format')}
                          className="inline-flex shrink-0 gap-0.5 rounded-md border p-0.5"
                        >
                          {(['text', 'hex'] as const).map((mode) => (
                            <Button
                              key={mode}
                              type="button"
                              size="sm"
                              variant={values.clientIdMode === mode ? 'secondary' : 'ghost'}
                              className="h-7 px-2.5"
                              aria-pressed={values.clientIdMode === mode}
                              // hex that isn't printable can't be shown as text
                              disabled={
                                mode === 'text' &&
                                values.clientIdMode === 'hex' &&
                                values.clientId !== '' &&
                                hexToText(values.clientId) === undefined
                              }
                              onClick={() => {
                                setClientIdMode(mode);
                              }}
                            >
                              {mode === 'text' ? tx('internet', 'clientId.text') : tx('internet', 'clientId.hex')}
                            </Button>
                          ))}
                        </div>
                      </div>
                    )}
                  </FormField>
                )}
              </form.Field>
            )}
            {values.proto !== 'usb' && (
              <form.Field name="vlan">
                {(field) => (
                  <TextField
                    field={field}
                    id="vlan"
                    label={tx('internet', 'vlan.label')}
                    {...explain(
                      iface === 'wan'
                        ? tx('internet', 'vlan.explain')
                        : tx('internet', 'vlan.explainPort', { port: values.port !== '' ? values.port : connection.label }),
                      [`network.${iface}.device`, `network.${data.vlanSection ?? defaultVlanSection}.vid`],
                    )}
                    className="max-w-32 tabular"
                    inputMode="numeric"
                    placeholder={tx('internet', 'vlan.placeholder')}
                    trim
                  />
                )}
              </form.Field>
            )}
          </div>
        </CardContent>
      </Card>
      <FormSaveBar settings={settings} busy={busy} />
    </>
  );
}

export function InternetPage(): ReactElement {
  return (
    <>
      <PageHeader title={tx('internet', 'page.title')} description={tx('internet', 'page.description')} />
      <PageBoundary>
        <InternetBody />
      </PageBoundary>
    </>
  );
}

function InternetBody(): ReactElement {
  const { data } = useSuspenseQuery(internetQueries.data());
  const { data: interfaces, error: liveError } = useLive(internetQueries.interfaces());
  const health = useLive({ ...internetQueries.mwan3Health(), enabled: data.multiWan }).data;
  const { state, apply } = useApply();
  // the first as the page opens: the order can change while it's edited
  const [selectedIface, setSelectedIface] = useState(data.connections[0]?.iface);
  const [editorDirty, setEditorDirty] = useState(false);
  const [pendingSwitch, setPendingSwitch] = useState<string | undefined>(undefined);

  const active = data.connections.find((c) => c.iface === selectedIface) ?? data.connections[0];
  if (active === undefined) return <></>;
  const multiple = data.connections.length > 1;

  const requestSelect = (iface: string): void => {
    if (iface === active.iface) return;
    if (editorDirty) {
      setPendingSwitch(iface);
      return;
    }
    setSelectedIface(iface);
  };

  return (
    <>
      <div className="flex flex-col gap-4">
        <ApplyStatus state={state} />
        {multiple && (
          <ConnectionSwitcher
            connections={data.connections}
            activeIface={active.iface}
            interfaces={interfaces}
            health={health}
            onSelect={requestSelect}
          />
        )}
        <InternetAnswer connection={active} interfaces={interfaces} error={liveError} health={health} multiWan={data.multiWan} />
        <ConnectionEditor
          key={active.iface}
          connection={active}
          multiple={multiple}
          apply={apply}
          busy={state.phase === 'applying'}
          onDirtyChange={setEditorDirty}
        />
      </div>
      <Dialog
        open={pendingSwitch !== undefined}
        onOpenChange={(open) => {
          if (!open) setPendingSwitch(undefined);
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{tx('internet', 'connections.unsavedTitle')}</DialogTitle>
            <DialogDescription>{tx('internet', 'connections.unsavedText', { name: active.label })}</DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              variant="ghost"
              onClick={() => {
                setPendingSwitch(undefined);
              }}
            >
              {tx('common', 'cancel')}
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                const next = pendingSwitch;
                setPendingSwitch(undefined);
                setEditorDirty(false);
                if (next !== undefined) setSelectedIface(next);
              }}
            >
              {tx('internet', 'connections.discard')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
