// Putting the router in a tailnet: a page to open (a link and its QR code),
// or a key made beforehand, with Tailscale's control server or one's own.
import { ExternalLinkIcon, InfoIcon, KeyRoundIcon, LoaderCircleIcon, LogInIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, type ReactNode, useId, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { ChoiceCards } from '@/components/page-kit';
import { QrCode } from '@/components/qr-code';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { formErrors } from '@/lib/form/errors';
import { OtherVpnsNote } from '../other-vpns-note';
import type { TailscaleData } from './build';
import { byHandText, madeByHand } from './by-hand';
import { formSchema } from './model';
import { Copyable, OutLink } from './parts';
import { consoleLink } from './view';

function TextRow({
  label,
  hint,
  error,
  value,
  onChange,
  ...input
}: {
  label: string;
  hint: ReactNode;
  error: string | undefined;
  value: string;
  onChange: (v: string) => void;
  type?: 'password';
  placeholder?: string;
}): ReactElement {
  const id = useId();
  return (
    <div className="flex max-w-md flex-col gap-1.5">
      <Label htmlFor={id}>{label}</Label>
      <Input
        id={id}
        value={value}
        autoComplete="off"
        spellCheck={false}
        autoCapitalize="none"
        aria-invalid={error === undefined ? undefined : true}
        aria-describedby={`${id}-say`}
        {...input}
        onChange={(e) => {
          onChange(e.target.value.trim());
        }}
      />
      <p
        id={`${id}-say`}
        className={error === undefined ? 'text-xs text-muted-foreground' : 'text-xs font-medium text-destructive'}
      >
        {error ?? hint}
      </p>
    </div>
  );
}

export interface ConnectChoice {
  authKey: string | undefined;
  loginServer: string;
  hostname: string;
}

/** The first card: how to sign the router in, and with whom. */
export function ConnectCard({
  data,
  byHand,
  busy,
  error,
  onConnect,
  onOff,
}: {
  data: TailscaleData;
  /** Tailscale runs already, set up in a terminal */
  byHand: boolean;
  /** what's going on, while it is */
  busy: string | undefined;
  error: string | undefined;
  onConnect: (choice: ConnectChoice) => void;
  /** turns Tailscale off again, while it's on without being signed in */
  onOff: (() => void) | undefined;
}): ReactElement {
  const [how, setHow] = useState<'page' | 'key'>('page');
  const [authKey, setAuthKey] = useState('');
  const [loginServer, setLoginServer] = useState(data.form.loginServer);
  const [hostname, setHostname] = useState(data.form.hostname);
  const errors = formErrors(formSchema(data), { ...data.form, loginServer, hostname });
  const wrong = errors['loginServer'] ?? errors['hostname'];
  const keys = consoleLink({ loginServer }, 'keys');
  const replaced = byHandText(madeByHand(data.present, !data.setUp));
  return (
    <Card>
      <CardHeading
        title={byHand ? 'Bring your Tailscale onto this page' : 'Put this router in your tailnet'}
        description={
          byHand
            ? 'Tailscale already runs here, set up in a terminal. Connect, and this page’s settings take the place of the ones you gave it there.'
            : 'Sign the router in once. Then choose what your devices may reach at home, and what home may reach.'
        }
      />
      <CardContent>
        <form
          className="flex flex-col gap-5"
          onSubmit={(e) => {
            e.preventDefault();
            onConnect({ authKey: how === 'key' ? authKey : undefined, loginServer, hostname });
            // used once: it needn't stay on the screen
            setAuthKey('');
          }}
        >
          <ChoiceCards
            label="How to sign in"
            columns={2}
            value={how}
            onChange={setHow}
            disabled={busy !== undefined}
            options={[
              {
                value: 'page',
                label: 'Open a sign-in page',
                hint: 'On this device, or on your phone with a QR code.',
                icon: LogInIcon,
              },
              {
                value: 'key',
                label: 'Use an auth key',
                hint: 'A key you made before, with no page to open.',
                icon: KeyRoundIcon,
              },
            ]}
          />
          {how === 'key' && (
            <TextRow
              label="Auth key"
              type="password"
              placeholder="tskey-auth-…"
              value={authKey}
              onChange={setAuthKey}
              error={undefined}
              hint={
                <>
                  Used once and not kept on the router.{' '}
                  {keys === undefined ? 'Make one on your control server.' : <OutLink href={keys}>Make a key</OutLink>}
                </>
              }
            />
          )}
          <MoreSettings
            title="Name and control server"
            layout="stacked"
            summary={loginServer === '' ? undefined : loginServer}
            forceOpen={wrong !== undefined}
          >
            <TextRow
              label="Name in your tailnet"
              placeholder={data.routerName}
              value={hostname}
              onChange={setHostname}
              error={errors['hostname']}
              hint="Empty: the router’s own name."
            />
            <TextRow
              label="Control server"
              placeholder="https://headscale.example.com"
              value={loginServer}
              onChange={setLoginServer}
              error={errors['loginServer']}
              hint="Only if you run your own, such as Headscale. Empty: Tailscale’s."
            />
          </MoreSettings>
          <OtherVpnsNote others={data.otherVpns} kind="wireguard" />
          {replaced.length > 0 && (
            <Note tone="warning" icon={<TriangleAlertIcon />} title="This replaces firewall settings you have">
              {replaced.join(' ')} This page then says what your tailnet may reach.
            </Note>
          )}
          {onOff !== undefined && (
            <Note tone="info" icon={<InfoIcon />} title="Tailscale is on, but not signed in">
              Until it is, it keeps asking, and its port stays open. Your blocks are kept if you turn it off.
            </Note>
          )}
          {error !== undefined && (
            <div role="alert">
              <Note tone="destructive" icon={<TriangleAlertIcon />} title="The router isn’t signed in">
                {error}
              </Note>
            </div>
          )}
          <div className="flex flex-wrap items-center gap-3">
            <Button
              type="submit"
              size="lg"
              disabled={busy !== undefined || wrong !== undefined || (how === 'key' && authKey === '')}
            >
              {busy !== undefined && <LoaderCircleIcon className="animate-spin" />}
              Connect
            </Button>
            {onOff !== undefined && (
              <Button type="button" variant="outline" size="lg" disabled={busy !== undefined} onClick={onOff}>
                Turn Tailscale off
              </Button>
            )}
            <p role="status" className="text-sm text-muted-foreground">
              {busy}
            </p>
          </div>
        </form>
      </CardContent>
    </Card>
  );
}

/** The page to open, on this device or another. */
export function SignInCard({
  url,
  known,
  renewing,
  onNewLink,
  onAside,
  onOff,
  turningOff,
}: {
  url: string;
  /** the router has been in the tailnet before: the page behind this card has more to show */
  known: boolean;
  /** a new link is on its way */
  renewing: boolean;
  onNewLink: () => void;
  onAside: () => void;
  onOff: () => void;
  turningOff: boolean;
}): ReactElement {
  return (
    <Card>
      <CardHeading
        title="Sign in to finish"
        description="Open the page here, or scan the code with your phone, and add this router."
      />
      <CardContent className="flex flex-col gap-6 sm:flex-row sm:items-center">
        <QrCode text={url} label="QR code of the sign-in page" className="size-44 shrink-0 rounded-md border" />
        <div className="flex min-w-0 flex-col items-start gap-4">
          <Button asChild size="lg">
            <a href={url} target="_blank" rel="noreferrer noopener">
              Open the sign-in page
              <ExternalLinkIcon />
            </a>
          </Button>
          <Copyable value={url} label="the sign-in link" />
          <p role="status" className="flex items-center gap-2 text-sm text-muted-foreground">
            <LoaderCircleIcon className="size-4 shrink-0 animate-spin" aria-hidden="true" />
            Waiting for you to sign in. This page carries on by itself.
          </p>
          <div className="-ml-3 flex flex-wrap">
            <Button variant="ghost" size="sm" disabled={renewing} onClick={onNewLink}>
              Make a new link
            </Button>
            <Button variant="ghost" size="sm" onClick={onAside}>
              {known ? 'Not now' : 'Sign in another way'}
            </Button>
            <Button variant="ghost" size="sm" disabled={turningOff} onClick={onOff}>
              Turn Tailscale off
            </Button>
          </div>
        </div>
      </CardContent>
    </Card>
  );
}
