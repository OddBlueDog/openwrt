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
            ? 'UDP gets out, so direct connections are possible.'
            : 'UDP doesn’t get out: every connection is relayed, which is slower. Something before this router blocks it.'}
        </CheckItem>
        {found.hard_nat !== null && (
          <CheckItem yes={!found.hard_nat}>
            {found.hard_nat
              ? 'Your provider changes the port for each device you reach, so some connections have to be relayed.'
              : 'Devices can find a direct way in.'}
          </CheckItem>
        )}
        <CheckItem yes={found.ipv6 !== null}>
          {found.ipv6 === null
            ? 'No IPv6 to the internet. Fine: IPv4 is enough.'
            : 'IPv6 works too, often the easiest direct way.'}
        </CheckItem>
      </ul>
      <div className="flex flex-col">
        {found.ipv4 !== null && (
          <InfoRow label="Seen from outside as">
            <Copyable value={found.ipv4} label="the outside address" />
          </InfoRow>
        )}
        {nearest !== undefined && (
          <InfoRow label="Nearest relays">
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
        title="Connection check"
        description="Whether your devices can reach this router directly, or only through one of Tailscale’s relays."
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
            {check.isPending ? 'Checking' : 'Check now'}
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
            label="Name in your tailnet"
            error={errors['hostname']}
            {...explain('What this router is called there. Empty: the router’s own name.', [uciOption('hostname')])}
          >
            <Input {...field('hostname')} placeholder={data.routerName} className="max-w-xs" autoComplete="off" />
          </Field>
          <Field
            id={`${id}-direct`}
            label="Open a port for direct connections"
            {...explain(
              'Devices away from home connect straight to this router more often, rather than through a slower relay. Tailscale only answers devices of your tailnet there.',
              [uciOption('direct')],
            )}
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
            label="UDP port"
            error={errors['port']}
            {...explain(
              'The port Tailscale listens on. Changing it restarts Tailscale, which drops connections for a few seconds.',
              ['tailscale.settings.port'],
            )}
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
            label="Use the router’s address at home"
            {...explain(
              'Home devices see tailnet devices at this router’s own address, so their firewalls let them in. Off, they see each device’s tailnet address, which some of them refuse.',
              [uciOption('snat')],
            )}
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
              {isTailscaleCom(form) ? 'Tailscale’s control server' : form.loginServer}
              {status?.version !== null && status?.version !== undefined && ` · Tailscale ${status.version}`}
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
                {logout.isPending ? <LoaderCircleIcon className="animate-spin" /> : <LogOutIcon />}
                Sign out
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
          title="Sign this router out?"
          action="Sign out"
          onClose={() => {
            setAsking(false);
          }}
          onConfirm={() => {
            setAsking(false);
            logout.mutate();
          }}
        >
          Your tailnet’s devices can’t reach home until you sign it in again. To take a break, turn Tailscale off instead: it
          stays signed in. Signed out, Tailscale stays on until you turn it off. Your blocks are kept either way, and count for
          whichever tailnet you sign in to next.
        </ConfirmDialog>
      )}
    </Card>
  );
}
