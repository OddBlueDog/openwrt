import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// What to do with the blocks that let the tailnet use the router itself:
// ask it for DNS, open its pages, open a terminal.
import type { ReactElement } from 'react';
import { Copyable, OutLink } from '../parts';
import { consoleLink } from '../view';
import type { PartProps } from './part';

const address = ({ status }: PartProps): string | undefined => status?.me?.addresses[0];

export function DnsSettings(props: PartProps): ReactElement {
  const at = address(props);
  const link = consoleLink(props.form, 'dns');
  return (
    <div className="flex flex-col gap-2 text-sm">
      <p className="font-medium">{tx('tailscale', 'access.thenOnceInYourTailnetsDNSSettings')}</p>
      <ol className="flex list-decimal flex-col gap-1.5 pl-5 text-muted-foreground marker:text-foreground">
        <li>
          <T
            ns="tailscale"
            k="access.asANameserver"
            values={{
              value:
                link === undefined ? (
                  tx('tailscale', 'access.onYourControlServerAdd')
                ) : (
                  <OutLink href={link}>{tx('tailscale', 'access.openTheDNSPage')}</OutLink>
                ),
              value2: link === undefined ? ' ' : tx('tailscale', 'access.andAdd'),
              value3:
                at === undefined ? (
                  tx('tailscale', 'access.thisRoutersTailnetAddress')
                ) : (
                  <Copyable value={at} label={tx('tailscale', 'access.theRoutersTailnetAddress')} />
                ),
            }}
          />
        </li>
        <li>{tx('tailscale', 'access.turnOnOverrideLocalDNSSoEvery')}</li>
      </ol>
      <p className="text-xs text-muted-foreground">{tx('tailscale', 'access.yourDevicesThenNeedThisRouterFor')}</p>
    </div>
  );
}

export function AdminSettings(props: PartProps): ReactElement | null {
  const me = props.status?.me;
  const at = address(props);
  if (me === null || me === undefined || at === undefined) return null;
  const host = me.dns_name ?? at;
  return (
    <p className="text-sm text-muted-foreground">
      {tx('tailscale', 'access.fromADeviceInYourTailnetOpen')}{' '}
      <Copyable value={`http://${host}`} label={tx('tailscale', 'access.theRoutersAddress')} />
    </p>
  );
}

export function SshSettings(props: PartProps): ReactElement {
  const me = props.status?.me;
  const at = address(props);
  const link = consoleLink(props.form, 'acls');
  return (
    <div className="flex flex-col gap-1.5 text-sm text-muted-foreground">
      {at !== undefined && (
        <p>
          <Copyable value={`ssh root@${me?.dns_name ?? at}`} label={tx('tailscale', 'access.theCommand')} />
        </p>
      )}
      <p>
        <T
          ns="tailscale"
          k="access.yourTailnetsRulesMustLetYouIn"
          values={{
            value:
              link === undefined ? (
                tx('tailscale', 'access.theyreOnYourControlServer')
              ) : (
                <OutLink href={link}>{tx('tailscale', 'access.accessRules')}</OutLink>
              ),
          }}
        />
      </p>
    </div>
  );
}
