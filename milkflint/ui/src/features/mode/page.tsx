import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// Operating mode: MilkFlint as the main router, or as an access point on
// another router's network. It opens on how it runs now and whether that's
// working, then the two modes to pick from with their diagrams; picking the
// other shows what the switch changes and the button that starts it (the
// router does it in the background, and goes back by itself if the new mode
// doesn't work). In access point mode the bridge fast path can be turned on.
import {
  CableIcon,
  CheckCircle2Icon,
  LaptopIcon,
  LoaderCircleIcon,
  NetworkIcon,
  RadioTowerIcon,
  RouterIcon,
  ServerOffIcon,
  TriangleAlertIcon,
  Undo2Icon,
  WifiIcon,
} from 'lucide-react';
import { useQueryClient } from '@tanstack/react-query';
import { ifaceAddress } from '@/lib/api/network';
import { useQuery } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { type ReactElement, useCallback, useEffect, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { SelectField, TextField } from '@/components/form';
import { PageHeader } from '@/components/layout/page-header';
import { FormSkeleton, LoadError } from '@/components/page-states';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardFooter } from '@/components/ui/card';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { useApply } from '@/hooks/use-apply';
import { formErrors } from '@/lib/form/errors';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { useLive } from '@/lib/query/use-live';
import { pageLink } from '@/lib/router';
import { refreshRouterMode, type RouterMode } from '@/lib/router-mode';
import { routerUrl } from '@/lib/router-url';
import { errorMessage } from '@/lib/utils';
import { Answer, AnswerCell, ChoiceCards, Figure, GoLink } from '@/components/page-kit';
import { MoreSettings } from '@/components/more-settings';
import { bridgeOffloadChange, type LastSwitch, type ModeStatus } from './api';
import {
  addressText,
  type ApForm,
  apAddress,
  apFormSchema,
  firstSteps,
  initialForm,
  modeName,
  netmaskOf,
  prefixes,
  toRequest,
} from './model';
import { FOLLOW_MS, modeQueries, useSwitchMode } from './queries';
import { BridgeField, ChangeItem, ModeChoice } from './parts';

// a failed switch is worth a word on the page for this long afterwards
const RECENT_S = 15 * 60;

