// Only the selected server's settings. Access permissions and endpoint
// live below the tabs on the parent page, which owns both drafts.
import { evaluate } from '@tanstack/react-form';
import { TriangleAlertIcon } from 'lucide-react';
import type { ReactElement, ReactNode } from 'react';
import { Field } from '@/components/field';
import { MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Segmented } from '@/components/ui/segmented';
import { Switch } from '@/components/ui/switch';
import { tx } from '@/i18n/core';
import { carryOn } from '@/i18n/intl';
import type { Awg } from '@/lib/api/amneziawg';
import type { OvpnStatus } from '@/lib/api/openvpn';
import { AwgParameters } from '../awg-parameters';
import { OtherVpnsNote } from '../other-vpns-note';
import type { RunningVpn } from '../vpn-running';
import {
  type Errors,
  type Kind,
  moveOvpnTo,
  moveTo,
  ovpnPortText,
  type ServerData,
  type ServerForm,
  subnetOf,
  wgPortText,
  wgWritten,
} from './model';
import { OVPN, SERVER } from './sections';

// Protocol names and configuration keys are literal, including in the translated help.
const technical = {
  listenPort: 'listen_port',
  addresses: 'addresses',
  proto: 'proto',
  port: 'port',
  server: 'server',
  ip: 'ip',
  ovpn: 'ovpn',
} as const;

const OPENVPN_LABEL = 'OpenVPN';
/** A server's switch, with the note about the VPNs already running while it's being turned on. */
function ServerSwitch({
  id,
  label,
  hint,
  why,
  status,
  checked,
  turningOn,
  disabled,
  others,
  kind,
  onChange,
}: {
  id: string;
  label: string;
  hint: string;
  why: ReactNode;
  status?: ReactNode;
  checked: boolean;
  turningOn: boolean;
  disabled: boolean;
  others: readonly RunningVpn[];
  kind: Kind;
  onChange: (v: boolean) => void;
}): ReactElement {
  return (
    <div>
      <Field trailing id={id} label={label} hint={hint} why={why} status={status}>
        <Switch id={id} checked={checked} disabled={disabled} onCheckedChange={onChange} />
      </Field>
      {turningOn && <OtherVpnsNote others={others} kind={kind} className="pb-3.5" />}
    </div>
  );
}

