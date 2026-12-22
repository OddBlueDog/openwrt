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
      <p className="font-medium">Then, once, in your tailnet’s DNS settings</p>
      <ol className="flex list-decimal flex-col gap-1.5 pl-5 text-muted-foreground marker:text-foreground">
        <li>
          {link === undefined ? 'On your control server, add' : <OutLink href={link}>Open the DNS page</OutLink>}
          {link === undefined ? ' ' : ' and add '}
          {at === undefined ? 'this router’s tailnet address' : <Copyable value={at} label="the router’s tailnet address" />} as a
          nameserver.
        </li>
        <li>Turn on “Override local DNS”, so every device uses it.</li>
      </ol>
      <p className="text-xs text-muted-foreground">
        Your devices then need this router for every lookup: while home is offline, add a second nameserver or turn that off.
      </p>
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
      From a device in your tailnet, open <Copyable value={`http://${host}`} label="the router’s address" />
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
          <Copyable value={`ssh root@${me?.dns_name ?? at}`} label="the command" />
        </p>
      )}
      <p>
        Your tailnet’s rules must let you in as root.{' '}
        {link === undefined ? 'They’re on your control server.' : <OutLink href={link}>Access rules</OutLink>}
      </p>
    </div>
  );
}
