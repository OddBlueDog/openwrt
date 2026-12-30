import { tx } from '@/i18n/core';
import { carryOn } from '@/i18n/intl';
import { T } from '@/i18n/react';
// Remote access has a tab per server, with one form and one save for both
// tabs. The address devices dial and what they can reach are shared.
import { pageLink, useSubPath } from '@/lib/router';
import { Link, useNavigate } from '@tanstack/react-router';
import { InfoIcon, TriangleAlertIcon, Trash2Icon, Undo2Icon } from 'lucide-react';
import { useQueryClient, useSuspenseQuery } from '@tanstack/react-query';
import { evaluate } from '@tanstack/react-form';
import { type ReactElement, type ReactNode, useCallback, useMemo, useRef, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { Field } from '@/components/field';
import { PageHeader } from '@/components/layout/page-header';
import { Note } from '@/components/note';
import { PageBoundary } from '@/components/page-boundary';
import { SaveBar } from '@/components/save-bar';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Switch } from '@/components/ui/switch';
import { TabPanel, Tabs, type TabItem } from '@/components/ui/tabs';
import { newAwg, validAwg, type Awg } from '@/lib/api/amneziawg';
import { ServerSettings } from './server-settings';
import { explain } from '@/components/explain';
import { type ApplyState, useApply } from '@/hooks/use-apply';
import { deviceNew, type OvpnProblem, type OvpnStatus, serverSetup } from '@/lib/api/openvpn';
import { isConnected, type WgPeer } from '@/lib/api/wireguard';
import { formatDuration } from '@/lib/format';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { useLive } from '@/lib/query/use-live';
import { cn, errorMessage } from '@/lib/utils';
import type { RunningVpn } from '../vpn-running';
import { AddSheet, Devices, OvpnDeviceSheet, WgDeviceSheet } from './devices';
import { type DeviceState, hostOf, KIND_NAME, ovpnMessage, type Row } from './rows';
import {
  activeDdnsHosts,
  describe,
  drift,
  endpointChoices,
  endpointHost,
  endpointNotices,
  isFixedAddress,
  type Kind,
  needsOvpnSetup,
  newOvpnSection,
  newPeerSection,
  nextOvpnIp,
  nextPeerIp,
  openPorts,
  type OvpnDeviceForm,
  ovpnPortText,
  type PeerForm,
  peerLabel,
  reachedExtras,
  reachOf,
  removal,
  type ServerData,
  type ServerForm,
  serverErrors,
  serverFormKeys,
  serverFormSchema,
  summary,
  toChanges,
  wgPortText,
} from './model';
import { Cell, CheckItem, NoWireGuard } from './parts';
import { forgetOvpnFiles, remoteAccessQueries, useNewKeys } from './queries';
import { OVPN, SERVER } from './sections';

const WG_VPN: RunningVpn = {
  id: SERVER,
  get name(): string {
    return tx('remote-access', 'page.wireGuardRemoteAccess');
  },
  kind: 'wireguard',
};
const OVPN_VPN: RunningVpn = {
  id: OVPN,
  get name(): string {
    return tx('remote-access', 'page.openVPNRemoteAccess');
  },
  kind: 'openvpn',
};

/** A WireGuard device's state from the running interface, on the router's clock. */
function wgState(peer: PeerForm, status: WgPeer | undefined, now: number, running: boolean | undefined): DeviceState {
  if (running === undefined) return { tone: 'never', text: tx('remote-access', 'page.cantTellYet') };
  if (!running) return { tone: 'off', text: tx('remote-access', 'page.wireGuardIsOff') };
  if (!peer.enabled) return { tone: 'paused', text: tx('remote-access', 'state.paused') };
  if (status === undefined) return { tone: 'never', text: tx('remote-access', 'page.cantTellYet') };
  if (status.latest_handshake === 0) return { tone: 'never', text: tx('remote-access', 'state.never') };
  const from = status.endpoint === null ? undefined : hostOf(status.endpoint);
  if (isConnected(status, now))
    return { tone: 'connected', text: tx('remote-access', 'state.connected'), ...(from === undefined ? {} : { from }) };
  return {
    tone: 'seen',
    text: tx('remote-access', 'page.lastConnectedAgo', { value: formatDuration(now - status.latest_handshake) }),
  };
}

/** An OpenVPN device's state from the server's list of connected devices; the server says nothing of the rest. */
function ovpnState(device: OvpnDeviceForm, on: boolean, live: OvpnStatus | undefined): DeviceState {
  if (!on) return { tone: 'off', text: tx('remote-access', 'page.openVPNIsOff') };
  if (!device.enabled) return { tone: 'paused', text: tx('remote-access', 'state.paused') };
  if (live?.installed !== true) return { tone: 'never', text: tx('remote-access', 'page.cantTellYet') };
  const client = live.instances[OVPN]?.server?.clients.find((c) => c.name === device.section);
  if (client === undefined) return { tone: 'never', text: tx('remote-access', 'page.notConnected') };
  return { tone: 'connected', text: tx('remote-access', 'state.connected'), from: hostOf(client.real) };
}

