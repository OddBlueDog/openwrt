import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// Under the blocks: how good the connection is, and the settings few people
// change, signing out among them.
import { GaugeIcon, LoaderCircleIcon, LogOutIcon } from 'lucide-react';
import { type ReactElement, useId, useState } from 'react';
import { CardHeading, InfoRow } from '@/components/card-heading';
import { explain } from '@/components/explain';
import { Field } from '@/components/field';
import { MoreSettings } from '@/components/more-settings';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Switch } from '@/components/ui/switch';
import { errorMessage } from '@/lib/utils';
import { CheckItem } from '../remote-access/parts';
import { ConfirmDialog } from '../firewall/parts';
import { type CheckReply, isTailscaleCom, uciOption } from './model';
import { Copyable } from './parts';
import { useCheck, useLogout } from './queries';
import type { PartProps } from './settings/part';
import { DEFAULT_PORT } from './sections';
import { unusual } from './view';

function CheckResult({ found }: { found: CheckReply }): ReactElement {
  const nearest = found.relays[0];
  return (
    <div className="flex flex-col gap-4">
      <ul className="flex flex-col gap-2">
        <CheckItem yes={found.udp}>
          {found.udp
            ? tx('tailscale', 'more.uDPGetsOutSoDirectConnectionsAre')
            : tx('tailscale', 'more.uDPDoesntGetOutEveryConnectionIs')}
        </CheckItem>
        {found.hard_nat !== null && (
          <CheckItem yes={!found.hard_nat}>
            {found.hard_nat
              ? tx('tailscale', 'more.yourProviderChangesThePortForEach')
              : tx('tailscale', 'more.devicesCanFindADirectWayIn')}
          </CheckItem>
        )}
        <CheckItem yes={found.ipv6 !== null}>
          {found.ipv6 === null
            ? tx('tailscale', 'more.noIPv6ToTheInternetFineIPv4')
            : tx('tailscale', 'more.iPv6WorksTooOftenTheEasiestDirect')}
        </CheckItem>
      </ul>
      <div className="flex flex-col">
        {found.ipv4 !== null && (
          <InfoRow label={tx('tailscale', 'more.seenFromOutsideAs')}>
            <Copyable value={found.ipv4} label={tx('tailscale', 'more.theOutsideAddress')} />
          </InfoRow>
        )}
        {nearest !== undefined && (
          <InfoRow label={tx('tailscale', 'more.nearestRelays')}>
            {found.relays
              .slice(0, 3)
              .map((r) => `${r.name} ${String(Math.round(r.ms))} ms`)
              .join(', ')}
          </InfoRow>
        )}
      </div>
    </div>
  );
}

export function CheckCard(): ReactElement {
  const check = useCheck();
  return (
    <Card>
      <CardHeading
        title={tx('tailscale', 'more.connectionCheck')}
        description={tx('tailscale', 'more.whetherYourDevicesCanReachThisRouter')}
        action={
          <Button
            variant="outline"
            size="sm"
            disabled={check.isPending}
            onClick={() => {
              check.mutate();
            }}
          >
            {check.isPending ? <LoaderCircleIcon className="animate-spin" /> : <GaugeIcon />}
            {check.isPending ? tx('tailscale', 'more.checking') : tx('tailscale', 'more.checkNow')}
          </Button>
        }
      />
      {(check.isError || check.data !== undefined) && (
        <CardContent aria-live="polite">
          {check.isError ? (
            <p className="text-sm text-destructive">{errorMessage(check.error)}</p>
          ) : (
            <CheckResult found={check.data} />
          )}
        </CardContent>
      )}
    </Card>
  );
}