/** How MilkFlint runs now, and whether that's working: the page's answer. */
function ModeAnswer({ status }: { status: ModeStatus }): ReactElement {
  const now = status.lan_now;
  if (status.mode === 'ap') {
    const up = now?.up === true;
    return (
      <Answer columns={3}>
        <AnswerCell title={tx('mode', 'answer.modeNow')} value={<Figure>{tx('mode', 'choice.ap.title')}</Figure>}>
          {status.handmade === true ? tx('mode', 'answer.ap.handmade') : tx('mode', 'answer.ap.text')}
        </AnswerCell>
        <AnswerCell
          title={tx('mode', 'answer.ap.network')}
          value={
            up ? (
              <Badge variant="success">{tx('mode', 'answer.connected')}</Badge>
            ) : (
              <Badge variant="destructive">{tx('mode', 'answer.notConnected')}</Badge>
            )
          }
        >
          {addressText(now) === undefined ? (
            tx('mode', 'answer.ap.waiting')
          ) : (
            <>
              {tx('mode', 'page.at')} <span className="font-mono text-foreground">{addressText(now)}</span>
              {status.lan.proto === 'dhcp' ? tx('mode', 'page.fromYourMainRouter') : tx('mode', 'page.aFixedAddress')}
            </>
          )}
        </AnswerCell>
        <AnswerCell
          title={tx('mode', 'choice.path.mainRouter')}
          value={<Figure>{now?.gateway ?? status.lan.gateway ?? '—'}</Figure>}
        >
          <GoLink to={pageLink('lan')}>{tx('mode', 'page.addressAndDHCPSettings')}</GoLink>
        </AnswerCell>
      </Answer>
    );
  }
  const wan = status.uplink;
  const lanAddress = now?.ipaddr ?? status.lan.ipaddr;
  return (
    <Answer columns={3}>
      <AnswerCell title={tx('mode', 'answer.modeNow')} value={<Figure>{tx('mode', 'choice.router.title')}</Figure>}>
        {tx('mode', 'answer.router.text')}
      </AnswerCell>
      <AnswerCell
        title={tx('mode', 'answer.router.wan')}
        value={
          wan?.up === true ? (
            <Badge variant="success">{tx('mode', 'answer.connected')}</Badge>
          ) : (
            <Badge variant="destructive">{tx('mode', 'answer.notConnected')}</Badge>
          )
        }
        action={<GoLink to={pageLink('internet')}>{tx('mode', 'choice.path.internet')}</GoLink>}
      >
        {addressText(wan) === undefined ? (
          tx('mode', 'answer.router.noAddress')
        ) : (
          <>
            {tx('mode', 'page.at')} <span className="font-mono text-foreground">{addressText(wan)}</span>
            {wan?.gateway !== undefined && wan.gateway !== null && (
              <>
                {tx('mode', 'page.via')} <span className="font-mono text-foreground">{wan.gateway}</span>
              </>
            )}
            .
          </>
        )}
      </AnswerCell>
      <AnswerCell
        title={tx('mode', 'answer.router.address')}
        value={<Figure>{lanAddress ?? '—'}</Figure>}
        action={<GoLink to={pageLink('lan')}>{tx('mode', 'page.lANDHCP')}</GoLink>}
      >
        {tx('mode', 'answer.router.addressText')}
      </AnswerCell>
    </Answer>
  );
}

