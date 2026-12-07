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
        title="Send through a VPN"
        description="Send chosen devices’ internet traffic through a VPN provider’s server, by WireGuard or OpenVPN, with a kill switch."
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
      `Moved ${labelOf(t)} ${dir < 0 ? 'up' : 'down'}: ${
        t.enabled && other.enabled
          ? `a device it and ${labelOf(other)} both name now goes through ${first}.`
          : `while it and ${labelOf(other)} are both on, a device they both name goes through ${first}.`
      }`,
    );
  };
  const full = tunnels.length >= MAX_TUNNELS;
  const addButton = (
    <Button
      variant={tunnels.length === 0 ? 'default' : 'outline'}
      size="sm"
      disabled={working || full}
      title={full ? `At most ${String(MAX_TUNNELS)} tunnels` : undefined}
      onClick={() => {
        setOpen({ adding: true });
      }}
    >
      <PlusIcon />
      Add a tunnel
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
                  A device two tunnels name goes through the higher one; the arrows change the order.
                </p>
              )}
            </Card>

            {showFix && (
              <Alert variant={legacy ? 'default' : 'warning'}>
                {legacy ? <InfoIcon /> : <TriangleAlertIcon />}
                <AlertTitle>{legacy ? 'Set up by an earlier MilkFlint' : 'Settings changed outside this page'}</AlertTitle>
                <AlertDescription>
                  {legacy
                    ? 'Its parts are kept the way they were when there was one tunnel. They work as they are; updating them lets other tunnels share its devices. Nothing changes for your devices.'
                    : `Some of its parts were edited in LuCI or on another page (${[
                        ...new Set(fix.map((c) => ('section' in c ? c.section : c.config))),
                      ].join(', ')}). Saving here puts them back as this page sets them.`}
                  <Button
                    variant="outline"
                    size="sm"
                    className="mt-2"
                    disabled={working}
                    onClick={() => {
                      void apply(fix, {
                        note: legacy
                          ? 'Updated the tunnel’s parts to the new layout.'
                          : 'Put its parts back as this page sets them.',
                      });
                    }}
                  >
                    {legacy ? <RefreshCwIcon /> : <Undo2Icon />}
                    {legacy ? 'Update' : 'Put back'}
                  </Button>
                </AlertDescription>
              </Alert>
            )}

            {roomMib !== undefined && !direct.dirty && (
              <Alert>
                <GaugeIcon />
                <AlertTitle>OpenVPN needs more room in Smart Queue</AlertTitle>
                <AlertDescription>
                  OpenVPN hands Smart Queue a tunnel’s uploads in whole bursts. A burst can fill the upload queue’s usual memory,
                  and Smart Queue then drops from the tunnel for a while: uploads through it slow to a crawl. While an OpenVPN
                  tunnel is on, the internet port’s upload queue gets {roomMib} MiB; any save here gives it, or this does now (the
                  queue restarts once). A memory limit of your own, in Smart Queue’s advanced settings, is kept.
                  <Button
                    variant="outline"
                    size="sm"
                    className="mt-2"
                    disabled={working}
                    onClick={() => {
                      void apply(room, {
                        note: `Smart Queue’s upload gets ${String(roomMib)} MiB of memory while an OpenVPN tunnel is on.`,
                      });
                    }}
                  >
                    <GaugeIcon />
                    Give it room now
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
                  <CardHeading title="What this sets up" status={direct.dirty ? 'Once saved.' : 'As saved.'} />
                  <CardContent className="flex flex-col gap-4">
                    <ul className="flex flex-col gap-2">
                      {describe(tunnels, directValues.direct, data).map((l) => (
                        <CheckItem key={l.text} yes={l.ok}>
                          {l.text}
                        </CheckItem>
                      ))}
                    </ul>
                    <p className="border-t pt-3 text-xs text-muted-foreground">
                      It’s OpenWrt’s own setup, so LuCI shows each part under its tunnel’s name: Network → Interfaces, Network →
                      Routing, Network → Firewall
                      {data.nftset === true && directValues.direct.length > 0
                        ? ', Network → DHCP and DNS → IP Sets (the sites that go direct)'
                        : ''}
                      . The{' '}
                      <Link {...pageLink('firewall', 'rules')} className="font-medium link underline-offset-4">
                        Firewall page
                      </Link>{' '}
                      labels its rules.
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
            <DialogTitle>Turn on {confirmOn === undefined ? 'the tunnel' : labelOf(confirmOn)}?</DialogTitle>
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
              Cancel
            </Button>
            <Button
              onClick={() => {
                if (confirmOn !== undefined) applyList(withTunnel(tunnels, { ...confirmOn, enabled: true }));
                setConfirmOn(undefined);
              }}
            >
              Turn it on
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
            <DialogTitle>Remove {removing === undefined ? 'the tunnel' : labelOf(removing)}?</DialogTitle>
            <DialogDescription>
              Its interface{removing?.kind === 'openvpn' ? ', its OpenVPN instance' : ' and keys'}, routing rules, firewall zone,
              marks and kill switch{removing?.shaper === true && data.sqm ? ', and its Smart Queue' : ''} all go, here and in
              LuCI, and its devices go out directly, or through the next tunnel that names them. To only pause it, turn it off
              instead.
              {tunnels.length === 1 && data.direct.length > 0 ? ' The list of sites that go direct goes too.' : ''}
              {removing !== undefined && data.profiles.some((p) => runsIn(p, data) === removing.name)
                ? ' Its profile stays, ready for another tunnel.'
                : ''}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              variant="ghost"
              onClick={() => {
                setRemoving(undefined);
              }}
            >
              Cancel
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
                  { note: `Removed ${labelOf(t)}: its devices go out directly, or through the next tunnel that names them.` },
                );
              }}
            >
              Remove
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
            <DialogTitle>Delete the profile {deleting?.name}?</DialogTitle>
            <DialogDescription>
              Its saved server and settings go. A tunnel running it keeps running as it is, without a profile.
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              variant="ghost"
              onClick={() => {
                setDeleting(undefined);
              }}
            >
              Cancel
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                const p = deleting;
                setDeleting(undefined);
                if (p !== undefined) void apply(deleteChanges(p, data), { note: `Deleted the profile ${p.name}.` });
              }}
            >
              Delete
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