export function MoreCard({ form, data, status, errors, set, busy }: PartProps & { busy: boolean }): ReactElement {
  const id = useId();
  const logout = useLogout();
  const [asking, setAsking] = useState(false);
  const wrong = errors['hostname'] ?? errors['port'];
  const signedIn = status?.me !== null && status?.me !== undefined;
  const field = (key: 'hostname' | 'port') => ({
    id: `${id}-${key}`,
    'aria-invalid': errors[key] === undefined ? undefined : true,
    'aria-describedby': errors[key] === undefined ? undefined : `${id}-${key}-error`,
    value: form[key],
    onChange: (e: { target: { value: string } }) => {
      set({ [key]: e.target.value.trim() });
    },
  });
  return (
    <Card className="py-2">
      <CardContent>
        <MoreSettings className="border-t-0" summary={unusual(form)} forceOpen={wrong !== undefined}>
          <Field
            id={`${id}-hostname`}
            label={tx('tailscale', 'more.nameInYourTailnet')}
            error={errors['hostname']}
            {...explain(tx('tailscale', 'more.whatThisRouterIsCalledThereEmpty'), [uciOption('hostname')])}
          >
            <Input {...field('hostname')} placeholder={data.routerName} className="max-w-xs" autoComplete="off" />
          </Field>
          <Field
            id={`${id}-direct`}
            label={tx('tailscale', 'more.openAPortForDirectConnections')}
            {...explain(tx('tailscale', 'more.devicesAwayFromHomeConnectStraightTo'), [uciOption('direct')])}
          >
            <Switch
              id={`${id}-direct`}
              checked={form.direct}
              onCheckedChange={(direct) => {
                set({ direct });
              }}
            />
          </Field>
          <Field
            id={`${id}-port`}
            label={tx('tailscale', 'more.uDPPort')}
            error={errors['port']}
            {...explain(tx('tailscale', 'more.thePortTailscaleListensOnChangingIt'), ['tailscale.settings.port'])}
          >
            <Input
              {...field('port')}
              inputMode="numeric"
              placeholder={DEFAULT_PORT}
              className="w-28 tabular"
              autoComplete="off"
            />
          </Field>
          <Field
            id={`${id}-snat`}
            label={tx('tailscale', 'more.useTheRoutersAddressAtHome')}
            {...explain(tx('tailscale', 'more.homeDevicesSeeTailnetDevicesAtThis'), [uciOption('snat')])}
          >
            <Switch
              id={`${id}-snat`}
              checked={form.snat}
              onCheckedChange={(snat) => {
                set({ snat });
              }}
            />
          </Field>
          <div className="flex flex-wrap items-center justify-between gap-x-6 gap-y-3 py-4 text-sm">
            <p className="min-w-0 [overflow-wrap:anywhere] text-muted-foreground">
              {isTailscaleCom(form) ? tx('tailscale', 'more.tailscalesControlServer') : form.loginServer}
              {status?.version !== null &&
                status?.version !== undefined &&
                tx('tailscale', 'more.tailscale', { version: status.version })}
            </p>
            {signedIn && (
              <Button
                variant="outline"
                size="sm"
                disabled={logout.isPending || busy}
                onClick={() => {
                  setAsking(true);
                }}
              >
                <T
                  ns="tailscale"
                  k="more.signOut"
                  values={{ value: logout.isPending ? <LoaderCircleIcon className="animate-spin" /> : <LogOutIcon /> }}
                />
              </Button>
            )}
          </div>
          {logout.isError && (
            <p role="alert" className="py-3 text-sm text-destructive">
              {errorMessage(logout.error)}
            </p>
          )}
        </MoreSettings>
      </CardContent>
      {asking && (
        <ConfirmDialog
          title={tx('tailscale', 'more.signThisRouterOut')}
          action={tx('tailscale', 'more.actionSignOut')}
          onClose={() => {
            setAsking(false);
          }}
          onConfirm={() => {
            setAsking(false);
            logout.mutate();
          }}
        >
          {tx('tailscale', 'more.yourTailnetsDevicesCantReachHomeUntil')}
        </ConfirmDialog>
      )}
    </Card>
  );
}
