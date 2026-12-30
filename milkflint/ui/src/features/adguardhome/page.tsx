import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// AdGuard Home: ad and tracker blocking for every device, set up in its own
// web interface. MilkFlint turns it on and off, keeps the DNS chain around it
// (the router side's monitor sends devices' lookups to it while it answers)
// and installs its updates from MilkFlint's feed. The page opens on the
// answer (on or off, what it's doing now: lookups and the share blocked),
// then what's wrong if anything, its sign-in and updates, and how it fits
// with the rest of the router.
import { useQuery } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import {
  ChevronRightIcon,
  ExternalLinkIcon,
  InfoIcon,
  LoaderCircleIcon,
  PackageIcon,
  TriangleAlertIcon,
  WrenchIcon,
} from 'lucide-react';
import { type ReactElement, type ReactNode, useMemo, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { Field } from '@/components/field';
import { PackageUpdatesCard } from '@/components/package-updates';
import { PageHeader } from '@/components/layout/page-header';
import { FormSkeleton, LoadError } from '@/components/page-states';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Switch } from '@/components/ui/switch';
import type { ApplyState } from '@/hooks/use-apply';
import { formErrors } from '@/lib/form/errors';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { useLive } from '@/lib/query/use-live';
import { formatBytes, formatNumber } from '@/lib/format';
import { href, pageLink } from '@/lib/router';
import { useSession } from '@/lib/session';
import { packageSource, versionLabel } from '@/lib/package-versions';
import { errorMessage } from '@/lib/utils';
import { InsightsCard } from './insights';
import {
  type AdGuardStatus,
  enableAdGuard,
  enableRouterLogin,
  type Around,
  openAdGuard,
  repairAdGuard,
  setCredentials,
  setFallback,
  setupAdGuard,
} from './api';
import {
  adGuardOpenTarget,
  blockedShare,
  type Credentials,
  credentialsSchema,
  describeState,
  networkRows,
  type Tone,
} from './model';
import { adguardQueries, useAdGuardWrite } from './queries';

type Busy = { what: string } | undefined;

const link = 'link font-medium underline-offset-4';

function Problem({ title, children, action }: { title: string; children: ReactNode; action?: ReactNode }): ReactElement {
  return (
    <Alert variant="warning">
      <TriangleAlertIcon />
      <AlertTitle>{title}</AlertTitle>
      <AlertDescription>
        <div>{children}</div>
        {action}
      </AlertDescription>
    </Alert>
  );
}

const BADGE: Record<Tone, 'success' | 'warning' | 'info' | 'secondary'> = {
  success: 'success',
  warning: 'warning',
  info: 'info',
  muted: 'secondary',
};

function Stat({ label, children }: { label: string; children: ReactNode }): ReactElement {
  return (
    <div className="flex min-w-0 flex-col gap-0.5">
      <dt className="text-xs text-muted-foreground">{label}</dt>
      <dd className="truncate text-base font-semibold tabular">{children}</dd>
    </div>
  );
}

function RouterPasswordNote(): ReactElement | null {
  const session = useSession();
  if (session.status !== 'authenticated' || session.adminPassword === 'set') return null;
  const old = session.adminPassword === 'old-default';
  return (
    <Alert variant="warning">
      <TriangleAlertIcon />
      <AlertTitle>
        {old ? tx('adguardhome', 'routerPassword.title.oldDefault') : tx('adguardhome', 'routerPassword.title.none')}
      </AlertTitle>
      <AlertDescription>
        <p>
          {tx('adguardhome', 'page.anyoneWhoCanSignInHereCan')}{' '}
          {old ? tx('adguardhome', 'page.changeIt') : tx('adguardhome', 'page.setOne')} {tx('adguardhome', 'page.on')}{' '}
          <Link {...pageLink('admin-password')} className={link}>
            {tx('adguardhome', 'page.routerAccess')}
          </Link>
          .
        </p>
      </AlertDescription>
    </Alert>
  );
}