/** What went wrong on the server, as a device's owner would read it. */
function serverProblemText(code: OvpnProblem): string {
  switch (code) {
    case 'tls':
      return tx('remote-access', 'page.aDevicesSecureConnectionDidntCompleteAn');
    case 'cert':
      return tx('remote-access', 'page.aDevicesCertificateWasntAccepted');
    case 'cipher':
      return tx('remote-access', 'page.aDeviceHadNoEncryptionInCommon');
    case 'auth':
      return tx('remote-access', 'page.aDeviceWasTurnedAway');
    case 'resolve':
    case 'connect':
    case 'other':
      return tx('remote-access', 'page.openVPNReportedAnError');
  }
}

/** Whether a device outside can reach the router, and what to do when it can't. */
function reachText(form: ServerForm, data: ServerData): { badge: ReactElement; text: ReactNode } {
  const reach = reachOf(data.wan);
  const host = endpointHost(form, data);
  const ports = openPorts(form);
  switch (reach) {
    case 'public':
      return {
        badge: <Badge variant="success">{tx('remote-access', 'reach.public.badge')}</Badge>,
        text: (
          <>
            {tx('remote-access', 'page.devicesConnectTo')} <span className="font-mono">{host ?? data.wan.ipv4}</span>
            {tx('remote-access', 'page.theRoutersOwnPublicAddress')}
            {form.endpoint.trim() === '' ? '' : tx('remote-access', 'page.byItsName')}
            {tx('remote-access', 'page.nothingNeedsForwardingAnywhereElse')}
          </>
        ),
      };
    case 'private':
      return {
        badge: <Badge variant="warning">{tx('remote-access', 'reach.private.badge')}</Badge>,
        text: tx('remote-access', 'page.onThatRouterForwardToOrDevices', {
          value: data.wan.gateway === undefined ? '' : ` (${data.wan.gateway})`,
          ports,
          value2: data.wan.ipv4 ?? tx('remote-access', 'reach.private.thisRouter'),
        }),
      };
    case 'shared':
      return {
        badge: <Badge variant="warning">{tx('remote-access', 'reach.shared.badge')}</Badge>,
        text: tx('remote-access', 'page.yourProviderSharesOnePublicAddressBetween', {
          value: data.wan.ipv4 ?? tx('remote-access', 'reach.shared.address'),
          value2:
            data.wan.ipv6 === undefined
              ? ''
              : tx('remote-access', 'page.orSetTheAddressDevicesConnectTo', { ipv6: data.wan.ipv6 }),
        }),
      };
    case 'none':
      return {
        badge: <Badge variant="warning">{tx('remote-access', 'reach.none.badge')}</Badge>,
        text: tx('remote-access', 'reach.none.text'),
      };
  }
}

function serverTab(
  id: Kind,
  {
    on,
    installed,
    running,
    changed,
    invalid,
    port,
  }: {
    on: boolean;
    installed: boolean;
    running: boolean | undefined;
    changed: boolean;
    invalid: boolean;
    port: string;
  },
): TabItem<Kind> {
  const ready = installed && on && running === true;
  const warn = invalid || (on && !ready);
  const state =
    !installed || (on && running === undefined)
      ? tx('shell', 'glance.unavailable')
      : !on
        ? tx('remote-access', 'answer.off')
        : ready
          ? tx('remote-access', 'answer.on')
          : tx('vpn-client', 'conn.down.badge');
  const info = invalid ? tx('remote-access', 'more.fix') : changed ? tx('remote-access', 'state.unsaved') : on ? port : '';
  return {
    id,
    label: KIND_NAME[id],
    summary: {
      icon: (
        <span
          aria-hidden
          className={cn('size-2 shrink-0 rounded-full', warn ? 'bg-warning' : ready ? 'bg-success' : 'bg-muted-foreground/50')}
        />
      ),
      text: info === '' ? state : [state, info].join(' · '),
    },
  };
}