/** Router mode, access point picked: its address on the main router's network, what changes, and the switch. */
function ToAccessPoint({
  status,
  busy,
  onSwitch,
}: {
  status: ModeStatus;
  busy: boolean;
  onSwitch: (form: ApForm) => void;
}): ReactElement {
  // where it starts: kept as it was first drawn, so a status read meanwhile doesn't move it
  const editing = status.mode === 'ap';
  const [start] = useState((): ApForm => {
    const initial = initialForm(
      editing ? status.lan_now : status.uplink,
      status.bridge_offload && status.bridge_offload_available,
    );
    if (!editing) return initial;
    const lan = status.lan;
    const fixed = ifaceAddress(lan.ipaddr ?? undefined, lan.netmask ?? undefined);
    return {
      ...initial,
      proto: lan.proto === 'static' ? 'static' : 'dhcp',
      ipaddr: fixed?.ip ?? status.lan_now?.ipaddr ?? '',
      prefix: String(fixed?.prefix ?? initial.prefix),
      gateway: lan.gateway ?? initial.gateway,
      dns: lan.dns.join(' '),
    };
  });
  const settings = useSettingsForm({ schema: apFormSchema, saved: start, onSave: onSwitch });
  const { form: fields } = settings;
  const form = useFormValues(fields);
  // the checks as they stand: the switch stays off until they pass
  const valid = Object.keys(formErrors(apFormSchema, form)).length === 0;
  const port = status.wan_port ?? 'WAN';
  const network = !editing && status.uplink?.up === true ? addressText(status.uplink) : undefined;
  return (
    <Card>
      <CardHeading
        title={editing ? tx('mode', 'page.accessPointAddress') : tx('mode', 'toAp.title')}
        description={editing ? tx('mode', 'page.changeHowYouReachMilkFlintIfThe') : tx('mode', 'toAp.description')}
      />
      <CardContent className="flex flex-col gap-6">
        <section aria-labelledby="ap-address" className="flex flex-col gap-3">
          <div className="flex flex-col gap-1">
            <h3 id="ap-address" className="text-sm font-medium">
              {editing ? tx('mode', 'page.managementAddress') : tx('mode', 'toAp.address.title')}
            </h3>
            <p className="text-xs text-muted-foreground">
              {tx('mode', 'toAp.address.help')}
              {network !== undefined && (
                <>
                  {' '}
                  {tx('mode', 'page.theWANPortIsOnYourMain')} <span className="font-mono text-foreground">{network}</span>
                  {status.uplink?.gateway !== undefined && status.uplink.gateway !== null && (
                    <>
                      {tx('mode', 'page.withTheRouterAt')}{' '}
                      <span className="font-mono text-foreground">{status.uplink.gateway}</span>
                    </>
                  )}
                  .
                </>
              )}
            </p>
          </div>
          <ChoiceCards
            label={tx('mode', 'answer.router.address')}
            columns={2}
            value={form.proto}
            disabled={busy}
            onChange={(v) => {
              fields.setFieldValue('proto', v);
            }}
            options={[
              {
                value: 'dhcp',
                label: tx('mode', 'toAp.address.dhcp.label'),
                hint: tx('mode', 'toAp.address.dhcp.hint'),
              },
              {
                value: 'static',
                label: tx('mode', 'toAp.address.static.label'),
                hint: tx('mode', 'toAp.address.static.hint'),
              },
            ]}
          />
          {form.proto === 'static' && (
            <div className="divide-y">
              <fields.Field name="ipaddr">
                {(field) => (
                  <TextField
                    field={field}
                    id="ap-ipaddr"
                    label={tx('mode', 'toAp.ipaddr.label')}
                    className="font-mono"
                    placeholder="192.168.0.2"
                    trim
                  />
                )}
              </fields.Field>
              <fields.Field name="prefix">
                {(field) => (
                  <SelectField
                    field={field}
                    id="ap-prefix"
                    label={tx('mode', 'toAp.prefix.label')}
                    options={[
                      ...prefixes.map((p) => ({ value: p, label: `/${p} · ${netmaskOf(Number(p))}` })),
                      ...((prefixes as readonly string[]).includes(form.prefix)
                        ? []
                        : [{ value: form.prefix, label: `/${form.prefix}` }]),
                    ]}
                  />
                )}
              </fields.Field>
              <fields.Field name="gateway">
                {(field) => (
                  <TextField
                    field={field}
                    id="ap-gateway"
                    label={tx('mode', 'choice.path.mainRouter')}
                    hint={tx('mode', 'toAp.gateway.hint')}
                    className="font-mono"
                    placeholder="192.168.0.1"
                    trim
                  />
                )}
              </fields.Field>
              <fields.Field name="dns">
                {(field) => (
                  <TextField
                    field={field}
                    id="ap-dns"
                    label={tx('mode', 'toAp.dns.label')}
                    hint={tx('mode', 'toAp.dns.hint')}
                    className="font-mono"
                    placeholder={form.gateway === '' ? '192.168.0.1' : form.gateway}
                  />
                )}
              </fields.Field>
            </div>
          )}
        </section>
        {!editing && (
          <>
            <section aria-labelledby="ap-changes" className="flex flex-col gap-1">
              <h3 id="ap-changes" className="text-sm font-medium">
                {tx('mode', 'changes.title')}
              </h3>
              <ul className="divide-y">
                <ChangeItem icon={CableIcon}>
                  {tx('mode', 'page.theWANPort')}
                  <span className="font-mono">{port}</span>
                  {tx('mode', 'page.becomesOneMoreLANPortPlugYour')}
                </ChangeItem>
                <ChangeItem icon={ServerOffIcon}>{tx('mode', 'toAp.changes.dhcp')}</ChangeItem>
                <ChangeItem icon={RouterIcon}>{tx('mode', 'page.smartQueueTrafficPrioritiesUPnPAndGuest')}</ChangeItem>
                <ChangeItem icon={WifiIcon}>{tx('mode', 'toAp.changes.wifi')}</ChangeItem>
                <ChangeItem icon={Undo2Icon}>{tx('mode', 'toAp.changes.revert')}</ChangeItem>
              </ul>
            </section>
            <div className="-mt-3">
              <MoreSettings
                summary={form.bridgeOffload && status.bridge_offload_available ? tx('mode', 'toAp.moreSummary') : undefined}
              >
                <BridgeField
                  checked={form.bridgeOffload}
                  available={status.bridge_offload_available}
                  disabled={busy}
                  onChange={(on) => {
                    fields.setFieldValue('bridgeOffload', on);
                  }}
                />
              </MoreSettings>
            </div>
          </>
        )}
      </CardContent>
      <CardFooter className="flex-wrap gap-x-4 gap-y-2">
        <Button disabled={busy || !valid || (editing && !settings.dirty)} onClick={settings.save}>
          <RadioTowerIcon />
          {editing ? tx('mode', 'page.changeAddress') : tx('mode', 'toAp.title')}
        </Button>
        <p className="text-xs text-muted-foreground">{tx('mode', 'page.youllConfirmBeforeTheConnectionChanges')}</p>
      </CardFooter>
    </Card>
  );
}