function CredentialsForm({
  initialUser,
  submitLabel,
  busy,
  onSubmit,
}: {
  initialUser: string;
  submitLabel: string;
  busy: boolean;
  onSubmit: (c: Credentials) => void;
}): ReactElement {
  const saved = useMemo((): Credentials => ({ user: initialUser, password: '', again: '' }), [initialUser]);
  const { form } = useSettingsForm({ schema: credentialsSchema, saved, onSave: onSubmit });
  const c = useFormValues(form);
  const [tried, setTried] = useState(false);
  const errors: Partial<Record<keyof Credentials, string>> = formErrors(credentialsSchema, c);
  const show = (k: keyof Credentials): string | undefined => (tried || (k === 'again' && c.again !== '') ? errors[k] : undefined);
  return (
    <form
      className="divide-y"
      onSubmit={(e) => {
        e.preventDefault();
        setTried(true);
        if (Object.keys(errors).length === 0) onSubmit(c);
      }}
    >
      <Field id="agh-user" label={tx('adguardhome', 'credentials.user.label')} error={show('user')}>
        <Input
          id="agh-user"
          autoComplete="username"
          spellCheck={false}
          value={c.user}
          onChange={(e) => {
            form.setFieldValue('user', e.target.value.trim());
          }}
        />
      </Field>
      <Field
        id="agh-password"
        label={tx('adguardhome', 'credentials.password.label')}
        hint={tx('adguardhome', 'credentials.password.tooShort')}
        error={show('password')}
      >
        <Input
          id="agh-password"
          type="password"
          autoComplete="new-password"
          value={c.password}
          onChange={(e) => {
            form.setFieldValue('password', e.target.value);
          }}
        />
      </Field>
      <Field id="agh-again" label={tx('adguardhome', 'credentials.again.label')} error={show('again')}>
        <Input
          id="agh-again"
          type="password"
          autoComplete="new-password"
          value={c.again}
          onChange={(e) => {
            form.setFieldValue('again', e.target.value);
          }}
        />
      </Field>
      <div className="flex justify-end pt-3">
        <Button type="submit" disabled={busy}>
          {busy && <LoaderCircleIcon className="animate-spin" />}
          {submitLabel}
        </Button>
      </div>
    </form>
  );
}

/** What devices' lookups do while it's down, once it has started: fail (the default) or answered unfiltered. */
function FallbackCard({
  s,
  busy,
  run,
}: {
  s: AdGuardStatus;
  busy: Busy;
  run: (what: string, fn: () => Promise<unknown>, done?: string) => void;
}): ReactElement {
  const on = s.fallback === true;
  return (
    <Card>
      <CardHeading
        title={tx('adguardhome', 'fallback.title')}
        description={tx('adguardhome', 'fallback.description')}
        action={
          <Switch
            aria-label={tx('adguardhome', 'fallback.switch')}
            checked={on}
            disabled={busy !== undefined}
            onCheckedChange={(v) => {
              run(
                'fallback',
                () => setFallback(v),
                v ? tx('adguardhome', 'fallback.saved.on') : tx('adguardhome', 'fallback.saved.off'),
              );
            }}
          />
        }
      />
      <CardContent className="border-t pt-4">
        <p className="max-w-prose text-sm">
          {on ? (
            <>
              <span className="font-medium">{tx('adguardhome', 'page.answerThemUnfiltered')}</span>{' '}
              {tx('adguardhome', 'page.theRouterAnswersYourDevicesLookupsItself')}
            </>
          ) : (
            <>
              <span className="font-medium">{tx('adguardhome', 'page.letThemFail')}</span>{' '}
              {tx('adguardhome', 'page.yourDevicesLookupsKeepGoingToAdGuard')}
            </>
          )}
        </p>
      </CardContent>
    </Card>
  );
}