function Answer({
  tab,
  saved,
  data,
  rows,
  ready,
  ovpnLive,
}: {
  tab: Kind;
  saved: ServerForm;
  data: ServerData;
  rows: readonly Row[];
  ready: boolean;
  ovpnLive: OvpnStatus | undefined;
}): ReactElement {
  const ovpn = ovpnLive?.instances[OVPN];
  const live = ovpnLive?.installed === true;
  // the devices as saved, on a server that's on: one added here and not saved yet doesn't count
  const known = rows.filter(
    (r) =>
      (r.kind === 'wireguard'
        ? saved.enabled && saved.peers.some((p) => p.section === r.section)
        : saved.ovpnEnabled && saved.ovpnDevices.some((p) => p.section === r.section)) && r.enabled,
  );
  const connected = known.filter((r) => r.state.tone === 'connected').length;
  const wg = tab === 'wireguard';
  const on = wg ? saved.enabled : saved.ovpnEnabled;
  const exists = wg ? data.exists : data.ovpnExists;
  const protocol = wg && saved.awg !== undefined ? 'AmneziaWG' : KIND_NAME[tab];
  const reach = reachText(saved, data);
  const extras = reachedExtras(saved, data);
  const allowed = [
    saved.internet && tx('remote-access', 'answer.reach.internet'),
    saved.lan && tx('remote-access', 'answer.reach.lan'),
    ...extras.map((x) => x.label),
    saved.admin && tx('remote-access', 'answer.reach.admin'),
    saved.between && tx('remote-access', 'answer.reach.between'),
  ].filter((x) => x !== false);
  const problem = !wg && saved.ovpnEnabled ? ovpn?.problem : null;
  return (
    <Card className="gap-0 py-0">
      <div className="flex flex-col gap-1.5 p-5">
        <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1">
          <h2 className="text-lg font-semibold tracking-tight">
            {!on
              ? exists
                ? [protocol, tx('remote-access', 'answer.off')].join(' · ')
                : tx('remote-access', 'answer.heading.notSetUp')
              : known.length === 0
                ? tx('remote-access', 'answer.heading.noDevices')
                : connected === 0
                  ? tx('remote-access', 'page.noDeviceConnectedNowSetUp', { length: String(known.length) })
                  : tx('remote-access', 'answer.heading.connected', { connected, count: known.length })}
          </h2>
          {/* the heading already says when it isn't set up */}
          {exists &&
            (on ? (
              <Badge variant={ready ? 'success' : 'secondary'}>
                {ready ? tx('remote-access', 'answer.on') : tx('vpn-client', 'conn.down.badge')}
              </Badge>
            ) : (
              <Badge variant="secondary">{tx('remote-access', 'answer.off')}</Badge>
            ))}
        </div>
        <p className="max-w-prose text-sm text-muted-foreground">
          {on
            ? [protocol, wg ? wgPortText(saved) : ovpnPortText(saved)].join(' · ')
            : exists
              ? tx('vpn', 'server.off')
              : tx('vpn', 'server.first', { protocol })}
        </p>
        {problem !== null && problem !== undefined && (
          <Note
            tone="warning"
            icon={<TriangleAlertIcon />}
            title={tx('remote-access', 'page.openVPN', { value: serverProblemText(problem.code) })}
            className="mt-2"
          >
            <span className="font-mono text-xs break-all">{problem.line}</span>
          </Note>
        )}
        {!wg && saved.ovpnEnabled && live && ovpn !== undefined && !ovpn.running && (
          <Note tone="warning" icon={<TriangleAlertIcon />} className="mt-2">
            {tx('remote-access', 'page.openVPNIsntRunning')}{' '}
            <Link {...pageLink('logs')} className="font-medium link underline-offset-4">
              {tx('remote-access', 'page.itsLog')}
            </Link>{' '}
            {tx('remote-access', 'page.saysWhy')}
          </Note>
        )}
      </div>
      {on && (
        <div className="grid divide-y border-t md:grid-cols-2 md:divide-x md:divide-y-0">
          <Cell title={tx('remote-access', 'answer.outside.title')} status={reach.badge}>
            <p>{reach.text}</p>
          </Cell>
          <Cell
            title={tx('remote-access', 'answer.reach.title')}
            status={
              <span className="text-sm font-medium">
                {allowed.length === 0
                  ? tx('remote-access', 'answer.reach.onlyDns')
                  : tx('remote-access', 'page.of', { length: String(allowed.length), value: String(4 + data.extras.length) })}
              </span>
            }
          >
            <p>
              {allowed.length === 0
                ? tx('remote-access', 'answer.reach.nothing')
                : `${allowed.join(', ').replace(/^./, (c) => c.toUpperCase())}.`}
            </p>
          </Cell>
        </div>
      )}
    </Card>
  );
}

export function RemoteAccessPage(): ReactElement {
  return (
    <>
      <PageHeader
        title={tx('remote-access', 'page.title')}
        description={tx('remote-access', 'page.reachHomeFromAnywherePhonesAndLaptops')}
      />
      <PageBoundary>
        <RemoteAccess />
      </PageBoundary>
    </>
  );
}