/** Access point mode, router picked: what comes back, and the switch. */
function ToRouter({ status, busy, onSwitch }: { status: ModeStatus; busy: boolean; onSwitch: () => void }): ReactElement {
  const address = status.router_address ?? '192.168.1.1';
  const handmade = status.handmade === true;
  return (
    <Card>
      <CardHeading
        title={handmade ? tx('mode', 'toRouter.title') : tx('mode', 'toRouter.titleBack')}
        status={handmade ? tx('mode', 'toRouter.statusHandmade') : tx('mode', 'toRouter.status')}
      />
      <CardContent className="flex flex-col gap-5">
        <section aria-labelledby="router-changes" className="flex flex-col gap-1">
          <h3 id="router-changes" className="text-sm font-medium">
            {tx('mode', 'changes.title')}
          </h3>
          <ul className="divide-y">
            <ChangeItem icon={NetworkIcon}>
              {handmade ? tx('mode', 'page.itsOwnNetwork') : tx('mode', 'page.itsOwnNetworkAgain')}
              {tx('mode', 'page.at2')} <span className="font-mono">{routerUrl(address)}</span>
              {tx('mode', 'page.withItsDHCPServer')}
              {handmade ? tx('mode', 'page.itsFirewallAndIPv6SettingsTurnedOn') : ''}.
            </ChangeItem>
            <ChangeItem icon={CableIcon}>{tx('mode', 'toRouter.changes.wan')}</ChangeItem>
            <ChangeItem icon={RouterIcon}>
              {handmade
                ? tx('mode', 'toRouter.changes.featuresHandmade')
                : tx('mode', 'page.smartQueueTrafficPrioritiesUPnPAndGuest2')}
            </ChangeItem>
            <ChangeItem icon={LaptopIcon}>{tx('mode', 'toRouter.changes.reach')}</ChangeItem>
          </ul>
        </section>
      </CardContent>
      <CardFooter className="flex-wrap gap-x-4 gap-y-2">
        <Button disabled={busy} onClick={onSwitch}>
          <RouterIcon />
          {tx('mode', 'toRouter.title')}
        </Button>
        <p className="text-xs text-muted-foreground">{tx('mode', 'page.youllConfirmBeforeTheConnectionChanges')}</p>
      </CardFooter>
    </Card>
  );
}

/** Access point mode as it is: the bridge fast path, applied as it's switched. */
function Bridging({ status }: { status: ModeStatus }): ReactElement {
  // a change reads the status again (useApply refreshes every query)
  const { state, apply } = useApply();
  const section = status.firewall_defaults;
  const toggle = (on: boolean): void => {
    if (section !== undefined && section !== null) void apply([bridgeOffloadChange(section, on)]);
  };
  return (
    <>
      <ApplyStatus state={state} />
      <Card>
        <CardHeading title={tx('mode', 'bridging.title')} description={tx('mode', 'bridging.description')} />
        <CardContent>
          <BridgeField
            checked={status.bridge_offload}
            available={status.bridge_offload_available}
            disabled={state.phase === 'applying' || section === undefined || section === null}
            onChange={toggle}
          />
        </CardContent>
      </Card>
    </>
  );
}

