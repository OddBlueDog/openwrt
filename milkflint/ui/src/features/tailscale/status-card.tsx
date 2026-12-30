import { tx } from '@/i18n/core';
// The page's opening answer: whether the router is connected and to what,
// what it's called there, how many devices are online and which way the
// internet goes; and under it whatever needs doing.
import { KeyRoundIcon, LoaderCircleIcon, TriangleAlertIcon } from 'lucide-react';
import type { ReactElement, ReactNode } from 'react';
import { Note } from '@/components/note';
import { PowerSwitch } from '@/components/power-switch';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import { Cell } from '../remote-access/parts';
import { exitLabel } from './bricks/use-exit';
import type { TailscaleForm, TailscaleStatus } from './model';
import { Copyable, OutLink } from './parts';
import { consoleLink, headline, keyNotice } from './view';

function Cells({ status, saved }: { status: TailscaleStatus; saved: TailscaleForm }): ReactElement {
  const { me } = status;
  const online = status.peers.filter((p) => p.online).length;
  return (
    <div className="grid divide-y border-t md:grid-cols-3 md:divide-x md:divide-y-0">
      <Cell title={tx('tailscale', 'statusCard.thisRouter')} status={<span className="truncate font-medium">{me?.name}</span>}>
        {me?.dns_name !== null && me?.dns_name !== undefined && (
          <Copyable value={me.dns_name} label={tx('tailscale', 'devices.itsName')} />
        )}
        {me?.addresses.map((a) => (
          <Copyable key={a} value={a} label={tx('tailscale', 'devices.itsAddress')} />
        ))}
      </Cell>
      <Cell
        title={tx('tailscale', 'statusCard.devicesOnline')}
        status={
          <span className="font-medium tabular">
            {tx('tailscale', 'statusCard.of', { online: String(online), peers_total: String(status.peers_total) })}
          </span>
        }
      >
        <p className="text-muted-foreground">
          {status.peers_total === 0
            ? tx('tailscale', 'statusCard.installTailscaleOnYourPhoneOrLaptop')
            : tx('tailscale', 'statusCard.listedBelowWithAPingForEach')}
        </p>
      </Cell>
      <Cell
        title={tx('tailscale', 'statusCard.homesInternet')}
        status={
          <span className="truncate font-medium">
            {saved.useExit ? (status.exit_node?.name ?? exitLabel(saved)) : tx('tailscale', 'statusCard.direct')}
          </span>
        }
      >
        <p className="text-muted-foreground">
          {saved.useExit
            ? tx('tailscale', 'statusCard.forTheNetworksChosenBelowTheRest')
            : tx('tailscale', 'statusCard.outThroughYourOwnConnection')}
        </p>
      </Cell>
    </div>
  );
}

export function StatusCard({
  status,
  saved,
  on,
  now,
  renewing,
  onPower,
  onSignIn,
}: {
  status: TailscaleStatus | undefined;
  /** the settings as saved */
  saved: TailscaleForm;
  /** the power switch as it's set now */
  on: boolean;
  /** epoch ms */
  now: number;
  /** signing in again is under way */
  renewing: boolean;
  onPower: (on: boolean) => void;
  onSignIn: () => void;
}): ReactElement {
  const head = headline(status, saved);
  const key = status === undefined ? undefined : keyNotice(status, now);
  const approve = consoleLink(saved, 'machine', status);
  const signIn = (text: string): ReactNode => (
    <Button variant="outline" size="sm" className="mt-2" disabled={renewing} onClick={onSignIn}>
      {renewing ? <LoaderCircleIcon className="animate-spin" /> : <KeyRoundIcon />}
      {text}
    </Button>
  );
  // the page's own block says it better than Tailscale's command line hint
  const problems = (status?.problems ?? []).filter((p) => p.code !== 'routes_off');
  const notes = [
    status?.state === 'needs_approval' && (
      <Note
        key="approval"
        tone="info"
        icon={<KeyRoundIcon />}
        title={tx('tailscale', 'statusCard.yourTailnetsAdminHasToApproveThis')}
      >
        {approve === undefined ? (
          tx('tailscale', 'board.approveItOnYourControlServer')
        ) : (
          <OutLink href={approve}>{tx('tailscale', 'board.approveItInTheAdminConsole')}</OutLink>
        )}
      </Note>
    ),
    status?.state === 'stopped' && (
      <Note
        key="stopped"
        tone="warning"
        icon={<TriangleAlertIcon />}
        title={tx('tailscale', 'statusCard.tailscaleWasStoppedInATerminal')}
      >
        {signIn(tx('tailscale', 'statusCard.connectAgain'))}
      </Note>
    ),
    key !== undefined && (
      <Note key="key" tone={key.tone} icon={<KeyRoundIcon />} title={key.text}>
        {signIn(tx('tailscale', 'statusCard.signInAgain'))}
      </Note>
    ),
    status?.applied?.error !== null && status?.applied?.error !== undefined && (
      <Note
        key="refused"
        tone="warning"
        icon={<TriangleAlertIcon />}
        title={tx('tailscale', 'statusCard.tailscaleRefusedASetting')}
      >
        {status.applied.error}
      </Note>
    ),
    ...problems.map((p) => (
      <Note key={p.text} tone="warning" icon={<TriangleAlertIcon />} title={tx('tailscale', 'statusCard.tailscaleSays')}>
        {p.text}
      </Note>
    )),
  ].filter((n) => n !== false);
  return (
    <Card className="gap-0 py-0">
      <div className="flex flex-wrap items-start justify-between gap-x-6 gap-y-3 p-5">
        <div className="flex min-w-0 flex-1 basis-64 flex-col gap-1.5">
          <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1" aria-live="polite">
            <h2 className="min-w-0 text-lg font-semibold tracking-tight [overflow-wrap:anywhere]">{head.title}</h2>
            <Badge variant={head.tone}>{head.badge}</Badge>
          </div>
          <p className="max-w-prose text-sm text-muted-foreground">{head.text}</p>
        </div>
        <PowerSwitch name="Tailscale" on={on} saved={saved.enabled} onChange={onPower} />
      </div>
      {notes.length > 0 && <div className="flex flex-col gap-4 border-t p-5">{notes}</div>}
      {status?.state === 'running' && <Cells status={status} saved={saved} />}
    </Card>
  );
}
