import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { formatLocale } from '@/i18n/intl';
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
import { lostTargets } from '../subnet-targets';

/** The network as saved: the router's address, the addresses devices get, the network's size. */
function LanAnswer({ saved, ap }: { saved: LanForm; ap: boolean }): ReactElement {
  const r = range(saved);
  const prefix = Number(saved.prefix);
  return (
    <Answer columns={3} label={tx('lan', 'answer.label')}>
      <AnswerCell
        title={ap ? tx('lan', 'page.accessPoint') : tx('lan', 'answer.router.title')}
        value={<Figure>{saved.ipaddr !== '' ? saved.ipaddr : tx('lan', 'page.waiting')}</Figure>}
      >
        {ap ? (
          (saved.automatic ?? false) ? (
            tx('lan', 'page.assignedByTheMainRouter')
          ) : (
            tx('lan', 'page.fixedManagementAddress')
          )
        ) : (
          <>
            {tx('lan', 'page.yourDevicesGatewayOpen')}{' '}
            <span className="font-mono text-xs text-foreground">{routerUrl(saved.ipaddr)}</span>
          </>
        )}
      </AnswerCell>
      <AnswerCell
        title={tx('lan', 'answer.dhcp.title')}
        value={
          (saved.relay ?? false) ? (
            <Badge variant="info">{tx('lan', 'page.relay')}</Badge>
          ) : saved.dhcp ? (
            <Badge variant="success">{tx('lan', 'answer.dhcp.on')}</Badge>
          ) : (
            <Badge variant="outline">{tx('lan', 'answer.dhcp.off')}</Badge>
          )
        }
        action={<GoLink to={pageLink('lan', 'addresses')}>{tx('lan', 'page.leasesAndReservations')}</GoLink>}
      >
        {(saved.relay ?? false) ? (
          tx('lan', 'page.forwardedTo') + (saved.target ?? '')
        ) : saved.dhcp ? (
          r === undefined ? (
            tx('lan', 'page.addressesEachKeptFor', { limit: saved.limit, value: leaseLabel(saved.leasetime) })
          ) : (
            <>
              <span className="font-mono text-xs text-foreground">{r.first}</span> {tx('lan', 'page.to')}{' '}
              <span className="font-mono text-xs text-foreground">{r.last}</span>
              {tx('lan', 'page.eachKeptFor')} {leaseLabel(saved.leasetime)}.
            </>
          )
        ) : ap ? (
          tx('lan', 'page.yourMainRouterCanHandOutAddresses')
        ) : (
          tx('lan', 'page.devicesNeedAnotherDHCPServerOrA')
        )}
      </AnswerCell>
      <AnswerCell title={tx('lan', 'answer.size.title')} value={<Figure>/{saved.prefix}</Figure>}>
        <span className="font-mono text-xs text-foreground">{netmaskOf(prefix)}</span> ·{' '}
        {hostCount(prefix).toLocaleString(formatLocale())} {tx('lan', 'page.addresses')}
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
        title={tx('lan', 'page.lANDHCP')}
        description={
          ap ? tx('lan', 'page.manageThisAccessPointAndChooseHow') : tx('lan', 'page.manageYourNetworkAddressDHCPLeasesAnd')
        }
      />
      <Tabs label={tx('lan', 'page.lANDHCP')} prefix="lan" items={tabs} value={tab} onChange={goTo} className="mb-4" />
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
      label: tx('lan', 'prefix.option', { prefix: p, netmask: netmaskOf(Number(p)), count: hostCount(Number(p)) }),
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
            {tx('lan', 'page.toServeOrRelayDHCPRequestsEnable')}{' '}
            <GoLink to={pageLink('startup')}>{tx('lan', 'page.startup')}</GoLink>.
          </p>
        )}
        {(saved.customRelay ?? false) ? (
          <p role="status">{tx('lan', 'page.thisLANHasCustomDHCPOrRelay')}</p>
        ) : (saved.automatic ?? false) ? (
          <p className="text-sm text-muted-foreground">{tx('lan', 'page.forANormalBridgedNetworkLeaveDHCP')}</p>
        ) : (
          <>
            <Card>
              <CardHeading
                title={ap ? tx('lan', 'page.dHCPForConnectedDevices') : tx('lan', 'settings.title')}
                description={
                  ap ? tx('lan', 'page.useOffWhenTheMainRouterIs') : tx('lan', 'page.chooseWhereDevicesGetTheirIPv4Addresses')
                }
              />
              <CardContent className="flex flex-col">
                {ap && (saved.gateway ?? '') !== '' && values.dhcp && (
                  <p className="pb-4 text-sm">
                    <T ns="lan" k="page.devicesUseTheMainRouterAtFor" values={{ gateway: saved.gateway }} />
                  </p>
                )}
                <div className="divide-y border-t">
                  {!ap && (
                    <form.Field name="ipaddr">
                      {(field) => (
                        <TextField
                          field={field}
                          id="ipaddr"
                          label={tx('lan', 'answer.router.title')}
                          {...explain(tx('lan', 'ipaddr.hint'), ['network.lan.ipaddr'])}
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
                          label={tx('lan', 'answer.size.title')}
                          {...explain(tx('lan', 'prefix.hint'), [
                            values.cidrStyle ? tx('lan', 'prefix.uci.cidr') : 'network.lan.netmask',
                          ])}
                          options={prefixOptions}
                        />
                      )}
                    </form.Field>
                  )}
                  <div className="flex flex-wrap items-center justify-between gap-2 py-4">
                    <span className="text-sm font-medium">{tx('lan', 'page.dHCPService')}</span>
                    <Segmented
                      label={tx('lan', 'page.dHCPService')}
                      options={[
                        { value: 'off', label: tx('lan', 'answer.dhcp.off') },
                        { value: 'server', label: tx('lan', 'page.server') },
                        { value: 'relay', label: tx('lan', 'page.relay') },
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
                          label={tx('lan', 'page.upstreamDHCPServer')}
                          hint={tx('lan', 'page.forwardRequestsToAReachableServerOn')}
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
                          · {values.limit} {tx('lan', 'page.addressesLeaseOf')} {leaseLabel(values.leasetime)}
                        </>
                      ) : (
                        tx('lan', 'page.checkTheAddressRangeBelow')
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
                            label={tx('lan', 'page.firstAddressOffset')}
                            {...explain(tx('lan', 'page.countFromTheStartOfTheNetwork'), ['dhcp.lan.start'])}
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
                            label={tx('lan', 'page.numberOfAddresses')}
                            {...explain(
                              r !== undefined && errors['start'] === undefined && errors['limit'] === undefined
                                ? tx('lan', 'limit.hint.range', { first: r.first, last: r.last })
                                : tx('lan', 'limit.hint'),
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
                            label={tx('lan', 'leasetime.label')}
                            {...explain(tx('lan', 'leasetime.hint'), ['dhcp.lan.leasetime'])}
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
                tx('lan', 'page.afterwardsItAnswersAtDevicesPluggedInto', { value: routerUrl(values.ipaddr) }),
                ...(lostTargets(saved.targets ?? [], saved, values).length > 0 ? [tx('lan', 'move.targets')] : []),
              ]
            : []
        }
        warningTitle={tx('lan', 'move.warningTitle')}
        confirm={
          moving
            ? {
                title: tx('lan', 'move.confirm.title', { ipaddr: values.ipaddr }),
                description: tx('lan', 'page.everyDeviceLosesItsConnectionForA'),
                action: tx('lan', 'move.confirm.action'),
              }
            : values.dhcp && !saved.dhcp
              ? {
                  title: tx('lan', 'page.startTheDHCPServer'),
                  description: tx('lan', 'page.turnOffAnyOtherDHCPServerOn'),
                  action: tx('lan', 'page.startServer'),
                }
              : (values.relay ?? false) && !(saved.relay ?? false)
                ? {
                    title: tx('lan', 'page.forwardDHCPRequests'),
                    description: tx('lan', 'page.thisStopsLocalIPv4LeasesTheUpstream'),
                    action: tx('lan', 'page.startRelay'),
                  }
                : undefined
        }
        onSave={settings.save}
        onRevert={settings.discard}
      />
    </>
  );
}