function RemoteAccess(): ReactElement {
  const { data } = useSuspenseQuery(remoteAccessQueries.settings());
  const client = useQueryClient();
  // a static IP from the provider doesn't change on single-WAN; Multi-WAN failover can switch IPs
  const fixedAddress = isFixedAddress(data);
  const ddnsChoices = useMemo(() => endpointChoices(data), [data]);
  const ddnsActive = useMemo(() => activeDdnsHosts(data), [data]);
  const [open, setOpen] = useState<string>();
  const [adding, setAdding] = useState(false);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [saveError, setSaveError] = useState<{ title: string; message: string }>();
  const showAfter = useRef<string | undefined>(undefined);
  const { mutateAsync: makeKeys } = useNewKeys();
  const onApplied = useCallback(() => {
    // a device added and saved: its sheet opens on its QR code or file
    if (showAfter.current !== undefined) setOpen(showAfter.current);
    showAfter.current = undefined;
  }, []);
  const { state, apply } = useApply(onApplied);
  const wgQuery = useLive(remoteAccessQueries.status());
  const status = wgQuery.error === undefined ? wgQuery.data : undefined;
  // OpenVPN's state only while it's set up
  const ovpnQuery = useLive({ ...remoteAccessQueries.ovpnStatus(), enabled: data.ovpnExists });
  const ovpnLive = ovpnQuery.error === undefined ? ovpnQuery.data : undefined;

  const saved = data.form;
  const navigate = useNavigate();
  const sub = useSubPath();
  const tab: Kind =
    sub === 'openvpn' || (sub !== 'wireguard' && !saved.enabled && (saved.ovpnEnabled || !data.installed))
      ? 'openvpn'
      : 'wireguard';
  const wgTab = tab === 'wireguard';
  const generated = useRef<Awg | undefined>(undefined);
  const schema = useMemo(() => serverFormSchema(data), [data]);
  const settings = useSettingsForm({
    schema,
    saved,
    // how the save ended, so one that changes nothing puts the form back
    onSave: (values) => save(values),
  });
  const { form: formApi } = settings;
  const form = useFormValues(formApi);
  const dirty = settings.dirty;
  // errors once a change or a save has checked the form
  const errors = dirty || settings.invalid ? serverErrors(form, data) : {};
  const invalid = Object.keys(errors).length > 0;
  const fix = dirty ? [] : drift(data);
  const running = status?.interfaces.find((i) => i.name === SERVER);
  // the router's clock, which the handshakes are on
  const now = status?.now ?? 0;

  // several fields at once (a first device turns its server on): each one that changes, as typed
  const update = (next: ServerForm): void => {
    for (const key of serverFormKeys) if (!evaluate(form[key], next[key])) formApi.setFieldValue(key, next[key]);
  };
  const set = <K extends keyof ServerForm>(key: K, value: ServerForm[K]): void => {
    update({ ...form, [key]: value });
  };

  /** The VPNs that run besides `kind`'s server once this is saved: the other server, and the VPN page's tunnels. */
  const others = (kind: Kind): RunningVpn[] => [
    ...(kind === 'openvpn' && form.enabled ? [WG_VPN] : []),
    ...(kind === 'wireguard' && form.ovpnEnabled ? [OVPN_VPN] : []),
    ...data.tunnels,
  ];

  const save = async (values: ServerForm): Promise<ApplyState | undefined> => {
    let f = values;
    setSaveError(undefined);
    // the WireGuard server's own key, made the first time there's something to save
    if (f.privateKey === '' && (f.enabled || f.peers.length > 0)) {
      try {
        f = { ...f, privateKey: (await makeKeys()).privateKey };
      } catch (err) {
        setSaveError({ title: tx('remote-access', 'error.keys'), message: errorMessage(err) });
        return undefined;
      }
    }
    // OpenVPN's certificates, made the first time it's turned on (it's idempotent)
    if (needsOvpnSetup(f, data)) {
      try {
        await serverSetup(OVPN);
      } catch (err) {
        setSaveError({
          title: tx('remote-access', 'page.couldntTurnOpenVPNOn'),
          message: ovpnMessage(err, tx('remote-access', 'page.makeTheOpenVPNServersCertificates')),
        });
        return undefined;
      }
    }
    const applied = summary(data.exists || data.ovpnExists ? data.form : undefined, f, data);
    const added =
      (f.enabled ? f.peers.find((p) => !data.form.peers.some((s) => s.section === p.section))?.section : undefined) ??
      (f.ovpnEnabled
        ? f.ovpnDevices.find((p) => !data.form.ovpnDevices.some((s) => s.section === p.section))?.section
        : undefined);
    showAfter.current = added;
    return apply(toChanges(f, data), { note: applied.join(' ') });
  };

  const addDevice = async (name: string, kind: Kind): Promise<void> => {
    if (kind === 'wireguard') {
      const ip = nextPeerIp(form);
      if (ip === undefined) throw new Error(tx('remote-access', 'page.wireGuardsTunnelHasNoAddressLeft'));
      const keys = await makeKeys();
      const peer: PeerForm = {
        section: newPeerSection(form, data),
        name,
        ip,
        otherIps: [],
        enabled: true,
        publicKey: keys.publicKey,
        privateKey: keys.privateKey,
        presharedKey: keys.presharedKey,
      };
      // a device turns its server on: that's what it's for
      update({ ...form, enabled: true, peers: [...form.peers, peer] });
      return;
    }
    const ip = nextOvpnIp(form);
    if (ip === undefined) throw new Error(tx('remote-access', 'page.openVPNsTunnelHasNoAddressLeft'));
    const section = newOvpnSection(form, data);
    // its certificate, signed by the server's own authority (made first, once); a save never made leaves it for the router to clear
    await serverSetup(OVPN);
    await deviceNew(OVPN, section);
    update({ ...form, ovpnEnabled: true, ovpnDevices: [...form.ovpnDevices, { section, name, ip, enabled: true }] });
  };

  const ovpnOn = saved.ovpnEnabled && data.ovpnExists;
  const rows: Row[] = [
    ...form.peers.map((p): Row => {
      const st = running?.peers.find((x) => x.public_key === p.publicKey);
      const base = {
        kind: 'wireguard' as const,
        amneziawg: saved.awg !== undefined,
        section: p.section,
        label: peerLabel(p),
        ip: p.ip,
        enabled: p.enabled,
      };
      // added here and not saved yet: nothing to say about it
      if (!saved.peers.some((x) => x.section === p.section))
        return { ...base, state: { tone: 'never', text: tx('remote-access', 'state.unsaved') }, traffic: undefined };
      return {
        ...base,
        state: wgState(p, st, now, saved.enabled && status === undefined ? undefined : running !== undefined),
        traffic: st === undefined || st.latest_handshake === 0 ? undefined : { down: st.tx_bytes, up: st.rx_bytes },
      };
    }),
    ...form.ovpnDevices.map((p): Row => {
      const base = { kind: 'openvpn' as const, section: p.section, label: peerLabel(p), ip: p.ip, enabled: p.enabled };
      if (!saved.ovpnDevices.some((x) => x.section === p.section))
        return { ...base, state: { tone: 'never', text: tx('remote-access', 'state.unsaved') }, traffic: undefined };
      const c = ovpnLive?.instances[OVPN]?.server?.clients.find((x) => x.name === p.section);
      return {
        ...base,
        state: ovpnState(p, ovpnOn, ovpnLive),
        // the router's view: what it sent is the device's download
        traffic: c === undefined || !p.enabled ? undefined : { down: c.tx, up: c.rx },
      };
    }),
  ];
  const openPeer = form.peers.find((p) => p.section === open);
  const openOvpn = form.ovpnDevices.find((p) => p.section === open);
  const visible = rows.filter((r) => r.kind === tab);
  const wgReady =
    status?.installed === true ? running !== undefined && (running.amneziawg === true) === (saved.awg !== undefined) : undefined;
  const ovpnReady = ovpnLive?.installed === true ? ovpnLive.instances[OVPN]?.running === true : undefined;
  const edited = (...keys: (keyof ServerForm)[]): boolean => keys.some((k) => !evaluate(saved[k], form[k]));
  const tabs = [
    serverTab('wireguard', {
      on: saved.enabled,
      installed: data.installed && (saved.awg === undefined || data.amneziawg === true),
      running: wgReady,
      changed: edited('enabled', 'awg', 'port', 'address', 'peers'),
      invalid: Object.keys(errors).some((k) => k === 'port' || k === 'address' || k === 'awg' || k.startsWith('peer-')),
      port: saved.awg !== undefined ? 'AmneziaWG' : wgPortText(saved),
    }),
    serverTab('openvpn', {
      on: saved.ovpnEnabled,
      installed: data.ovpnInstalled,
      running: ovpnReady,
      changed: edited('ovpnEnabled', 'ovpnPort', 'ovpnAddress', 'ovpnTcp', 'ovpnDevices'),
      invalid: Object.keys(errors).some((k) => k.startsWith('ovpn')),
      port: ovpnPortText(saved),
    }),
  ];
  const available = wgTab ? data.installed : data.ovpnInstalled;

  return (
    <>
      <div className="flex flex-col gap-4">
        <ApplyStatus state={state} />
        {saveError !== undefined && (
          <Alert variant="destructive">
            <TriangleAlertIcon />
            <AlertTitle>{saveError.title}</AlertTitle>
            <AlertDescription>{saveError.message}</AlertDescription>
          </Alert>
        )}
        {!data.installed && !data.ovpnInstalled ? (
          <NoWireGuard />
        ) : (
          <>
            <Tabs
              label={tx('remote-access', 'page.title')}
              prefix="remote"
              items={tabs}
              value={tab}
              onChange={(next) => {
                void navigate(pageLink('remote-access', next));
              }}
            />
            {saved.enabled && saved.ovpnEnabled && form.enabled && form.ovpnEnabled && (
              <Note tone="info" icon={<InfoIcon />}>
                {tx('vpn', 'server.resources')}
              </Note>
            )}
            {fix.length > 0 && (
              <Alert variant="warning">
                <TriangleAlertIcon />
                <AlertTitle>{tx('remote-access', 'drift.title')}</AlertTitle>
                <AlertDescription>
                  {tx('remote-access', 'page.someOfItsPartsWereEditedIn')}
                  {[...new Set(fix.map((c) => ('section' in c ? c.section : c.config)))].join(', ')}
                  {tx('remote-access', 'page.savingHerePutsThemBackAsThis')}
                  <Button
                    variant="outline"
                    size="sm"
                    className="mt-2"
                    disabled={state.phase === 'applying'}
                    onClick={() => {
                      void apply(fix, { note: tx('remote-access', 'drift.note') });
                    }}
                  >
                    <Undo2Icon />
                    {tx('remote-access', 'drift.button')}
                  </Button>
                </AlertDescription>
              </Alert>
            )}
            <div className="grid items-start gap-4 xl:grid-cols-[minmax(0,1fr)_22rem]">
              <div className="flex min-w-0 flex-col gap-4">
                {tabs.map(({ id }) => (
                  <TabPanel key={id} id={id} value={tab} prefix="remote">
                    {tab === id && (
                      <div className="flex min-w-0 flex-col gap-4">
                        <ServerSettings
                          tab={tab}
                          data={data}
                          form={form}
                          errors={errors}
                          ovpnLive={ovpnLive}
                          others={others(tab)}
                          update={update}
                          parameters={() => {
                            if (saved.awg !== undefined && validAwg(saved.awg)) return saved.awg;
                            generated.current ??= newAwg();
                            return generated.current;
                          }}
                        />
                        <Answer
                          tab={tab}
                          saved={saved}
                          data={data}
                          rows={visible}
                          ready={(wgTab ? wgReady : ovpnReady) === true}
                          ovpnLive={ovpnLive}
                        />
                        <Devices
                          rows={visible}
                          disabled={!available || (wgTab && form.awg !== undefined && data.amneziawg !== true)}
                          onOpen={setOpen}
                          onAdd={() => {
                            setAdding(true);
                          }}
                        />
                      </div>
                    )}
                  </TabPanel>
                ))}
                <Card>
                  <CardHeading title={tx('remote-access', 'settings.title')} description={tx('vpn', 'server.shared')} />
                  <CardContent className="flex flex-col">
                    <div className="divide-y border-t">
                      <Field
                        id="endpoint"
                        label={tx('remote-access', 'endpoint.label')}
                        {...explain(
                          tx('remote-access', 'page.emptyThisRoutersInternetAddressEachDevices', {
                            value: data.wan.ipv4 === undefined ? '' : ` (${data.wan.ipv4})`,
                            value2:
                              data.ovpnInstalled || data.ovpnExists
                                ? tx('remote-access', 'page.bothServersPutItIn')
                                : tx('remote-access', 'page.itGoesIn'),
                            value3: fixedAddress
                              ? tx('remote-access', 'endpoint.fixed')
                              : tx('remote-access', 'page.yourProviderHandsThisAddressOutAnd'),
                          }),
                          ['milkflint.remote_access.endpoint'],
                        )}
                        error={errors['endpoint']}
                      >
                        <div className="flex flex-col gap-2">
                          <Input
                            id="endpoint"
                            value={form.endpoint}
                            placeholder={data.wan.ipv4 ?? 'home.example.com'}
                            aria-invalid={errors['endpoint'] !== undefined}
                            onChange={(e) => {
                              set('endpoint', e.target.value);
                            }}
                          />
                          {ddnsChoices.length > 0 && (
                            <div className="flex flex-wrap items-center gap-1.5">
                              {ddnsChoices.map((choice) => {
                                const selected = form.endpoint.trim().toLowerCase() === choice.hostname.toLowerCase();
                                return (
                                  <Button
                                    key={choice.hostname}
                                    type="button"
                                    size="sm"
                                    variant={selected ? 'secondary' : 'outline'}
                                    aria-pressed={selected}
                                    className="h-7 font-mono text-xs"
                                    onClick={() => {
                                      set('endpoint', choice.hostname);
                                    }}
                                  >
                                    {choice.hostname}
                                  </Button>
                                );
                              })}
                              {form.endpoint.trim() !== '' && data.wan.ipv4 !== undefined && (
                                <Button
                                  type="button"
                                  size="sm"
                                  variant="ghost"
                                  className="h-7 text-xs"
                                  onClick={() => {
                                    set('endpoint', '');
                                  }}
                                >
                                  {tx('remote-access', 'endpoint.useActive')} ({data.wan.ipv4})
                                </Button>
                              )}
                            </div>
                          )}
                          {endpointNotices(form, data).map((notice) => (
                            <Note key={notice.kind} tone="warning" icon={<TriangleAlertIcon />}>
                              {notice.message}{' '}
                              <Link {...pageLink('ddns')} className="font-medium link underline-offset-4">
                                {tx('remote-access', 'ddns.manage')}
                              </Link>
                            </Note>
                          ))}
                        </div>
                      </Field>
                      <div className="@container">
                        <div className="grid gap-2 py-3.5 @min-[40rem]:grid-cols-[minmax(10rem,15rem)_minmax(0,1fr)] @min-[40rem]:gap-8">
                          <p className="flex flex-wrap items-center gap-2 text-sm font-medium @min-[40rem]:pt-2">
                            {tx('remote-access', 'ddns.title')}
                          </p>
                          <p className="max-w-prose text-sm text-muted-foreground @min-[40rem]:pt-2">
                            {ddnsActive.length > 0 ? (
                              <>
                                {tx('remote-access', 'ddns.active', { hosts: ddnsActive.join(', ') })}{' '}
                                <Link {...pageLink('ddns')} className="font-medium link underline-offset-4">
                                  {tx('remote-access', 'ddns.manage')}
                                </Link>
                              </>
                            ) : (data.ddns?.length ?? 0) > 0 ? (
                              <>
                                {tx('remote-access', 'ddns.paused')}{' '}
                                <Link {...pageLink('ddns')} className="font-medium link underline-offset-4">
                                  {tx('remote-access', 'ddns.manage')}
                                </Link>
                              </>
                            ) : data.multiWan?.enabled === true ? (
                              <>
                                {tx('remote-access', 'ddns.multiWan')}{' '}
                                <Link {...pageLink('ddns')} className="font-medium link underline-offset-4">
                                  {tx('remote-access', 'page.setUpDynamicDNS')}
                                </Link>
                              </>
                            ) : (
                              <T
                                ns="remote-access"
                                k="page.keepsAHostnamePointingAtYourInternet"
                                values={{
                                  value: fixedAddress ? (
                                    tx('remote-access', 'ddns.fixed')
                                  ) : (
                                    <Link {...pageLink('ddns')} className="font-medium link underline-offset-4">
                                      {tx('remote-access', 'page.setUpDynamicDNS')}
                                    </Link>
                                  ),
                                }}
                              />
                            )}
                          </p>
                        </div>
                      </div>
                      <section aria-labelledby="reach-heading" className="flex flex-col gap-1 pt-5 pb-1.5">
                        <h3 id="reach-heading" className="text-sm font-semibold">
                          {tx('remote-access', 'page.whatDevicesCanReach')}
                        </h3>
                        <p className="text-xs text-muted-foreground">
                          {tx('remote-access', 'page.forEveryDeviceWhicheverServerItConnects')}
                        </p>
                      </section>
                      {(
                        [
                          [
                            'internet',
                            tx('remote-access', 'access.internet.label'),
                            tx('remote-access', 'access.internet.hint'),
                            'wan',
                          ],
                          ['lan', tx('remote-access', 'access.lan.label'), tx('remote-access', 'access.lan.hint'), 'lan'],
                        ] as const
                      ).map(([key, label, hint, to]) => (
                        <Field
                          key={key}
                          id={`access-${key}`}
                          label={label}
                          hint={hint}
                          why={
                            <>
                              {tx('remote-access', 'page.inTheFirewallTheForwardings')}{' '}
                              <span className="font-mono">{`${SERVER}_${to}`}</span> {tx('remote-access', 'page.and')}{' '}
                              <span className="font-mono">{`${OVPN}_${to}`}</span>.
                            </>
                          }
                        >
                          <Switch
                            id={`access-${key}`}
                            checked={form[key]}
                            onCheckedChange={(v) => {
                              set(key, v);
                            }}
                          />
                        </Field>
                      ))}
                      {data.extras.map((x) => (
                        <Field
                          key={x.id}
                          id={`access-${x.id}`}
                          label={x.label}
                          hint={tx('remote-access', 'page.itsDevicesFromAnywhereAsIfThe')}
                          why={
                            <>
                              {tx('remote-access', 'page.inTheFirewallTheForwardings')}{' '}
                              <span className="font-mono">{`${SERVER}_${x.id}`}</span> {tx('remote-access', 'page.and')}{' '}
                              <span className="font-mono">{`${OVPN}_${x.id}`}</span>
                              {carryOn(tx('remote-access', 'page.intoZone'))} {x.id}
                              {tx('remote-access', 'page.openVPNSendsDevicesARouteToIt')}
                            </>
                          }
                        >
                          <Switch
                            id={`access-${x.id}`}
                            checked={form.networks.includes(x.id)}
                            onCheckedChange={(v) => {
                              set(
                                'networks',
                                data.extras.map((e) => e.id).filter((id) => (id === x.id ? v : form.networks.includes(id))),
                              );
                            }}
                          />
                        </Field>
                      ))}
                      {(
                        [
                          ['admin', tx('remote-access', 'access.admin.label'), tx('remote-access', 'access.admin.hint'), 'input'],
                          [
                            'between',
                            tx('remote-access', 'access.between.label'),
                            tx('remote-access', 'page.devicesConnectedEitherWayReachOneAnother'),
                            'forward',
                          ],
                        ] as const
                      ).map(([key, label, hint, policy]) => (
                        <Field
                          key={key}
                          id={`access-${key}`}
                          label={label}
                          hint={hint}
                          why={
                            <>
                              <T ns="remote-access" k="page.inTheFirewallThePolicyOfZones" values={{ policy, SERVER, OVPN }} />
                            </>
                          }
                        >
                          <Switch
                            id={`access-${key}`}
                            checked={form[key]}
                            onCheckedChange={(v) => {
                              set(key, v);
                            }}
                          />
                        </Field>
                      ))}
                    </div>
                  </CardContent>
                </Card>
              </div>

              <div className="flex flex-col gap-4">
                <Card>
                  <CardHeading
                    title={tx('remote-access', 'setsUp.title')}
                    status={dirty ? tx('remote-access', 'setsUp.once') : tx('remote-access', 'setsUp.as')}
                  />
                  <CardContent className="flex flex-col gap-4">
                    <ul className="flex flex-col gap-2">
                      {describe(form, data).map((l) => (
                        <CheckItem key={l.text} yes={l.ok}>
                          {l.text}
                        </CheckItem>
                      ))}
                    </ul>
                    <p className="border-t pt-3 text-xs text-muted-foreground">
                      {tx('remote-access', 'page.itsOpenWrtsOwnWireGuardAndOpenVPNSetup')}
                      {SERVER}
                      {tx('remote-access', 'page.withAPeerPerDeviceAnd')} {OVPN}
                      {tx('remote-access', 'page.andNetworkFirewallOpenVPNsServerAndDevices')}{' '}
                      <Link {...pageLink('firewall', 'zones')} className="font-medium link underline-offset-4">
                        {tx('remote-access', 'page.firewallPage')}
                      </Link>{' '}
                      {tx('remote-access', 'page.theyreZones')} {SERVER} {tx('remote-access', 'page.and')} {OVPN}
                      {tx('remote-access', 'page.dNSFollowsThe')}{' '}
                      <Link {...pageLink('dns')} className="font-medium link underline-offset-4">
                        {tx('remote-access', 'page.dNSPage')}
                      </Link>
                      .
                    </p>
                  </CardContent>
                </Card>
                {(data.exists || data.ovpnExists) && (
                  <Button
                    variant="ghost"
                    className="self-start text-destructive hover:bg-destructive-subtle hover:text-destructive"
                    disabled={state.phase === 'applying'}
                    onClick={() => {
                      setConfirmRemove(true);
                    }}
                  >
                    <Trash2Icon />
                    {data.exists && data.ovpnExists ? tx('vpn', 'server.removeBoth') : tx('remote-access', 'remove.button')}
                  </Button>
                )}
              </div>
            </div>
          </>
        )}
      </div>
      <SaveBar
        visible={dirty}
        busy={state.phase === 'applying'}
        invalid={invalid}
        onSave={settings.save}
        onRevert={settings.discard}
      />
      {openPeer !== undefined && (
        <WgDeviceSheet
          key={openPeer.section}
          device={openPeer}
          row={rows.find((r) => r.section === openPeer.section)}
          form={form}
          saved={saved}
          data={data}
          canShow={!dirty && saved.peers.some((s) => evaluate(s, openPeer)) && saved.enabled}
          errors={errors}
          onChange={(np) => {
            set(
              'peers',
              form.peers.map((x) => (x.section === openPeer.section ? np : x)),
            );
          }}
          onRemove={() => {
            set(
              'peers',
              form.peers.filter((x) => x.section !== openPeer.section),
            );
            setOpen(undefined);
          }}
          onClose={() => {
            setOpen(undefined);
          }}
        />
      )}
      {openOvpn !== undefined && (
        <OvpnDeviceSheet
          key={openOvpn.section}
          device={openOvpn}
          row={rows.find((r) => r.section === openOvpn.section)}
          form={form}
          saved={saved}
          data={data}
          canShow={!dirty && saved.ovpnDevices.some((s) => evaluate(s, openOvpn)) && saved.ovpnEnabled}
          errors={errors}
          onChange={(nd) => {
            set(
              'ovpnDevices',
              form.ovpnDevices.map((x) => (x.section === openOvpn.section ? nd : x)),
            );
          }}
          onRemove={() => {
            set(
              'ovpnDevices',
              form.ovpnDevices.filter((x) => x.section !== openOvpn.section),
            );
            forgetOvpnFiles(client, openOvpn.section);
            setOpen(undefined);
          }}
          onClose={() => {
            setOpen(undefined);
          }}
        />
      )}
      {adding && (
        <AddSheet
          form={form}
          kind={tab}
          others={others}
          onClose={() => {
            setAdding(false);
          }}
          onAdd={addDevice}
        />
      )}
      <Dialog open={confirmRemove} onOpenChange={setConfirmRemove}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{tx('remote-access', 'remove.title')}</DialogTitle>
            <DialogDescription>
              {data.exists && data.ovpnExists
                ? tx('remote-access', 'page.bothServersGoWithEveryDeviceTheir')
                : data.ovpnExists
                  ? tx('remote-access', 'page.theOpenVPNServerGoesWithEveryDevice')
                  : tx('remote-access', 'page.theWireGuardServerGoesWithEveryDevice')}
              {dirty ? tx('remote-access', 'page.changesYouHaventSavedAreDroppedToo') : ''}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              variant="ghost"
              onClick={() => {
                setConfirmRemove(false);
              }}
            >
              {tx('remote-access', 'add.cancel')}
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                setConfirmRemove(false);
                settings.discard();
                const ports = openPorts(data.form);
                void apply(removal(data), {
                  note: `${ports === '' ? tx('remote-access', 'page.nothingWasOpen') : tx('remote-access', 'page.closed', { ports })} ${
                    data.exists && data.ovpnExists
                      ? tx('remote-access', 'page.deletedBothServersTheirDevicesAndTheir')
                      : data.ovpnExists
                        ? tx('remote-access', 'page.deletedTheOpenVPNServerItsDevicesAnd')
                        : tx('remote-access', 'page.deletedTheWireGuardServerItsDevicesAnd')
                  }`,
                });
              }}
            >
              {tx('remote-access', 'sheet.remove')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