type Progress =
  | { phase: 'idle' }
  | { phase: 'starting'; target: RouterMode }
  /** at: when it started by the browser's clock (for the countdown); routerAt: by the router's */
  | { phase: 'started'; target: RouterMode; seconds: number; at: number; routerAt: number; url: string | undefined }
  | { phase: 'error'; message: string };

/** The switch under way, and how the last one ended. */
function SwitchStatus({
  progress,
  status,
  reachable,
  now,
}: {
  progress: Progress;
  status: ModeStatus;
  reachable: boolean;
  now: number;
}): ReactElement | null {
  // during a switch, only its own outcome (an earlier one's is in the file until it starts)
  const last: LastSwitch | null | undefined =
    progress.phase === 'started' && (status.last?.started ?? 0) < progress.routerAt ? undefined : status.last;
  if (progress.phase === 'error') {
    return (
      <Alert variant="destructive" role="alert">
        <TriangleAlertIcon />
        <AlertTitle>{tx('mode', 'status.error.title')}</AlertTitle>
        <AlertDescription>{progress.message}</AlertDescription>
      </Alert>
    );
  }
  // After a reload only the router knows the target. The address and
  // countdown are only available to the tab that requested the switch.
  const target = progress.phase === 'idle' ? (status.switching ? last?.target : undefined) : progress.target;
  if (target !== undefined && (progress.phase !== 'started' || (last?.state !== 'failed' && last?.state !== 'done'))) {
    const editing = status.mode === 'ap' && target === 'ap' && status.last?.from === 'ap';
    const left = progress.phase === 'started' ? Math.max(0, Math.ceil(progress.seconds - (now - progress.at) / 1000)) : undefined;
    const url = progress.phase === 'started' ? progress.url : undefined;
    return (
      <Alert variant="info" role="status">
        <LoaderCircleIcon className="animate-spin" />
        <AlertTitle>
          {editing
            ? tx('mode', 'page.updatingTheAccessPointAddress')
            : tx('mode', 'page.switchingToMode', { value: modeName(target) })}
        </AlertTitle>
        <AlertDescription>
          <span>
            {reachable ? tx('mode', 'status.switching.reachable') : tx('mode', 'status.switching.lost')}
            {progress.phase !== 'idle' && (
              <>
                {tx('mode', 'page.reconnectYourDeviceRejoinTheWiFi')}{' '}
                {url !== undefined ? (
                  <>
                    {tx('mode', 'page.at3')}{' '}
                    <a href={url} className="font-medium text-foreground underline underline-offset-2">
                      {url}
                    </a>
                  </>
                ) : (
                  tx('mode', 'page.atTheAddressYourMainRouterGives')
                )}
                .{' '}
                {left !== undefined &&
                  (left > 0
                    ? tx('mode', 'page.ifTheNewSettingsDontWorkThe', { left: String(left) })
                    : tx('mode', 'page.ifTheNewSettingsDidntWorkReload'))}
              </>
            )}
          </span>
        </AlertDescription>
      </Alert>
    );
  }
  if (last?.state === 'failed' && last.finished !== undefined && status.now - last.finished < RECENT_S) {
    return (
      <Alert variant="warning">
        <Undo2Icon />
        <AlertTitle>
          <T ns="mode" k="page.stillInMode" values={{ value: modeName(last.mode ?? last.from ?? 'router') }} />
        </AlertTitle>
        <AlertDescription>
          {tx('mode', 'page.theSwitchTo')} {modeName(last.target ?? 'ap')} {tx('mode', 'page.modeDidntWork')}
          {last.error ?? tx('mode', 'status.failed.noReason')}
          {tx('mode', 'page.soMilkFlintWentBackToHowIt')}
        </AlertDescription>
      </Alert>
    );
  }
  if (progress.phase === 'started' && last?.state === 'done') {
    return (
      <Alert variant="success" role="status">
        <CheckCircle2Icon />
        <AlertTitle>
          <T ns="mode" k="page.inMode" values={{ value: modeName(last.mode ?? progress.target) }} />
        </AlertTitle>
        {last.address !== undefined && last.address !== null && (
          <AlertDescription>
            <p>
              {tx('mode', 'page.at')} <span className="font-mono">{last.address}</span>.
            </p>
          </AlertDescription>
        )}
      </Alert>
    );
  }
  return null;
}

