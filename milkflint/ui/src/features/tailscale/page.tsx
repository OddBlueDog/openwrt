import { tx } from '@/i18n/core';
// Tailscale: the router in a private network of one's own devices. Until
// it's signed in the page is one card, how to do that. After that it opens
// on the answer (connected or not, and what needs doing), then the blocks:
// each a thing people use Tailscale for, a switch with its few settings,
// saved together. Below them the tailnet's devices, a check of the
// connection and the rarely changed settings.
import { useSuspenseQuery } from '@tanstack/react-query';
import { PackageXIcon, WrenchIcon } from 'lucide-react';
import { type ReactElement, useMemo, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { PageHeader } from '@/components/layout/page-header';
import { PageBoundary } from '@/components/page-boundary';
import { LoadError } from '@/components/page-states';
import { SaveArea } from '@/components/save-area';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { useApply } from '@/hooks/use-apply';
import { formErrors } from '@/lib/form/errors';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { useLive } from '@/lib/query/use-live';
import { errorMessage } from '@/lib/utils';
import { Board } from './board';
import type { LoginChoice } from './api';
import { consequences, drift, nextStep, overTailnet, shutsOut, toChanges } from './build';
import { DevicesCard } from './devices';
import { formSchema, type TailscaleForm } from './model';
import { CheckCard, MoreCard } from './more';
import { tailscaleQueries, useLogin } from './queries';
import type { PartProps } from './settings/part';
import { ConnectCard, type ConnectChoice, SignInCard } from './sign-in';
import { StatusCard } from './status-card';
import { SummaryCard } from './summary-card';

export function TailscalePage(): ReactElement {
  return (
    <>
      <PageHeader
        title={tx('menu', 'page.tailscale.title')}
        description={tx('tailscale', 'page.yourDevicesWhereverTheyAreInOne')}
      />
      <PageBoundary>
        <Tailscale />
      </PageBoundary>
    </>
  );
}

function NotInstalled(): ReactElement {
  return (
    <Alert>
      <PackageXIcon />
      <AlertTitle>{tx('tailscale', 'page.tailscaleIsntInThisFirmware')}</AlertTitle>
      <AlertDescription>{tx('tailscale', 'page.milkFlintsOwnImagesHaveItInAn')}</AlertDescription>
    </Alert>
  );
}

function Tailscale(): ReactElement {
  const { data } = useSuspenseQuery(tailscaleQueries.settings());
  const live = useLive(tailscaleQueries.status());
  const status = live.data;
  const asked = status?.sign_in === true;
  const page = useLive(tailscaleQueries.link(asked));
  const { state, apply } = useApply();
  const login = useLogin();
  // the link that's waiting, put aside: another way to sign in, or not now
  const [aside, setAside] = useState(false);

  const saved = data.form;
  const schema = useMemo(() => formSchema(data), [data]);
  const settings = useSettingsForm({
    schema,
    saved,
    onSave: (values) => apply(toChanges(values, data), { note: nextStep(values, data) ?? '' }),
  });
  const form = useFormValues(settings.form);
  const set = (change: Partial<TailscaleForm>): void => {
    for (const key of Object.keys(change) as (keyof TailscaleForm)[]) {
      const value = change[key];
      if (value !== undefined) settings.form.setFieldValue(key, value);
    }
  };

  const signIn = (choice: LoginChoice): void => {
    login.mutate(choice, {
      onSuccess: () => {
        setAside(false);
      },
    });
  };
  const connect = async ({ authKey, loginServer, hostname }: ConnectChoice): Promise<void> => {
    const end = await apply(toChanges({ ...saved, enabled: true, loginServer, hostname }, data));
    if (end.phase !== 'done') return;
    signIn(authKey === undefined ? {} : { authKey });
  };

  if (status?.installed === false) return <NotInstalled />;
  if (status === undefined && live.error !== undefined) return <LoadError error={live.error} retry={live.refresh} />;

  const applying = state.phase === 'applying';
  const turnOff = (): void => {
    void apply(toChanges({ ...saved, enabled: false }, data));
  };
  const link = asked ? (page.data ?? undefined) : undefined;
  // from asking for a page to open until there is one
  const signingIn = login.isPending || (asked && page.loading);
  const signedOut = !data.setUp || (saved.enabled && status?.state === 'needs_login' && status.me === null);
  // a new key for a router that's connected has a link as well: shown to whoever just asked for one
  const renewal = status?.state === 'running' && link === login.data;
  const waiting = saved.enabled && link !== undefined && !aside && (status?.state === 'needs_login' || renewal);

  if (waiting)
    return (
      <>
        <ApplyStatus state={state} />
        <SignInCard
          url={link}
          known={status.me !== null}
          renewing={signingIn}
          onNewLink={() => {
            signIn({ renew: true });
          }}
          onAside={() => {
            setAside(true);
          }}
          onOff={turnOff}
          turningOff={applying}
        />
      </>
    );
  if (signedOut)
    return (
      <>
        <ApplyStatus state={state} />
        <ConnectCard
          data={data}
          byHand={status?.by_hand === true}
          busy={
            applying
              ? tx('tailscale', 'page.turningTailscaleOn')
              : signingIn
                ? tx('tailscale', 'page.askingTailscaleForASignInPage')
                : undefined
          }
          error={login.isError ? errorMessage(login.error) : undefined}
          onConnect={(choice) => void connect(choice)}
          onOff={saved.enabled ? turnOff : undefined}
        />
      </>
    );

  const errors = settings.dirty || settings.invalid ? formErrors(schema, form) : {};
  const part: PartProps = { form, data, status, errors, set };
  const fix = settings.dirty || applying ? [] : drift(data);
  const cutOff = overTailnet(window.location.hostname, status) && shutsOut(form, saved);
  // when the status was read: what's said of the past is as of then
  const now = live.at ?? 0;
  return (
    <div className="flex flex-col gap-4">
      <ApplyStatus state={state} />
      <StatusCard
        status={status}
        saved={saved}
        on={form.enabled}
        now={now}
        renewing={signingIn}
        onPower={(enabled) => {
          set({ enabled });
        }}
        onSignIn={() => {
          signIn(status?.state === 'stopped' ? {} : { renew: true });
        }}
      />
      {login.isError && (
        <Alert variant="destructive" role="alert">
          <AlertTitle>{tx('tailscale', 'page.theRouterIsntSignedIn')}</AlertTitle>
          <AlertDescription>{errorMessage(login.error)}</AlertDescription>
        </Alert>
      )}
      {fix.length > 0 && (
        <Alert variant="warning">
          <WrenchIcon />
          <AlertTitle>{tx('tailscale', 'page.somethingTailscaleNeedsWasChangedElsewhere')}</AlertTitle>
          <AlertDescription>
            <p>{tx('tailscale', 'page.itsFirewallRoutingOrDNSSettingsArent')}</p>
            <Button variant="outline" size="sm" onClick={() => void apply(fix)}>
              {tx('tailscale', 'page.putThemBack')}
            </Button>
          </AlertDescription>
        </Alert>
      )}
      <Board {...part} />
      {status?.state === 'running' && (
        <>
          <DevicesCard status={status} now={now} />
          <CheckCard />
        </>
      )}
      <SummaryCard form={form} data={data} dirty={settings.dirty} />
      <MoreCard {...part} busy={applying} />
      <SaveArea
        visible={settings.dirty}
        busy={applying}
        invalid={settings.dirty && settings.invalid}
        warnings={consequences(form, data)}
        warningTitle={tx('tailscale', 'page.whatThisChanges')}
        confirm={
          cutOff
            ? {
                title: tx('tailscale', 'page.youreHereThroughTailscale'),
                description: tx('tailscale', 'page.afterThisThePageCantBeReached'),
                action: tx('tailscale', 'page.saveAnyway'),
              }
            : undefined
        }
        onSave={settings.save}
        onRevert={settings.discard}
      />
    </div>
  );
}
