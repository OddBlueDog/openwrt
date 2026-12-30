import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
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

const examples = { authKey: 'tskey-auth-…', headscale: 'https://headscale.example.com' } as const;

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
        title={
          byHand ? tx('tailscale', 'signIn.bringYourTailscaleOntoThisPage') : tx('tailscale', 'signIn.putThisRouterInYourTailnet')
        }
        description={
          byHand
            ? tx('tailscale', 'signIn.tailscaleAlreadyRunsHereSetUpIn')
            : tx('tailscale', 'signIn.signTheRouterInOnceThenChoose')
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
            label={tx('tailscale', 'signIn.howToSignIn')}
            columns={2}
            value={how}
            onChange={setHow}
            disabled={busy !== undefined}
            options={[
              {
                value: 'page',
                label: tx('tailscale', 'signIn.openASignInPage'),
                hint: tx('tailscale', 'signIn.onThisDeviceOrOnYourPhone'),
                icon: LogInIcon,
              },
              {
                value: 'key',
                label: tx('tailscale', 'signIn.useAnAuthKey'),
                hint: tx('tailscale', 'signIn.aKeyYouMadeBeforeWithNo'),
                icon: KeyRoundIcon,
              },
            ]}
          />
          {how === 'key' && (
            <TextRow
              label={tx('tailscale', 'signIn.authKey')}
              type="password"
              placeholder={examples.authKey}
              value={authKey}
              onChange={setAuthKey}
              error={undefined}
              hint={
                <>
                  <T
                    ns="tailscale"
                    k="signIn.usedOnceAndNotKeptOnThe"
                    values={{
                      value:
                        keys === undefined ? (
                          tx('tailscale', 'signIn.makeOneOnYourControlServer')
                        ) : (
                          <OutLink href={keys}>{tx('tailscale', 'signIn.makeAKey')}</OutLink>
                        ),
                    }}
                  />
                </>
              }
            />
          )}
          <MoreSettings
            title={tx('tailscale', 'signIn.nameAndControlServer')}
            layout="stacked"
            summary={loginServer === '' ? undefined : loginServer}
            forceOpen={wrong !== undefined}
          >
            <TextRow
              label={tx('tailscale', 'more.nameInYourTailnet')}
              placeholder={data.routerName}
              value={hostname}
              onChange={setHostname}
              error={errors['hostname']}
              hint={tx('tailscale', 'signIn.emptyTheRoutersOwnName')}
            />
            <TextRow
              label={tx('tailscale', 'signIn.controlServer')}
              placeholder={examples.headscale}
              value={loginServer}
              onChange={setLoginServer}
              error={errors['loginServer']}
              hint={tx('tailscale', 'signIn.onlyIfYouRunYourOwnSuch')}
            />
          </MoreSettings>
          <OtherVpnsNote others={data.otherVpns} kind="wireguard" />
          {replaced.length > 0 && (
            <Note
              tone="warning"
              icon={<TriangleAlertIcon />}
              title={tx('tailscale', 'signIn.thisReplacesFirewallSettingsYouHave')}
            >
              <T ns="tailscale" k="signIn.thisPageThenSaysWhatYourTailnet" values={{ value: replaced.join(' ') }} />
            </Note>
          )}
          {onOff !== undefined && (
            <Note tone="info" icon={<InfoIcon />} title={tx('tailscale', 'signIn.tailscaleIsOnButNotSignedIn')}>
              {tx('tailscale', 'signIn.untilItIsItKeepsAskingAnd')}
            </Note>
          )}
          {error !== undefined && (
            <div role="alert">
              <Note tone="destructive" icon={<TriangleAlertIcon />} title={tx('tailscale', 'page.theRouterIsntSignedIn')}>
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
              {tx('tailscale', 'signIn.connect')}
            </Button>
            {onOff !== undefined && (
              <Button type="button" variant="outline" size="lg" disabled={busy !== undefined} onClick={onOff}>
                {tx('tailscale', 'signIn.turnTailscaleOff')}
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
        title={tx('tailscale', 'signIn.signInToFinish')}
        description={tx('tailscale', 'signIn.openThePageHereOrScanThe')}
      />
      <CardContent className="flex flex-col gap-6 sm:flex-row sm:items-center">
        <QrCode
          text={url}
          label={tx('tailscale', 'signIn.qRCodeOfTheSignInPage')}
          className="size-44 shrink-0 rounded-md border"
        />
        <div className="flex min-w-0 flex-col items-start gap-4">
          <Button asChild size="lg">
            <a href={url} target="_blank" rel="noreferrer noopener">
              {tx('tailscale', 'signIn.openTheSignInPage')}
              <ExternalLinkIcon />
            </a>
          </Button>
          <Copyable value={url} label={tx('tailscale', 'signIn.theSignInLink')} />
          <p role="status" className="flex items-center gap-2 text-sm text-muted-foreground">
            <LoaderCircleIcon className="size-4 shrink-0 animate-spin" aria-hidden="true" />
            {tx('tailscale', 'signIn.waitingForYouToSignInThis')}
          </p>
          <div className="-ml-3 flex flex-wrap">
            <Button variant="ghost" size="sm" disabled={renewing} onClick={onNewLink}>
              {tx('tailscale', 'signIn.makeANewLink')}
            </Button>
            <Button variant="ghost" size="sm" onClick={onAside}>
              {known ? tx('tailscale', 'signIn.notNow') : tx('tailscale', 'signIn.signInAnotherWay')}
            </Button>
            <Button variant="ghost" size="sm" disabled={turningOff} onClick={onOff}>
              {tx('tailscale', 'signIn.turnTailscaleOff')}
            </Button>
          </div>
        </div>
      </CardContent>
    </Card>
  );
}