/** Access point mode waits until the networks only a router runs are gone. */
function RouterOnly({ networks }: { networks: readonly { id: string; name: string }[] }): ReactElement {
  return (
    <Card>
      <CardHeading
        title={tx('mode', 'page.subnetsAreForRouterMode')}
        description={tx('mode', 'page.anAccessPointJoinsOneNetworkIts')}
      />
      <CardContent className="flex flex-col items-start gap-3">
        <p className="text-sm">{firstSteps(networks)}</p>
        <Button asChild variant="outline">
          <Link {...pageLink('subnets')}>{tx('mode', 'page.openSubnetsVLANs')}</Link>
        </Button>
      </CardContent>
    </Card>
  );
}

export function ModePage(): ReactElement {
  return <ModeControls />;
}

export function ModeControls({ addressOnly = false }: { addressOnly?: boolean }): ReactElement {
  const client = useQueryClient();
  const query = useQuery(modeQueries.status());
  const { data, refetch } = query;
  const error = query.error ?? undefined;
  const reload = useCallback(() => {
    void refetch();
  }, [refetch]);
  const switching = useSwitchMode();
  const [choice, setChoice] = useState<RouterMode>();
  const [pending, setPending] = useState<{ target: RouterMode; form?: ApForm }>();
  const [progress, setProgress] = useState<Progress>({ phase: 'idle' });
  const [now, setNow] = useState(() => Date.now());

  // A reload (or a second tab) can arrive during a switch. Follow that
  // transaction too, ignoring any cached result from an earlier one.
  const routerAt =
    progress.phase === 'started' ? progress.routerAt : data?.switching === true ? (data.last?.started ?? 0) : undefined;
  const following = routerAt !== undefined;
  const live = useLive(modeQueries.following(following));
  const currentSwitch = following && (live.data?.last?.started ?? 0) >= routerAt ? live.data : undefined;
  const reachable = live.error === undefined;
  useEffect(() => {
    if (!following) return undefined;
    const t = window.setInterval(() => {
      setNow(Date.now());
    }, FOLLOW_MS);
    return () => {
      window.clearInterval(t);
    };
  }, [following]);
  // Once it has ended, refresh the menu and the affected pages.
  const ended = currentSwitch !== undefined && !currentSwitch.switching && currentSwitch.last?.state !== 'switching';
  useEffect(() => {
    if (!ended) return;
    void refreshRouterMode();
    void client.invalidateQueries().then(() => {
      setProgress({ phase: 'idle' });
    });
  }, [client, ended]);

  const status = currentSwitch ?? data;
  const current = status?.mode ?? 'router';
  const selected = choice ?? current;
  const blocking = status?.vlan_networks ?? [];
  const busy = progress.phase === 'starting' || progress.phase === 'started' || status?.switching === true;

  const start = (target: RouterMode, form?: ApForm): void => {
    setPending(undefined);
    setProgress({ phase: 'starting', target });
    const address =
      target === 'ap' ? (form === undefined ? undefined : apAddress(form)) : (status?.router_address ?? '192.168.1.1');
    switching
      .mutateAsync(
        target === 'ap' && form !== undefined
          ? current === 'ap'
            ? { ...toRequest(form), mode: 'address' }
            : toRequest(form)
          : { mode: 'router' },
      )
      .then(
        ({ at, seconds }) => {
          setNow(Date.now());
          setProgress({
            phase: 'started',
            target,
            seconds,
            at: Date.now(),
            routerAt: at,
            url: address === undefined ? undefined : routerUrl(address),
          });
        },
        (err: unknown) => {
          setProgress({ phase: 'error', message: errorMessage(err) });
        },
      );
  };

  return (
    <>
      {!addressOnly && <PageHeader title={tx('mode', 'choice.label')} description={tx('mode', 'page.description')} />}
      <div className="flex flex-col gap-4">
        {status !== undefined && <SwitchStatus progress={progress} status={status} reachable={reachable} now={now} />}
        {error !== undefined && data === undefined ? (
          <LoadError error={error} retry={reload} />
        ) : status === undefined ? (
          <FormSkeleton />
        ) : (
          <>
            {addressOnly ? (
              current === 'ap' && (
                <ToAccessPoint
                  key={JSON.stringify(status.lan)}
                  status={status}
                  busy={busy}
                  onSwitch={(form) => {
                    setPending({ target: 'ap', form });
                  }}
                />
              )
            ) : (
              <>
                <ModeAnswer status={status} />
                <Card>
                  <CardHeading
                    title={tx('mode', 'choice.title')}
                    status={selected === current ? tx('mode', 'choice.statusSame') : tx('mode', 'choice.statusOther')}
                  />
                  <CardContent>
                    <ModeChoice value={selected} current={current} disabled={busy} onChange={setChoice} />
                  </CardContent>
                </Card>
                {selected === 'ap' && current === 'router' && blocking.length > 0 && <RouterOnly networks={blocking} />}
                {selected === 'ap' && current === 'router' && blocking.length === 0 && (
                  <ToAccessPoint
                    status={status}
                    busy={busy}
                    onSwitch={(form) => {
                      setPending({ target: 'ap', form });
                    }}
                  />
                )}
                {selected === 'router' && current === 'ap' && (
                  <ToRouter
                    status={status}
                    busy={busy}
                    onSwitch={() => {
                      setPending({ target: 'router' });
                    }}
                  />
                )}
                {selected === 'ap' && current === 'ap' && <Bridging status={status} />}
              </>
            )}
          </>
        )}
      </div>
      <Dialog
        open={pending !== undefined}
        onOpenChange={(open) => {
          if (!open) setPending(undefined);
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>
              {addressOnly ? (
                tx('mode', 'page.changeAccessPointAddress')
              ) : (
                <>
                  <T ns="mode" k="page.switchToMode" values={{ value: modeName(pending?.target ?? 'ap') }} />
                </>
              )}
            </DialogTitle>
            <DialogDescription>
              {pending?.target === 'ap'
                ? tx('mode', 'page.thisPageLosesItsConnectionMilkFlintThen', {
                    value:
                      pending.form !== undefined && apAddress(pending.form) !== undefined
                        ? tx('mode', 'change.at', { address: routerUrl(apAddress(pending.form) ?? '') })
                        : tx('mode', 'page.atTheAddressYourMainRouterGives'),
                  })
                : tx('mode', 'page.thisPageLosesItsConnectionMilkFlintThen2', {
                    value: routerUrl(status?.router_address ?? '192.168.1.1'),
                  })}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              variant="ghost"
              onClick={() => {
                setPending(undefined);
              }}
            >
              {tx('mode', 'dialog.cancel')}
            </Button>
            <Button
              onClick={() => {
                if (pending !== undefined) start(pending.target, pending.form);
              }}
            >
              {addressOnly ? tx('mode', 'page.changeAddress') : tx('mode', 'dialog.switch')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