/** Sign-in mode and password: use MilkFlint's router login (default) or a separate user name and password. */
function SignInCard({
  s,
  busy,
  run,
}: {
  s: AdGuardStatus;
  busy: Busy;
  run: (what: string, fn: () => Promise<unknown>, done?: string) => void;
}): ReactElement {
  const routerLogin = s.router_login === true;
  const [wantSeparate, setWantSeparate] = useState(false);
  if (!routerLogin && wantSeparate) setWantSeparate(false);
  const switchOn = routerLogin && !wantSeparate;
  const showForm = !switchOn;
  return (
    <Card>
      <CardHeading title={tx('adguardhome', 'signIn.title')} description={tx('adguardhome', 'page.howYouSignInToAdGuardHomes')} />
      <CardContent className="flex flex-col gap-4 border-t pt-4">
        <div className="flex items-start justify-between gap-4">
          <div className="flex min-w-0 flex-col gap-0.5">
            <Label htmlFor="agh-router-login">{tx('adguardhome', 'signIn.switch')}</Label>
            <p className="max-w-prose text-xs text-muted-foreground">
              {switchOn
                ? tx('adguardhome', 'page.openingAdGuardHomeFromThisPageSigns')
                : routerLogin
                  ? tx('adguardhome', 'page.stillOnUntilYouSaveASeparate')
                  : tx('adguardhome', 'page.turnOnToSignStraightInFrom')}
            </p>
          </div>
          <Switch
            id="agh-router-login"
            checked={switchOn}
            disabled={busy !== undefined}
            onCheckedChange={(v) => {
              if (!v) {
                setWantSeparate(true);
              } else if (routerLogin) {
                setWantSeparate(false);
              } else {
                run('router_login', enableRouterLogin, tx('adguardhome', 'signIn.saved.routerLogin'));
              }
            }}
          />
        </div>
        {!showForm ? (
          <RouterPasswordNote />
        ) : (
          <div className="flex flex-col gap-3 border-t pt-4">
            <p className="max-w-prose text-sm text-muted-foreground">
              {routerLogin
                ? tx('adguardhome', 'page.setAUserNameAndPasswordFor')
                : tx('adguardhome', 'page.changeTheUserNameOrPasswordFor')}
            </p>
            <CredentialsForm
              key={s.user ?? ''}
              initialUser={s.user ?? 'admin'}
              submitLabel={routerLogin ? tx('adguardhome', 'signIn.submit.usePassword') : tx('common', 'save')}
              busy={busy?.what === 'credentials'}
              onSubmit={(c) => {
                run('credentials', () => setCredentials(c.user, c.password), tx('adguardhome', 'signIn.saved.password'));
              }}
            />
          </div>
        )}
      </CardContent>
    </Card>
  );
}

function SetupSection({
  defaultRouterLogin,
  busy,
  run,
}: {
  defaultRouterLogin: boolean;
  busy: Busy;
  run: (what: string, fn: () => Promise<unknown>, done?: string) => void;
}): ReactElement {
  const [routerLogin, setRouterLogin] = useState(defaultRouterLogin);
  const doneNote = tx('adguardhome', 'setup.done');
  return (
    <div className="flex flex-col gap-4 border-t px-5 pt-4 pb-5">
      <p className="max-w-prose text-sm">{tx('adguardhome', 'setup.intro')}</p>
      <div className="flex items-start justify-between gap-4 border-t pt-4">
        <div className="flex min-w-0 flex-col gap-0.5">
          <Label htmlFor="agh-setup-router-login">{tx('adguardhome', 'signIn.switch')}</Label>
          <p className="max-w-prose text-xs text-muted-foreground">
            {routerLogin ? tx('adguardhome', 'setup.routerLogin.on') : tx('adguardhome', 'setup.routerLogin.off')}
          </p>
        </div>
        <Switch
          id="agh-setup-router-login"
          checked={routerLogin}
          disabled={busy !== undefined}
          onCheckedChange={setRouterLogin}
        />
      </div>
      {routerLogin ? (
        <>
          <RouterPasswordNote />
          <div className="flex justify-end">
            <Button
              disabled={busy !== undefined}
              onClick={() => {
                run('setup', () => setupAdGuard({ routerLogin: true }), doneNote);
              }}
            >
              {busy?.what === 'setup' && <LoaderCircleIcon className="animate-spin" />}
              {tx('adguardhome', 'setup.turnOn')}
            </Button>
          </div>
        </>
      ) : (
        <div className="border-t">
          <CredentialsForm
            initialUser="admin"
            submitLabel={tx('adguardhome', 'setup.turnOn')}
            busy={busy?.what === 'setup'}
            onSubmit={(c) => {
              run('setup', () => setupAdGuard({ routerLogin: false, user: c.user, password: c.password }), doneNote);
            }}
          />
        </div>
      )}
    </div>
  );
}

