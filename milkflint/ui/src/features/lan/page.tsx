// The LAN & DHCP page, with Settings, Addresses and Connections tabs.
// Settings: the router's address and the addresses it hands out, as saved,
// followed by the server or relay settings. A save that moves
// the router warns above the save bar and asks first, then carries this
// page on to the new address.
import { useQuery, useSuspenseQuery } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import { type ReactElement, useEffect, useMemo, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { explain } from '@/components/explain';
import { SelectField, FormField, TextField } from '@/components/form';
import { Input } from '@/components/ui/input';
import { Segmented } from '@/components/ui/segmented';
import { useRouterMode } from '@/lib/router-mode';
import { startupQueries } from '../startup/queries';
import { ModeControls } from '../mode/page';
import { PageHeader } from '@/components/layout/page-header';

import { PageBoundary } from '@/components/page-boundary';
import { Answer, AnswerCell, Figure, GoLink } from '@/components/page-kit';
import { SaveArea } from '@/components/save-area';
import { Badge } from '@/components/ui/badge';
import { Card, CardContent } from '@/components/ui/card';
import { TabPanel, Tabs } from '@/components/ui/tabs';
import { useApply } from '@/hooks/use-apply';
import { formErrors } from '@/lib/form/errors';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { pageLink, tabFrom, tabLink, useSubPath } from '@/lib/router';
import { routerUrl } from '@/lib/router-url';
import { AddressesTab } from './addresses-tab';
import { ConnectionsTab } from './connections-tab';
import { type LanTab, lanTabs } from './leases';
import {
  hostCount,
  type LanForm,
  lanSchema,
  leaseLabel,
  leaseTimes,
  moves,
  netmaskOf,
  prefixes,
  range,
  toChanges,
} from './model';
import { lanQueries } from './queries';

/** The network as saved: the router's address, the addresses devices get, the network's size. */
function LanAnswer({ saved, ap }: { saved: LanForm; ap: boolean }): ReactElement {
  const r = range(saved);
  const prefix = Number(saved.prefix);
  return (
    <Answer columns={3} label="Your network now">
      <AnswerCell
        title={ap ? 'Access point' : 'Router address'}
        value={<Figure>{saved.ipaddr !== '' ? saved.ipaddr : 'Waiting…'}</Figure>}
      >
        {ap ? (
          (saved.automatic ?? false) ? (
            'Assigned by the main router.'
          ) : (
            'Fixed management address.'
          )
        ) : (
          <>
            Your devices’ gateway. Open <span className="font-mono text-xs text-foreground">{routerUrl(saved.ipaddr)}</span>
          </>
        )}
      </AnswerCell>
      <AnswerCell
        title="Addresses for devices"
        value={
          (saved.relay ?? false) ? (
            <Badge variant="info">Relay</Badge>
          ) : saved.dhcp ? (
            <Badge variant="success">On</Badge>
          ) : (
            <Badge variant="outline">Off</Badge>
          )
        }
        action={<GoLink to={pageLink('lan', 'addresses')}>Leases and reservations</GoLink>}
      >
        {(saved.relay ?? false) ? (
          'Forwarded to ' + (saved.target ?? '')
        ) : saved.dhcp ? (
          r === undefined ? (
            `${saved.limit} addresses, each kept for ${leaseLabel(saved.leasetime)}.`
          ) : (
            <>
              <span className="font-mono text-xs text-foreground">{r.first}</span> to{' '}
              <span className="font-mono text-xs text-foreground">{r.last}</span>, each kept for {leaseLabel(saved.leasetime)}.
            </>
          )
        ) : ap ? (
          'Your main router can hand out addresses across the bridge.'
        ) : (
          'Devices need another DHCP server or a fixed address.'
        )}
      </AnswerCell>
      <AnswerCell title="Network size" value={<Figure>/{saved.prefix}</Figure>}>
        <span className="font-mono text-xs text-foreground">{netmaskOf(prefix)}</span> ·{' '}
        {hostCount(prefix).toLocaleString('en-GB')} addresses
      </AnswerCell>
    </Answer>
  );
}

export function LanPage(): ReactElement {
  const ap = useRouterMode() === 'ap';
  const navigate = useNavigate();
  const [dirty, setDirty] = useState(false);
  const goTo = (t: LanTab): void => {
    void navigate(tabLink('lan', t, 'settings'));
  };
  const tabs = ap ? lanTabs.filter((t) => t.id !== 'connections') : lanTabs;
  const tab = tabFrom(useSubPath(), tabs, 'settings');
  return (
    <>
      <PageHeader
        title="LAN & DHCP"
        description={
          ap
            ? 'Manage this access point and choose how devices get their addresses.'
            : 'Manage your network address, DHCP leases and active connections.'
        }
      />
      <Tabs label="LAN & DHCP" prefix="lan" items={tabs} value={tab} onChange={goTo} className="mb-4" />
      <TabPanel prefix="lan" id="addresses" value={tab}>
        {/* mounted only while shown, so nothing polls on the other tabs */}
        {tab === 'addresses' && <AddressesTab />}
      </TabPanel>
      <TabPanel prefix="lan" id="connections" value={tab}>
        {tab === 'connections' && <ConnectionsTab dirty={dirty} />}
      </TabPanel>
      <TabPanel prefix="lan" id="settings" value={tab}>
        <PageBoundary>
          <LanSettings onDirty={setDirty} />
        </PageBoundary>
      </TabPanel>
    </>
  );
}

function LanSettings({ onDirty }: { onDirty: (value: boolean) => void }): ReactElement {
  const ap = useRouterMode() === 'ap';
  const { data: services } = useQuery({ ...startupQueries.services(), enabled: ap });
  const dnsmasq = services?.find((s) => s.name === 'dnsmasq');
  const { data: saved } = useSuspenseQuery(lanQueries.settings());
  const {
    data: { taken },
  } = useSuspenseQuery(lanQueries.networks());
  const schema = useMemo(() => lanSchema(saved, taken), [saved, taken]);
  const { state, apply, applyAndMove } = useApply();
  const settings = useSettingsForm({
    schema,
    saved,
    onSave: (values) =>
      moves(values, saved) ? applyAndMove(toChanges(values, saved), routerUrl(values.ipaddr)) : apply(toChanges(values, saved)),
  });
  const { form } = settings;
  useEffect(() => {
    onDirty(settings.dirty);
  }, [onDirty, settings.dirty]);
  const values = useFormValues(form);
  const moving = moves(values, saved);
  const r = range(values);
  const errors = formErrors(schema, values);
  const prefixOptions = [
    ...prefixes.map((p) => ({
      value: p,
      label: `/${p} · ${netmaskOf(Number(p))} · ${hostCount(Number(p)).toLocaleString('en-GB')} addresses`,
    })),
    ...((prefixes as readonly string[]).includes(values.prefix) ? [] : [{ value: values.prefix, label: `/${values.prefix}` }]),
  ];
  const leaseOptions = [
    ...leaseTimes.map((t) => ({ value: t.value, label: t.label })),
    ...(leaseTimes.some((t) => t.value === values.leasetime) ? [] : [{ value: values.leasetime, label: values.leasetime }]),
  ];

  return (
    <>
      <div className="flex flex-col gap-4">
        <ApplyStatus state={state} />
        <LanAnswer saved={saved} ap={ap} />
        {ap && <ModeControls addressOnly />}
        {ap && dnsmasq && (!dnsmasq.enabled || dnsmasq.running === false) && (
          <p className="rounded-xl border bg-card p-4 text-sm">
            To serve or relay DHCP requests, enable and start dnsmasq on <GoLink to={pageLink('startup')}>Startup</GoLink>.
          </p>
        )}
        {(saved.customRelay ?? false) ? (
          <p role="status">This LAN has custom DHCP or relay settings. Edit them in LuCI to keep them intact.</p>
        ) : (saved.automatic ?? false) ? (
          <p className="text-sm text-muted-foreground">
            For a normal bridged network, leave DHCP to your main router. Choose a fixed access point address above before running
            a local DHCP server or relay.
          </p>
        ) : (
          <>
            <Card>
              <CardHeading
                title={ap ? 'DHCP for connected devices' : 'Address and DHCP'}
                description={
                  ap
                    ? 'Use Off when the main router is on this LAN. Only one server should hand out leases.'
                    : 'Choose where devices get their IPv4 addresses.'
                }
              />
              <CardContent className="flex flex-col">
                {ap && (saved.gateway ?? '') !== '' && values.dhcp && (
                  <p className="pb-4 text-sm">
                    Devices use the main router at {saved.gateway} for their gateway and DNS unless you set other DHCP options in
                    LuCI.
                  </p>
                )}
                <div className="divide-y border-t">
                  {!ap && (
                    <form.Field name="ipaddr">
                      {(field) => (
                        <TextField
                          field={field}
                          id="ipaddr"
                          label="Router address"
                          {...explain('Where you open this page, and your devices’ gateway.', ['network.lan.ipaddr'])}
                          className="font-mono"
                          trim
                        />
                      )}
                    </form.Field>
                  )}
                  {!ap && (
                    <form.Field name="prefix">
                      {(field) => (
                        <SelectField
                          field={field}
                          id="prefix"
                          label="Network size"
                          {...explain(
                            'How many addresses your network has. A larger one fits more devices; changing it moves the router like a new address does.',
                            [values.cidrStyle ? 'network.lan.ipaddr (as address/prefix)' : 'network.lan.netmask'],
                          )}
                          options={prefixOptions}
                        />
                      )}
                    </form.Field>
                  )}
                  <div className="flex flex-wrap items-center justify-between gap-2 py-4">
                    <span className="text-sm font-medium">DHCP service</span>
                    <Segmented
                      label="DHCP service"
                      options={[
                        { value: 'off', label: 'Off' },
                        { value: 'server', label: 'Server' },
                        { value: 'relay', label: 'Relay' },
                      ]}
                      value={(values.relay ?? false) ? 'relay' : values.dhcp ? 'server' : 'off'}
                      onChange={(v) => {
                        form.setFieldValue('dhcp', v === 'server');
                        form.setFieldValue('relay', v === 'relay');
                      }}
                    />
                  </div>
                  {(values.relay ?? false) && (
                    <form.Field name="target">
                      {(field) => (
                        <FormField
                          field={field}
                          label="Upstream DHCP server"
                          hint="Forward requests to a reachable server on another subnet. It needs a pool for this LAN and a route back. Local reservations stay here."
                        >
                          {(props) => (
                            <Input
                              {...props}
                              value={field.state.value ?? ''}
                              onChange={(e) => {
                                field.handleChange(e.target.value.trim());
                              }}
                              onBlur={field.handleBlur}
                              placeholder="10.0.0.1"
                            />
                          )}
                        </FormField>
                      )}
                    </form.Field>
                  )}
                  {values.dhcp && (
                    <p className="py-3 text-sm text-muted-foreground" aria-live="polite">
                      {r && errors['start'] === undefined && errors['limit'] === undefined && errors['ipaddr'] === undefined ? (
                        <>
                          <strong className="font-mono text-foreground">
                            {r.first} – {r.last}
                          </strong>{' '}
                          · {values.limit} addresses · Lease of {leaseLabel(values.leasetime)}
                        </>
                      ) : (
                        'Check the address range below.'
                      )}
                    </p>
                  )}
                  {values.dhcp && (
                    <>
                      <form.Field name="start">
                        {(field) => (
                          <TextField
                            field={field}
                            id="start"
                            label="First address offset"
                            {...explain('Count from the start of the network. On a /24, 100 means the address ending in .100.', [
                              'dhcp.lan.start',
                            ])}
                            inputMode="numeric"
                            className="max-w-32 tabular"
                            trim
                          />
                        )}
                      </form.Field>
                      <form.Field name="limit">
                        {(field) => (
                          <TextField
                            field={field}
                            id="limit"
                            label="Number of addresses"
                            {...explain(
                              r !== undefined && errors['start'] === undefined && errors['limit'] === undefined
                                ? `Devices get addresses from ${r.first} to ${r.last}.`
                                : 'How many addresses the router hands out.',
                              ['dhcp.lan.limit'],
                            )}
                            inputMode="numeric"
                            className="max-w-32 tabular"
                            trim
                          />
                        )}
                      </form.Field>
                      <form.Field name="leasetime">
                        {(field) => (
                          <SelectField
                            field={field}
                            id="leasetime"
                            label="Lease time"
                            {...explain('How long a device keeps its address without checking in.', ['dhcp.lan.leasetime'])}
                            options={leaseOptions}
                          />
                        )}
                      </form.Field>
                    </>
                  )}
                </div>
              </CardContent>
            </Card>
          </>
        )}
      </div>
      <SaveArea
        visible={settings.dirty}
        busy={state.phase === 'applying'}
        invalid={settings.invalid}
        warnings={
          moving
            ? [
                `Afterwards it answers at ${routerUrl(values.ipaddr)}. Devices plugged into it or on its Wi-Fi reconnect by themselves; one behind another switch or access point may need reconnecting by hand.`,
              ]
            : []
        }
        warningTitle="This moves the router"
        confirm={
          moving
            ? {
                title: `Move the router to ${values.ipaddr}?`,
                description:
                  'Every device loses its connection for a moment and gets a new address. This page continues at the new address. If your device can’t reach it there, unplug and replug its cable or rejoin the Wi-Fi, or restart the router: there’s no need to reset it.',
                action: 'Move the router',
              }
            : values.dhcp && !saved.dhcp
              ? {
                  title: 'Start the DHCP server?',
                  description:
                    'Turn off any other DHCP server on this LAN first. Two servers can give devices conflicting addresses.',
                  action: 'Start server',
                }
              : (values.relay ?? false) && !(saved.relay ?? false)
                ? {
                    title: 'Forward DHCP requests?',
                    description: 'This stops local IPv4 leases. The upstream server must be ready to serve this network.',
                    action: 'Start relay',
                  }
                : undefined
        }
        onSave={settings.save}
        onRevert={settings.discard}
      />
    </>
  );
}