export function ServerSettings({
  tab,
  data,
  form,
  errors,
  ovpnLive,
  others,
  update,
  parameters,
}: {
  tab: Kind;
  data: ServerData;
  form: ServerForm;
  errors: Errors;
  ovpnLive: OvpnStatus | undefined;
  others: readonly RunningVpn[];
  update: (next: ServerForm) => void;
  parameters: () => Awg;
}): ReactElement {
  const wgTab = tab === 'wireguard';
  const saved = data.form;
  const dco = ovpnLive?.instances[OVPN]?.dco;
  const set = <K extends keyof ServerForm>(key: K, value: ServerForm[K]): void => {
    update({ ...form, [key]: value });
  };
  const moreError = wgTab
    ? errors['port'] !== undefined || errors['address'] !== undefined
    : errors['ovpnPort'] !== undefined || errors['ovpnAddress'] !== undefined;
  const moreSummary = moreError
    ? tx('remote-access', 'more.fix')
    : wgTab
      ? tx('remote-access', 'page.wireGuard', { value: wgPortText(form), value2: subnetOf(form.address, form.prefix) })
      : tx('remote-access', 'page.openVPN2', { value: ovpnPortText(form), value2: subnetOf(form.ovpnAddress, form.ovpnPrefix) });
  return (
    <Card className="py-0">
      <CardContent className="flex flex-col">
        {wgTab ? (
          <>
            <ServerSwitch
              id="server-wireguard"
              label="WireGuard"
              hint={form.awg === undefined ? tx('remote-access', 'page.fastAndLightOnTheRouterDevices') : tx('vpn', 'awg.app')}
              why={
                <>
                  {tx('remote-access', 'page.openWrtsOwnWireGuardInterface')}{' '}
                  <span className="font-mono">{'network.' + SERVER}</span>
                  {tx('remote-access', 'page.withAPeerPerDeviceOffKeeps')}
                </>
              }
              status={data.installed ? undefined : tx('remote-access', 'page.notInThisRoutersImageUpgradeMilkFlint')}
              checked={form.enabled}
              turningOn={form.enabled && !saved.enabled}
              disabled={!data.installed && !form.enabled}
              others={others}
              kind="wireguard"
              onChange={(v) => {
                set('enabled', v);
              }}
            />
            <div className="border-t">
              <Field
                trailing
                id="server-amneziawg"
                label={tx('vpn', 'awg.toggle')}
                error={errors['awg']}
                hint={tx('vpn', 'awg.hint')}
                status={
                  data.amneziawg !== true ? tx('vpn', 'awg.missing') : !wgWritten(form, data) ? tx('vpn', 'awg.first') : undefined
                }
              >
                <Switch
                  id="server-amneziawg"
                  checked={form.awg !== undefined}
                  disabled={form.awg === undefined && (data.amneziawg !== true || !wgWritten(form, data))}
                  onCheckedChange={(on) => {
                    set('awg', on ? parameters() : undefined);
                  }}
                />
              </Field>
              {form.awg && (
                <div className="pb-3">
                  <AwgParameters value={form.awg} />
                </div>
              )}
              {saved.peers.length > 0 && !evaluate(saved.awg, form.awg) && (
                <Note className="mb-3" tone="warning" icon={<TriangleAlertIcon />}>
                  {tx('vpn', 'awg.reissue')}
                </Note>
              )}
            </div>
          </>
        ) : (
          <ServerSwitch
            id="server-openvpn"
            label={OPENVPN_LABEL}
            hint={tx('remote-access', 'page.forOpenVPNsAppsOrANetworkThat')}
            why={
              <>
                {tx('remote-access', 'page.openWrtsOwnOpenVPN')} <span className="font-mono">{'openvpn.' + OVPN}</span>
                {tx('remote-access', 'page.withItsCertificatesMadeOnThisRouter')}
              </>
            }
            status={
              data.ovpnInstalled || data.ovpnExists
                ? undefined
                : tx('remote-access', 'devices.notOnThisRouterYetUpgradeMilkFlint')
            }
            checked={form.ovpnEnabled}
            turningOn={form.ovpnEnabled && !saved.ovpnEnabled}
            disabled={!data.ovpnInstalled && !form.ovpnEnabled}
            others={others}
            kind="openvpn"
            onChange={(v) => {
              set('ovpnEnabled', v);
            }}
          />
        )}
        <MoreSettings summary={moreSummary} forceOpen={moreError}>
          {wgTab && (
            <>
              <Field
                id="port"
                label={tx('remote-access', 'page.wireGuardPort')}
                hint={tx('remote-access', 'port.hint')}
                why={
                  <>
                    {tx('remote-access', 'page.changingItMeansGivingEachWireGuardDevice')}{' '}
                    <span className="font-mono">{technical.listenPort}</span>
                    {carryOn(tx('remote-access', 'page.onInterface'))} {SERVER}
                    {tx('remote-access', 'page.andTheRule')} <span className="font-mono">{SERVER + '_port'}</span>{' '}
                    {tx('remote-access', 'page.thatOpensIt')}
                  </>
                }
                error={errors['port']}
              >
                <Input
                  id="port"
                  inputMode="numeric"
                  value={form.port}
                  className="max-w-32 tabular"
                  aria-invalid={errors['port'] !== undefined}
                  onChange={(e) => {
                    set('port', e.target.value.trim());
                  }}
                />
              </Field>
              <Field
                id="address"
                label={tx('remote-access', 'page.wireGuardTunnel')}
                hint={tx('remote-access', 'page.theRoutersAddressInsideItDevicesGet', {
                  value:
                    subnetOf(form.address, form.prefix) === ''
                      ? tx('remote-access', 'page.itsNetwork')
                      : subnetOf(form.address, form.prefix),
                })}
                why={
                  <>
                    {tx('remote-access', 'page.changingItRenumbersWireGuardsDevicesAndEach')}{' '}
                    <span className="font-mono">{technical.addresses}</span>
                    {carryOn(tx('remote-access', 'page.onInterface'))} {SERVER}.
                  </>
                }
                error={errors['address']}
              >
                <Input
                  id="address"
                  value={form.address}
                  className="max-w-48 font-mono"
                  aria-invalid={errors['address'] !== undefined}
                  onChange={(e) => {
                    update(moveTo(form, e.target.value.trim()));
                  }}
                />
              </Field>
            </>
          )}
          {!wgTab && (data.ovpnInstalled || data.ovpnExists) && (
            <>
              <Field
                id="ovpn-proto"
                label={tx('remote-access', 'page.openVPNProtocol')}
                hint={
                  form.ovpnTcp
                    ? tx('remote-access', 'page.tCPGetsThroughNetworksThatLetLittle')
                    : tx('remote-access', 'page.uDPIsFasterChooseTCPForNetworks')
                }
                why={
                  <>
                    {tx('remote-access', 'page.changingItMeansGivingEachOpenVPNDevice')}{' '}
                    <span className="font-mono">{technical.proto}</span> {tx('remote-access', 'devices.of')}{' '}
                    <span className="font-mono">{'openvpn.' + OVPN}</span>{' '}
                    {tx('remote-access', 'page.udp6OrTcp6ServerWhichTakeIPv4')}{' '}
                    <span className="font-mono">{OVPN + '_port'}</span>.
                  </>
                }
              >
                <Segmented
                  id="ovpn-proto"
                  label={tx('remote-access', 'page.openVPNProtocol')}
                  value={form.ovpnTcp ? 'tcp' : 'udp'}
                  options={[
                    { value: 'udp', label: 'UDP' },
                    { value: 'tcp', label: 'TCP' },
                  ]}
                  onChange={(v) => {
                    set('ovpnTcp', v === 'tcp');
                  }}
                />
              </Field>
              <Field
                id="ovpn-port"
                label={tx('remote-access', 'page.openVPNPort')}
                hint={tx('remote-access', 'page.filesProtocol', { protocol: form.ovpnTcp ? 'TCP' : 'UDP' })}
                why={
                  <>
                    {tx('remote-access', 'page.changingItMeansGivingEachOpenVPNDevice')}{' '}
                    <span className="font-mono">{technical.port}</span> {tx('remote-access', 'devices.of')}{' '}
                    <span className="font-mono">{'openvpn.' + OVPN}</span>
                    {tx('remote-access', 'page.andTheRule')} <span className="font-mono">{OVPN + '_port'}</span>{' '}
                    {tx('remote-access', 'page.thatOpensIt')}
                  </>
                }
                error={errors['ovpnPort']}
              >
                <Input
                  id="ovpn-port"
                  inputMode="numeric"
                  value={form.ovpnPort}
                  className="max-w-32 tabular"
                  aria-invalid={errors['ovpnPort'] !== undefined}
                  onChange={(e) => {
                    set('ovpnPort', e.target.value.trim());
                  }}
                />
              </Field>
              <Field
                id="ovpn-address"
                label={tx('remote-access', 'page.openVPNTunnel')}
                hint={tx('remote-access', 'page.theRoutersAddressInsideItTheFirst', {
                  value:
                    subnetOf(form.ovpnAddress, form.ovpnPrefix) === ''
                      ? tx('remote-access', 'page.itsNetwork')
                      : subnetOf(form.ovpnAddress, form.ovpnPrefix),
                })}
                why={
                  <>
                    {tx('remote-access', 'page.changingItRenumbersOpenVPNsDevicesTheyGet')}{' '}
                    <span className="font-mono">{technical.server}</span> {tx('remote-access', 'devices.of')}{' '}
                    <span className="font-mono">{'openvpn.' + OVPN}</span>
                    {tx('remote-access', 'page.andEachDevices')} <span className="font-mono">{technical.ip}</span>.
                  </>
                }
                error={errors['ovpnAddress']}
              >
                <Input
                  id="ovpn-address"
                  value={form.ovpnAddress}
                  className="max-w-48 font-mono"
                  aria-invalid={errors['ovpnAddress'] !== undefined}
                  onChange={(e) => {
                    update(moveOvpnTo(form, e.target.value.trim()));
                  }}
                />
              </Field>
              <Field
                id="ovpn-dco"
                label={tx('remote-access', 'page.openVPNKernelOffload')}
                why={
                  <>
                    {tx('remote-access', 'page.withItsDataChannelOffloadDCOThe')}{' '}
                    <span className="font-mono">{technical.ovpn}</span>{' '}
                    {tx('remote-access', 'page.moduleCarriesOpenVPNsTrafficRatherThanThe')}
                  </>
                }
              >
                <span id="ovpn-dco" className="py-2 text-sm text-muted-foreground">
                  {ovpnLive?.installed === true && !ovpnLive.dco_available
                    ? tx('remote-access', 'page.notAvailableThisRoutersKernelHasNo')
                    : dco === true
                      ? tx('remote-access', 'page.onTheKernelCarriesItsTraffic')
                      : dco === false
                        ? tx('remote-access', 'page.offTheOpenvpnProgramCarriesItsTraffic')
                        : tx('remote-access', 'page.showsWhileOpenVPNRuns')}
                </span>
              </Field>
            </>
          )}
        </MoreSettings>
      </CardContent>
    </Card>
  );
}