/** What it's doing now, in one line over the state's sentence. */
function headline(s: AdGuardStatus): string {
  if (s.mode === 'ap') return tx('adguardhome', 'headline.ap');
  if (s.configured !== true) return tx('adguardhome', 'headline.notSetUp');
  if (s.enabled !== true) return tx('adguardhome', 'headline.unfiltered');
  const share = blockedShare(s.stats);
  switch (s.state ?? 'starting') {
    case 'active':
      return share === undefined ? tx('adguardhome', 'headline.filtering') : tx('adguardhome', 'headline.blocking', { share });
    case 'starting':
      return tx('adguardhome', 'headline.starting');
    case 'fallback':
      return tx('adguardhome', 'headline.fallback');
    case 'blocking':
      return tx('adguardhome', 'headline.failing');
    case 'off':
      return tx('adguardhome', 'headline.unfiltered');
  }
}

function Answer({
  s,
  around,
  busy,
  run,
}: {
  s: AdGuardStatus;
  around: Around | undefined;
  busy: Busy;
  run: (what: string, fn: () => Promise<unknown>, done?: string) => void;
}): ReactElement {
  const state = describeState(s);
  const ap = s.mode === 'ap';
  const on = s.enabled === true;
  const configured = s.configured === true;
  const share = blockedShare(s.stats);
  const stats = s.stats ?? undefined;
  const routerLogin = s.router_login === true;
  const target = s.url === undefined ? undefined : adGuardOpenTarget(s.url, window.location.hostname);
  // this page opened at another address than AdGuard Home's (Remote access's, IPv6): where it should be instead
  const offHost = routerLogin && target !== undefined && !target.sameHost && target.host !== '' ? target.host : undefined;
  const openWithRouterLogin = (): void => {
    if (target === undefined) return;
    // Open the tab synchronously inside the click so browsers don't block it as a popup.
    const tab = window.open('', '_blank');
    if (tab !== null) tab.opener = null;
    run('open', async () => {
      try {
        await openAdGuard();
        if (tab !== null) tab.location.replace(target.url);
        else window.location.assign(target.url);
      } catch (err) {
        tab?.close();
        throw err;
      }
    });
  };
  return (
    <Card className="gap-0 py-0">
      <div className="flex flex-col gap-3 p-5">
        <div className="flex items-center justify-between gap-4">
          <Badge variant={BADGE[state.tone]}>{state.label}</Badge>
          {configured && !ap && (
            <Switch
              aria-label={tx('adguardhome', 'answer.switch')}
              checked={on}
              disabled={busy !== undefined}
              onCheckedChange={(v) => {
                run('enable', () => enableAdGuard(v));
              }}
            />
          )}
        </div>
        <div className="flex min-w-0 flex-col gap-1">
          <h2 className="text-lg font-semibold tracking-tight">{headline(s)}</h2>
          <p className="max-w-prose text-sm text-muted-foreground">{state.text}</p>
        </div>
        {configured && !ap && !on && <p className="max-w-prose text-sm">{tx('adguardhome', 'answer.offNote')}</p>}
      </div>
      {configured && !ap && on && (
        <dl className="grid grid-cols-2 gap-x-6 gap-y-4 border-t px-5 py-4 sm:grid-cols-4">
          <Stat label={tx('adguardhome', 'page.lookupsLastHours', { value: String(stats?.hours ?? 24) })}>
            {stats === undefined ? '–' : formatNumber(stats.queries)}
          </Stat>
          <Stat label={tx('adguardhome', 'insights.blocked')}>
            {stats === undefined ? '–' : `${formatNumber(stats.blocked)}${share === undefined ? '' : ` (${share})`}`}
          </Stat>
          <Stat label={tx('adguardhome', 'answer.stat.memory')}>
            {s.memory_kb === null || s.memory_kb === undefined ? '–' : formatBytes(s.memory_kb * 1024)}
          </Stat>
          <Stat label={tx('adguardhome', 'answer.stat.version')}>{versionLabel(s.version)}</Stat>
        </dl>
      )}
      {configured && !ap && (
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2 border-t px-5 py-4">
          {on && s.running === true ? (
            routerLogin ? (
              offHost !== undefined ? (
                // the sign-in cookie can't reach AdGuard Home from this address: this page at the home address can
                <Button asChild>
                  <a href={`http://${offHost}/${href('adguardhome')}`}>
                    <T ns="adguardhome" k="page.openThisPageAt" values={{ offHost }} />
                  </a>
                </Button>
              ) : (
                <Button disabled={busy !== undefined} onClick={openWithRouterLogin}>
                  {busy?.what === 'open' ? <LoaderCircleIcon className="animate-spin" /> : null}
                  {tx('adguardhome', 'answer.open')} <ExternalLinkIcon />
                </Button>
              )
            ) : (
              <Button asChild>
                <a href={s.url} target="_blank" rel="noreferrer">
                  {tx('adguardhome', 'answer.open')} <ExternalLinkIcon />
                </a>
              </Button>
            )
          ) : (
            // nothing answers there while it's off or not running
            <Button disabled>
              {tx('adguardhome', 'answer.open')} <ExternalLinkIcon />
            </Button>
          )}
          <p className="min-w-0 text-sm text-muted-foreground">
            {tx('adguardhome', 'page.itsListsAndRulesAreSetThere')}{' '}
            <span className="font-mono text-xs whitespace-nowrap text-foreground">{s.url}</span>
            {tx('adguardhome', 'page.fromYourHomeNetwork')}
            {around?.remoteAdmin === true ? tx('adguardhome', 'page.andRemoteAccess') : ''}.{' '}
            {routerLogin ? (
              <>
                {offHost === undefined ? (
                  tx('adguardhome', 'answer.signIn.here')
                ) : (
                  <>
                    {tx('adguardhome', 'page.openedFromHereItsSignInCant')}{' '}
                    <span className="font-mono text-xs text-foreground">{'http://' + offHost + '/'}</span>{' '}
                    {tx('adguardhome', 'page.signingInThereThenOpenAdGuardHome')}
                  </>
                )}
              </>
            ) : (
              <>
                {tx('adguardhome', 'page.signInAs')} {s.user ?? tx('adguardhome', 'page.yourUser')}.
              </>
            )}
          </p>
        </div>
      )}
      {!configured && !ap && <SetupSection defaultRouterLogin={s.router_login ?? true} busy={busy} run={run} />}
    </Card>
  );
}

