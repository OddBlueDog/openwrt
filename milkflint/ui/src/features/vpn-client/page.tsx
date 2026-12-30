import { T } from '@/i18n/react';
import { tx } from '@/i18n';
// Send through a VPN: chosen devices' internet traffic goes through a VPN
// provider's server, by WireGuard or OpenVPN, with a kill switch. Several
// tunnels can run at once, in an order: a device two of them name goes
// through the higher one. The page opens on the answer (whether the tunnels
// that are on are connected), then the tunnels themselves: each row moves up
// or down and switches on or off at once, and opens its sheet to edit; Add a
// tunnel opens the same sheet for a provider's file. Then the sites that go
// direct, for every tunnel, with their own save bar, and what it all sets up.
import { GaugeIcon, InfoIcon, PlusIcon, RefreshCwIcon, TriangleAlertIcon, Undo2Icon } from 'lucide-react';
import { useSuspenseQuery } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { type ReactElement, useMemo, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { PageHeader } from '@/components/layout/page-header';
import { PageBoundary } from '@/components/page-boundary';
import { LoadError } from '@/components/page-states';
import { SaveBar } from '@/components/save-bar';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { useApply } from '@/hooks/use-apply';
import { formErrors } from '@/lib/form/errors';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { useLive } from '@/lib/query/use-live';
import { pageLink } from '@/lib/router';
import { CheckItem, NoWireGuard } from '../remote-access/parts';
import { othersText, vpnsOn } from '../vpn-running';
import { DirectSites } from './direct-sites';
import { answerOf, tunnelLive, type TunnelLive } from './live';
import {
  describe,
  directSchema,
  drift,
  labelOf,
  legacyLayout,
  openvpnRoomMib,
  queueMemory,
  summary,
  toChanges,
  type TunnelForm,
  withTunnel,
} from './model';
import { deleteChanges, type Profile, runsIn } from './profiles';
import { vpnClientQueries } from './queries';
import { MAX_TUNNELS } from './sections';
import { type Submit, TunnelSheet } from './tunnel-sheet';
import { TunnelsTable } from './tunnels-table';

const ANSWER_BADGE = { ok: 'success', warn: 'warning', wait: 'info', off: 'secondary' } as const;

export function VpnClientPage(): ReactElement {
  return (
    <>
      <PageHeader
        title={tx('vpn-client', 'page.title')}
        description={tx('vpn-client', 'page.sendChosenDevicesInternetTrafficThroughA')}
      />
      <PageBoundary>
        <VpnClient />
      </PageBoundary>
    </>
  );
}

/** The sheet open: a new tunnel's, or a tunnel's by name. */
type Open = { adding: true } | { adding: false; name: string };

function VpnClient(): ReactElement {
  const settingsRead = useSuspenseQuery(vpnClientQueries.settings());
  const data = settingsRead.data;
  const loading = settingsRead.isFetching;
  const wg = useLive(vpnClientQueries.status()).data;
  const ovpn = useLive(vpnClientQueries.openvpn()).data;
  const [open, setOpen] = useState<Open>();
  const [confirmOn, setConfirmOn] = useState<TunnelForm>();
  const [removing, setRemoving] = useState<TunnelForm>();
  const [deleting, setDeleting] = useState<Profile>();

  const { state, apply } = useApply();
  const directCheck = useMemo(() => directSchema(data), [data]);
  const direct = useSettingsForm({
    schema: directCheck,
    saved: useMemo(() => ({ direct: data.direct }), [data.direct]),
    onSave: (values) =>
      apply(toChanges(data.tunnels, values.direct, data), {
        note: summary(data.tunnels, data.tunnels, data.direct, values.direct, data).join(' '),
      }),
  });
  const directValues = useFormValues(direct.form);
  const working = state.phase === 'applying' || loading;

  const tunnels = data.tunnels;
  const lives = useMemo(
    () => new Map<string, TunnelLive>(tunnels.map((t) => [t.name, tunnelLive(t, wg, ovpn)])),
    [tunnels, wg, ovpn],
  );
  const answer = answerOf(tunnels, lives);
  const running = vpnsOn(data.present.network, data.present.openvpn, data.present.milkflint);
  const legacy = legacyLayout(data);
  const fix = drift(data);
  // edits elsewhere wait while the sites are being edited; the old layout's Update doesn't
  const showFix = legacy || (fix.length > 0 && !direct.dirty);
  // Smart Queue's room for OpenVPN, for an OpenVPN tunnel saved before the page gave it (or Smart Queue turned on since)
  const room = queueMemory(tunnels, data);
  const roomMib = openvpnRoomMib(tunnels, data);
  const editing = open !== undefined && !open.adding ? tunnels.find((t) => t.name === open.name) : undefined;

  /** Apply as the list does: at once, saying what changed. */
  const applyList = (next: readonly TunnelForm[], note?: string): void => {
    void apply(toChanges(next, data.direct, data), {
      note: note ?? summary(tunnels, next, data.direct, data.direct, data).join(' '),
    });
  };
  const submit: Submit = async (changes, note) => {
    const result = await apply(changes, { note });
    if (result.phase === 'failed') return result.message;
    setOpen(undefined);
    return undefined;
  };
  const toggle = (t: TunnelForm, on: boolean): void => {
    if (on && running.some((r) => r.id !== t.name)) setConfirmOn(t);
    else applyList(withTunnel(tunnels, { ...t, enabled: on }));
  };
  const move = (t: TunnelForm, dir: -1 | 1): void => {
    const i = tunnels.findIndex((x) => x.name === t.name);
    const j = i + dir;
    const other = tunnels[j];
    if (i < 0 || other === undefined) return;
    const next = [...tunnels];
    next[i] = other;
    next[j] = t;
    const first = labelOf(dir < 0 ? t : other);
    applyList(
      next,
      tx('vpn-client', dir < 0 ? 'page.movedUp' : 'page.movedDown', {
        tunnel: labelOf(t),
        effect:
          t.enabled && other.enabled
            ? tx('vpn-client', 'page.aDeviceItAndBothNameNow', { value: labelOf(other), first })
            : tx('vpn-client', 'page.whileItAndAreBothOnA', { value: labelOf(other), first }),
      }),
    );
  };
  const full = tunnels.length >= MAX_TUNNELS;
  const addButton = (
    <Button
      variant={tunnels.length === 0 ? 'default' : 'outline'}
      size="sm"
      disabled={working || full}
      title={full ? tx('vpn-client', 'page.atMostTunnels', { MAX_TUNNELS: String(MAX_TUNNELS) }) : undefined}
      onClick={() => {
        setOpen({ adding: true });
      }}
    >
      <PlusIcon />
      {tx('vpn-client', 'page.addATunnel')}
    </Button>
  );

  return (
    <>
      <div className="flex flex-col gap-4">
        <ApplyStatus state={state} />
        {settingsRead.error !== null && <LoadError error={settingsRead.error} retry={() => void settingsRead.refetch()} />}
        {!data.installed && !data.openvpn ? (
          <NoWireGuard />
        ) : (
          <>
            <Card className="gap-0 py-0">
              <div className="flex flex-wrap items-start justify-between gap-x-4 gap-y-3 p-5">
                <div className="flex min-w-0 flex-col gap-1.5">
                  <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1">
                    <h2 className="text-lg font-semibold tracking-tight [overflow-wrap:anywhere]">{answer.headline}</h2>
                    {tunnels.length > 0 && <Badge variant={ANSWER_BADGE[answer.tone]}>{answer.badge}</Badge>}
                  </div>
                  <p className="max-w-prose text-sm text-muted-foreground">{answer.text}</p>
                </div>
                {addButton}
              </div>
              {tunnels.length > 0 && (
                <div className="border-t">
                  <TunnelsTable
                    tunnels={tunnels}
                    lives={lives}
                    data={data}
                    actions={{
                      busy: working,
                      open: (t) => {
                        setOpen({ adding: false, name: t.name });
                      },
                      move,
                      toggle,
                    }}
                  />
                </div>
              )}
              {tunnels.length > 1 && (
                <p className="border-t px-5 py-3 text-xs text-muted-foreground">
                  {tx('vpn-client', 'page.aDeviceTwoTunnelsNameGoesThrough')}
                </p>
              )}
            </Card>

            {showFix && (
              <Alert variant={legacy ? 'default' : 'warning'}>
                {legacy ? <InfoIcon /> : <TriangleAlertIcon />}
                <AlertTitle>
                  {legacy
                    ? tx('vpn-client', 'page.setUpByAnEarlierMilkFlint')
                    : tx('vpn-client', 'page.settingsChangedOutsideThisPage')}
                </AlertTitle>
                <AlertDescription>
                  {legacy
                    ? tx('vpn-client', 'page.itsPartsAreKeptTheWayThey')
                    : tx('vpn-client', 'page.someOfItsPartsWereEditedIn', {
                        value: [...new Set(fix.map((c) => ('section' in c ? c.section : c.config)))].join(', '),
                      })}
                  <Button
                    variant="outline"
                    size="sm"
                    className="mt-2"
                    disabled={working}
                    onClick={() => {
                      void apply(fix, {
                        note: legacy ? tx('vpn-client', 'page.updatedTheTunnelsPartsToTheNew') : tx('vpn-client', 'drift.note'),
                      });
                    }}
                  >
                    {legacy ? <RefreshCwIcon /> : <Undo2Icon />}
                    {legacy ? tx('vpn-client', 'page.update') : tx('vpn-client', 'drift.button')}
                  </Button>
                </AlertDescription>
              </Alert>
            )}

            {roomMib !== undefined && !direct.dirty && (
              <Alert>
                <GaugeIcon />
                <AlertTitle>{tx('vpn-client', 'page.openVPNNeedsMoreRoomInSmartQueue')}</AlertTitle>
                <AlertDescription>
                  {tx('vpn-client', 'page.openVPNHandsSmartQueueATunnelsUploads')} {roomMib}{' '}
                  {tx('vpn-client', 'page.miBAnySaveHereGivesItOr')}
                  <Button
                    variant="outline"
                    size="sm"
                    className="mt-2"
                    disabled={working}
                    onClick={() => {
                      void apply(room, {
                        note: tx('vpn-client', 'page.smartQueuesUploadGetsMiBOfMemory', { roomMib: String(roomMib) }),
                      });
                    }}
                  >
                    <GaugeIcon />
                    {tx('vpn-client', 'page.giveItRoomNow')}
                  </Button>
                </AlertDescription>
              </Alert>
            )}

            {tunnels.length > 0 && (
              <div className="grid items-start gap-4 xl:grid-cols-[minmax(0,1fr)_22rem]">
                <fieldset disabled={loading} className="m-0 flex min-w-0 flex-col gap-4 border-0 p-0">
                  <DirectSites
                    at="vpn"
                    sites={directValues.direct}
                    nftset={data.nftset === true}
                    error={direct.dirty ? formErrors(directCheck, directValues)['direct'] : undefined}
                    onChange={(s) => {
                      direct.form.setFieldValue('direct', s);
                    }}
                  />
                </fieldset>
                <Card>
                  <CardHeading
                    title={tx('vpn-client', 'setsUp.title')}
                    status={direct.dirty ? tx('vpn-client', 'setsUp.once') : tx('vpn-client', 'setsUp.as')}
                  />
                  <CardContent className="flex flex-col gap-4">
                    <ul className="flex flex-col gap-2">
                      {describe(tunnels, directValues.direct, data).map((l) => (
                        <CheckItem key={l.text} yes={l.ok}>
                          {l.text}
                        </CheckItem>
                      ))}
                    </ul>
                    <p className="border-t pt-3 text-xs text-muted-foreground">
                      {tx('vpn-client', 'page.itsOpenWrtsOwnSetupSoLuCIShows')}
                      {data.nftset === true && directValues.direct.length > 0
                        ? tx('vpn-client', 'page.networkDHCPAndDNSIPSetsThe')
                        : ''}
                      {tx('vpn-client', 'page.the')}{' '}
                      <Link {...pageLink('firewall', 'rules')} className="font-medium link underline-offset-4">
                        {tx('vpn-client', 'page.firewallPage')}
                      </Link>{' '}
                      {tx('vpn-client', 'page.labelsItsRules')}
                    </p>
                  </CardContent>
                </Card>
              </div>
            )}
          </>
        )}
      </div>
      <SaveBar visible={direct.dirty} busy={working} invalid={direct.invalid} onSave={direct.save} onRevert={direct.discard} />

      {open !== undefined && (open.adding || editing !== undefined) && (
        <TunnelSheet
          // a new sheet for each tunnel, so one's edits never show in another's
          key={open.adding ? 'new' : open.name}
          data={data}
          tunnel={editing}
          live={editing === undefined ? undefined : lives.get(editing.name)}
          running={running}
          onSubmit={submit}
          onRemove={() => {
            if (editing !== undefined) setRemoving(editing);
          }}
          onDeleteProfile={setDeleting}
          onClose={() => {
            setOpen(undefined);
          }}
        />
      )}

      <Dialog
        open={confirmOn !== undefined}
        onOpenChange={(o) => {
          if (!o) setConfirmOn(undefined);
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>
              <T
                ns="vpn-client"
                k="page.turnOn"
                values={{ value: confirmOn === undefined ? tx('vpn-client', 'page.theTunnel') : labelOf(confirmOn) }}
              />
            </DialogTitle>
            <DialogDescription>
              {confirmOn === undefined
                ? ''
                : othersText(
                    running.filter((r) => r.id !== confirmOn.name),
                    confirmOn.kind,
                  )}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              variant="ghost"
              onClick={() => {
                setConfirmOn(undefined);
              }}
            >
              {tx('vpn-client', 'import.cancel')}
            </Button>
            <Button
              onClick={() => {
                if (confirmOn !== undefined) applyList(withTunnel(tunnels, { ...confirmOn, enabled: true }));
                setConfirmOn(undefined);
              }}
            >
              {tx('vpn-client', 'page.turnItOn')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <Dialog
        open={removing !== undefined}
        onOpenChange={(o) => {
          if (!o) setRemoving(undefined);
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>
              <T
                ns="vpn-client"
                k="page.remove"
                values={{ value: removing === undefined ? tx('vpn-client', 'page.theTunnel') : labelOf(removing) }}
              />
            </DialogTitle>
            <DialogDescription>
              <T
                ns="vpn-client"
                k="page.itsInterfaceRoutingRulesFirewallZoneMarks"
                values={{
                  value:
                    removing?.kind === 'openvpn' ? tx('vpn-client', 'page.itsOpenVPNInstance') : tx('vpn-client', 'page.andKeys'),
                  value2: removing?.shaper === true && data.sqm ? tx('vpn-client', 'page.andItsSmartQueue') : '',
                  value3:
                    tunnels.length === 1 && data.direct.length > 0 ? tx('vpn-client', 'page.theListOfSitesThatGoDirect') : '',
                  value4:
                    removing !== undefined && data.profiles.some((p) => runsIn(p, data) === removing.name)
                      ? tx('vpn-client', 'page.itsProfileStaysReadyForAnotherTunnel')
                      : '',
                }}
              />
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              variant="ghost"
              onClick={() => {
                setRemoving(undefined);
              }}
            >
              {tx('vpn-client', 'remove.cancel')}
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                const t = removing;
                setRemoving(undefined);
                if (t === undefined) return;
                setOpen(undefined);
                void apply(
                  toChanges(
                    tunnels.filter((x) => x.name !== t.name),
                    data.direct,
                    data,
                  ),
                  { note: tx('vpn-client', 'page.removedItsDevicesGoOutDirectlyOr', { value: labelOf(t) }) },
                );
              }}
            >
              {tx('vpn-client', 'remove.confirm')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <Dialog
        open={deleting !== undefined}
        onOpenChange={(o) => {
          if (!o) setDeleting(undefined);
        }}
      >
        <DialogContent>
          <DialogHeader>
            <DialogTitle>
              <T ns="vpn-client" k="page.deleteTheProfile" values={{ value: deleting?.name }} />
            </DialogTitle>
            <DialogDescription>{tx('vpn-client', 'page.itsSavedServerAndSettingsGoA')}</DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              variant="ghost"
              onClick={() => {
                setDeleting(undefined);
              }}
            >
              {tx('vpn-client', 'import.cancel')}
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                const p = deleting;
                setDeleting(undefined);
                if (p !== undefined)
                  void apply(deleteChanges(p, data), { note: tx('vpn-client', 'page.deletedTheProfile', { name: p.name }) });
              }}
            >
              {tx('vpn-client', 'page.delete')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