export function AdGuardHomePage(): ReactElement {
  const { data: s, error, loading, refresh } = useLive(adguardQueries.status());
  const around = useQuery(adguardQueries.around()).data;
  const [busy, setBusy] = useState<Busy>();
  const [toast, setToast] = useState<ApplyState>({ phase: 'idle' });
  // every write, AdGuard Home's own sign-in included: the status is asked again once it went through
  const write = useAdGuardWrite();

  const run = (what: string, fn: () => Promise<unknown>, done?: string): void => {
    setBusy({ what });
    setToast({ phase: 'idle' });
    write.mutateAsync(fn).then(
      () => {
        setBusy(undefined);
        if (done !== undefined) setToast({ phase: 'done', nothingChanged: false, note: done });
      },
      (err: unknown) => {
        setBusy(undefined);
        setToast({ phase: 'failed', message: errorMessage(err) });
        refresh();
      },
    );
  };

  const header = <PageHeader title="AdGuard Home" description={tx('adguardhome', 'header.description')} />;
  if (s === undefined) {
    return (
      <>
        {header}
        {error !== undefined && !loading ? <LoadError error={error} retry={refresh} /> : <FormSkeleton />}
      </>
    );
  }
  if (!s.installed) {
    return (
      <>
        {header}
        <Alert>
          <PackageIcon />
          <AlertTitle>{tx('adguardhome', 'notInstalled.title')}</AlertTitle>
          <AlertDescription>
            <p>{tx('adguardhome', 'notInstalled.body')}</p>
            <div className="mt-2 flex flex-wrap gap-2">
              <Button size="sm" asChild>
                <Link {...pageLink('upgrade')}>
                  {tx('adguardhome', 'notInstalled.upgrade')} <ChevronRightIcon />
                </Link>
              </Button>
              <Button size="sm" variant="outline" asChild>
                <Link {...pageLink('dns')}>
                  {tx('adguardhome', 'notInstalled.dns')} <ChevronRightIcon />
                </Link>
              </Button>
            </div>
          </AlertDescription>
        </Alert>
      </>
    );
  }

  const broken = (s.settings ?? []).filter((x) => x.breaks);
  const notes = (s.settings ?? []).filter((x) => !x.breaks);
  const ap = s.mode === 'ap';
  const on = s.enabled === true;
  const rows = networkRows(s.networks, around?.guestLabel ?? (() => undefined));
  const installed = s.version ?? '';
  const version = /^([0-9][0-9a-z.]*)-r/.exec(installed)?.[1];
  const source = packageSource('adguardhome', installed);
  const repair = (
    <Button
      size="sm"
      variant="outline"
      className="mt-2 w-fit"
      disabled={busy !== undefined}
      onClick={() => {
        run('repair', repairAdGuard, tx('adguardhome', 'repair.done'));
      }}
    >
      <T
        ns="adguardhome"
        k="dashboardNote.putBack"
        values={{ value: busy?.what === 'repair' ? <LoaderCircleIcon className="animate-spin" /> : <WrenchIcon /> }}
      />
    </Button>
  );

  return (
    <>
      {header}
      <div className="flex flex-col gap-4">
        <ApplyStatus state={toast} />
        <Answer s={s} around={around} busy={busy} run={run} />
        {ap && (
          <Alert variant="info">
            <InfoIcon />
            <AlertTitle>{tx('adguardhome', 'headline.ap')}</AlertTitle>
            <AlertDescription>
              <p>{tx('adguardhome', 'ap.body')}</p>
              <Link {...pageLink('mode')} className={`mt-1 inline-flex items-center gap-0.5 ${link}`}>
                {tx('adguardhome', 'ap.link')} <ChevronRightIcon className="size-4" />
              </Link>
            </AlertDescription>
          </Alert>
        )}
        {!ap && on && s.state === 'fallback' && (
          <Problem
            title={
              s.reason === 'stopped'
                ? tx('adguardhome', 'fallbackProblem.title.stopped')
                : tx('adguardhome', 'fallbackProblem.title.notAnswering')
            }
          >
            {tx('adguardhome', 'page.yourDevicesStillGetAnswersFromThe')}
            {s.reason === 'stopped' ? tx('adguardhome', 'page.andStartsItAgainEveryFewMinutes') : ''}
            {tx('adguardhome', 'page.itsMessagesAreOnThe')}{' '}
            <Link {...pageLink('logs')} className={link}>
              {tx('adguardhome', 'page.logsPage')}
            </Link>
            .
          </Problem>
        )}
        {!ap && on && s.state === 'blocking' && (
          <Problem
            title={
              s.reason === 'stopped'
                ? tx('adguardhome', 'blockingProblem.title.stopped')
                : tx('adguardhome', 'blockingProblem.title.notAnswering')
            }
          >
            {tx('adguardhome', 'page.nothingGetsThroughUnfilteredTheirLookupsKeep')}
            {s.reason === 'stopped' ? tx('adguardhome', 'page.whichIsStartedAgainEvery30Seconds') : ''}
            {tx('adguardhome', 'page.andWorkAgainOnceItAnswersTo')}{' '}
            <Link {...pageLink('logs')} className={link}>
              {tx('adguardhome', 'page.logsPage')}
            </Link>
            .
          </Problem>
        )}
        {!ap && on && broken.length > 0 && (
          <Problem title={tx('adguardhome', 'broken.title')} action={repair}>
            <ul className="mt-1 list-disc pl-4">
              {broken.map((b) => (
                <li key={b.key}>{b.what}</li>
              ))}
            </ul>
          </Problem>
        )}
        {!ap && on && broken.length === 0 && notes.length > 0 && (
          <Alert variant="info">
            <InfoIcon />
            <AlertTitle>{tx('adguardhome', 'notes.title')}</AlertTitle>
            <AlertDescription>
              <ul className="mt-1 list-disc pl-4">
                {notes.map((b) => (
                  <li key={b.key}>{b.what}</li>
                ))}
              </ul>
              {repair}
            </AlertDescription>
          </Alert>
        )}
        {!ap && on && around?.ownServer === true && (
          <Problem title={tx('adguardhome', 'ownServer.title')}>
            {tx('adguardhome', 'ownServer.body')}{' '}
            <Link {...pageLink('dns')} className={link}>
              {tx('adguardhome', 'notInstalled.dns')}
            </Link>
          </Problem>
        )}

        {/* what it's seeing: read once a minute, only while it's on and answering */}
        {s.configured === true && !ap && on && s.running === true && <InsightsCard />}

        {s.configured === true && !ap && <FallbackCard s={s} busy={busy} run={run} />}

        {s.configured === true && (
          <div className="grid items-start gap-4 xl:grid-cols-2">
            <SignInCard s={s} busy={busy} run={run} />
            <PackageUpdatesCard
              name="adguardhome"
              title={tx('adguardhome', 'updates.title')}
              notes={tx('adguardhome', 'page.notes')}
              installing={tx('adguardhome', 'page.installing')}
              backNote={tx('adguardhome', 'page.backNote')}
              onInstalled={refresh}
            />
          </div>
        )}

        <Card>
          <CardHeading title={tx('adguardhome', 'around.title')} description={tx('adguardhome', 'around.description')} />
          <CardContent className="flex flex-col gap-4">
            <ul className="flex max-w-4xl list-disc flex-col gap-2 pl-4 text-sm text-muted-foreground">
              <li>
                {tx('adguardhome', 'page.yourDevicesKeepAskingTheRouterIts')}{' '}
                <Link {...pageLink('dns')} className={link}>
                  {tx('adguardhome', 'notInstalled.dns')}
                </Link>
                {tx('adguardhome', 'page.sServersCacheAndRebindingProtectionChange')}
              </li>
              <li>{tx('adguardhome', 'around.names')}</li>
              <li>
                {tx('adguardhome', 'page.adGuardHomeKnowsDevicesByAddressTo')}{' '}
                <Link {...pageLink('clients')} className={link}>
                  {tx('adguardhome', 'page.clientsPage')}
                </Link>
                {tx('adguardhome', 'page.orAWholeNetworkItsRulesBy')}
              </li>
            </ul>
            {rows.length > 0 && (
              <div className="flex max-w-2xl flex-col border-y">
                {rows.map((r) => (
                  // the subnets wrap rather than being cut short on a phone
                  <div
                    key={r.label}
                    className="flex flex-col gap-0.5 border-b py-2.5 text-sm last:border-b-0 sm:flex-row sm:items-baseline sm:justify-between sm:gap-4"
                  >
                    <span className="shrink-0 text-muted-foreground">{r.label}</span>
                    <span className="min-w-0 font-mono text-xs break-all sm:text-right">{r.subnets.join(', ')}</span>
                  </div>
                ))}
              </div>
            )}
            <p className="max-w-4xl text-xs text-muted-foreground">{tx('adguardhome', 'around.remote')}</p>
          </CardContent>
          <div className="flex flex-col gap-2 border-t px-5 pt-4 text-sm text-muted-foreground">
            <h3 className="font-medium text-foreground">{tx('adguardhome', 'license.title')}</h3>
            <p className="max-w-4xl">{tx('adguardhome', 'page.adGuardHomeIsFreeSoftwareUnderThe')}</p>
            <div className="flex flex-wrap gap-x-4 gap-y-1">
              <a href={s.licenses?.license} target="_blank" rel="noreferrer" className={link}>
                {tx('adguardhome', 'license.link')}
              </a>
              {s.licenses?.notices !== null && s.licenses?.notices !== undefined && s.licenses.notices !== '' && (
                <a href={s.licenses.notices} target="_blank" rel="noreferrer" className={link}>
                  {tx('adguardhome', 'license.notices')}
                </a>
              )}
              {version !== undefined && (
                <a
                  href={`https://github.com/AdguardTeam/AdGuardHome/tree/v${version}`}
                  target="_blank"
                  rel="noreferrer"
                  className={link}
                >
                  <T ns="adguardhome" k="license.source" values={{ version }} />
                </a>
              )}
              {source !== undefined && (
                <a href={source} target="_blank" rel="noreferrer" className={link}>
                  <T ns="adguardhome" k="page.milkFlintsPackage" values={{ version: installed }} />
                </a>
              )}
            </div>
          </div>
        </Card>
      </div>
    </>
  );
}
