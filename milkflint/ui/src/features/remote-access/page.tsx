// Remote access: servers on the router that phones and laptops connect to
// from anywhere, WireGuard (wg_in) and OpenVPN (ovpn_in), either or both. It
// opens on the answer (which servers are on and on which ports, the devices
// connected, whether the internet can reach the router at all), then one
// list of devices, a side sheet each with its QR code or its file, then the
// settings: each server's switch, the address devices connect to and one set
// of switches for what both servers' devices may reach; ports, protocol and
// tunnels under More settings. "What this sets up" says in words what a save
// will do; the save result says what it did.
import { pageLink } from '@/lib/router';
import { Link } from '@tanstack/react-router';
import { TriangleAlertIcon, Trash2Icon, Undo2Icon } from 'lucide-react';
import { useQueryClient, useSuspenseQuery } from '@tanstack/react-query';
import { evaluate } from '@tanstack/react-form';
import { type ReactElement, type ReactNode, useCallback, useMemo, useRef, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { Field } from '@/components/field';
import { PageHeader } from '@/components/layout/page-header';
import { MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { PageBoundary } from '@/components/page-boundary';
import { SaveBar } from '@/components/save-bar';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Segmented } from '@/components/ui/segmented';
import { Switch } from '@/components/ui/switch';
import { explain } from '@/components/explain';
import { type ApplyState, useApply } from '@/hooks/use-apply';
import { deviceNew, type OvpnInstance, type OvpnProblem, type OvpnStatus, serverSetup } from '@/lib/api/openvpn';
import { isConnected, type WgInterface, type WgPeer } from '@/lib/api/wireguard';
import { formatDuration } from '@/lib/format';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { useLive } from '@/lib/query/use-live';
import { errorMessage } from '@/lib/utils';
import { OtherVpnsNote } from '../other-vpns-note';
import type { RunningVpn } from '../vpn-running';
import { AddSheet, Devices, OvpnDeviceSheet, WgDeviceSheet } from './devices';
import { type DeviceState, hostOf, ovpnMessage, type Row } from './rows';
import {
  describe,
  drift,
  endpointHost,
  type Kind,
  moveOvpnTo,
  moveTo,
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
  subnetOf,
  summary,
  toChanges,
  wgPortText,
} from './model';
import { Cell, CheckItem, NoWireGuard } from './parts';
import { forgetOvpnFiles, remoteAccessQueries, useNewKeys } from './queries';
import { OVPN, SERVER } from './sections';

const WG_VPN: RunningVpn = { id: SERVER, name: 'WireGuard remote access', kind: 'wireguard' };
const OVPN_VPN: RunningVpn = { id: OVPN, name: 'OpenVPN remote access', kind: 'openvpn' };

/** A WireGuard device's state from the running interface, on the router's clock. */
function wgState(peer: PeerForm, status: WgPeer | undefined, now: number, running: boolean): DeviceState {
  if (!running) return { tone: 'off', text: 'WireGuard is off' };
  if (!peer.enabled || status === undefined) return { tone: 'paused', text: 'Paused' };
  if (status.latest_handshake === 0) return { tone: 'never', text: 'Never connected yet' };
  const from = status.endpoint === null ? undefined : hostOf(status.endpoint);
  if (isConnected(status, now)) return { tone: 'connected', text: 'Connected', ...(from === undefined ? {} : { from }) };
  return { tone: 'seen', text: `Last connected ${formatDuration(now - status.latest_handshake)} ago` };
}

/** An OpenVPN device's state from the server's list of connected devices; the server says nothing of the rest. */
function ovpnState(device: OvpnDeviceForm, on: boolean, live: OvpnStatus | undefined): DeviceState {
  if (!on) return { tone: 'off', text: 'OpenVPN is off' };
  if (!device.enabled) return { tone: 'paused', text: 'Paused' };
  if (live?.installed !== true) return { tone: 'never', text: 'Can’t tell yet' };
  const client = live.instances[OVPN]?.server?.clients.find((c) => c.name === device.section);
  if (client === undefined) return { tone: 'never', text: 'Not connected' };
  return { tone: 'connected', text: 'Connected', from: hostOf(client.real) };
}

/** What went wrong on the server, as a device's owner would read it. */
function serverProblemText(code: OvpnProblem): string {
  switch (code) {
    case 'tls':
      return 'A device’s secure connection didn’t complete: an old file, or one from another router.';
    case 'cert':
      return 'A device’s certificate wasn’t accepted.';
    case 'cipher':
      return 'A device had no encryption in common with the router.';
    case 'auth':
      return 'A device was turned away.';
    case 'resolve':
    case 'connect':
    case 'other':
      return 'OpenVPN reported an error.';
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
        badge: <Badge variant="success">Reachable</Badge>,
        text: (
          <>
            Devices connect to <span className="font-mono">{host ?? data.wan.ipv4}</span>, the router’s own public address
            {form.endpoint.trim() === '' ? '' : ' (by its name)'}. Nothing needs forwarding anywhere else.
          </>
        ),
      };
    case 'private':
      return {
        badge: <Badge variant="warning">Behind another router</Badge>,
        text: `On that router${data.wan.gateway === undefined ? '' : ` (${data.wan.gateway})`}, forward ${ports} to ${data.wan.ipv4 ?? 'this router'}, or devices can’t connect from outside.`,
      };
    case 'shared':
      return {
        badge: <Badge variant="warning">Not reachable</Badge>,
        text: `Your provider shares one public address between customers (CGNAT: the internet port has ${data.wan.ipv4 ?? 'a shared address'}), so nothing outside can start a connection to this router. Ask your provider for a public IPv4 address${data.wan.ipv6 === undefined ? '' : `, or set the address devices connect to to this router’s IPv6 address (${data.wan.ipv6}) for devices that have IPv6`}.`,
      };
    case 'none':
      return { badge: <Badge variant="warning">No address</Badge>, text: 'The internet port has no IPv4 address right now.' };
  }
}

/** "WireGuard on UDP 51820 · OpenVPN on TCP 443", with a word on one that isn't up yet. */
function serversLine(saved: ServerForm, wg: WgInterface | undefined, ovpn: OvpnInstance | undefined, live: boolean): string {
  const parts: string[] = [];
  if (saved.enabled) parts.push(`WireGuard on ${wgPortText(saved)}${wg === undefined ? ' (starting)' : ''}`);
  if (saved.ovpnEnabled) parts.push(`OpenVPN on ${ovpnPortText(saved)}${live && ovpn?.running !== true ? ' (not running)' : ''}`);
  return parts.join(' · ');
}

/** The answer: which servers are on, how many devices are connected, and whether the internet can reach the router. */
function Answer({
  saved,
  data,
  rows,
  wg,
  ovpnLive,
}: {
  saved: ServerForm;
  data: ServerData;
  rows: readonly Row[];
  wg: WgInterface | undefined;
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
  const on = saved.enabled || saved.ovpnEnabled;
  const exists = data.exists || data.ovpnExists;
  const reach = reachText(saved, data);
  const extras = reachedExtras(saved, data);
  const allowed = [
    saved.internet && 'the internet through home',
    saved.lan && 'your home network',
    ...extras.map((x) => x.label),
    saved.admin && 'this router’s settings',
    saved.between && 'each other',
  ].filter((x) => x !== false);
  const problem = saved.ovpnEnabled ? ovpn?.problem : null;
  return (
    <Card className="gap-0 py-0">
      <div className="flex flex-col gap-1.5 p-5">
        <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1">
          <h2 className="text-lg font-semibold tracking-tight">
            {!on
              ? exists
                ? 'No port is open'
                : 'Not set up yet'
              : known.length === 0
                ? 'No devices yet'
                : connected === 0
                  ? `No device connected now, ${String(known.length)} set up`
                  : `${String(connected)} of ${String(known.length)} ${known.length === 1 ? 'device' : 'devices'} connected`}
          </h2>
          {/* the heading already says when it isn't set up */}
          {exists && (on ? <Badge variant="success">On</Badge> : <Badge variant="secondary">Off</Badge>)}
        </div>
        <p className="max-w-prose text-sm text-muted-foreground">
          {on
            ? `${serversLine(saved, wg, ovpn, live)}.`
            : exists
              ? 'No device can connect. Turn a server on under Settings to open its port again; the devices keep their keys.'
              : 'Add a phone or a laptop and save. Then scan its QR code in the WireGuard app, or open its file in OpenVPN’s.'}
        </p>
        {problem !== null && problem !== undefined && (
          <Note
            tone="warning"
            icon={<TriangleAlertIcon />}
            title={`OpenVPN: ${serverProblemText(problem.code)}`}
            className="mt-2"
          >
            <span className="font-mono text-xs break-all">{problem.line}</span>
          </Note>
        )}
        {saved.ovpnEnabled && live && ovpn !== undefined && !ovpn.running && (
          <Note tone="warning" icon={<TriangleAlertIcon />} className="mt-2">
            OpenVPN isn’t running.{' '}
            <Link {...pageLink('logs')} className="font-medium link underline-offset-4">
              Its log
            </Link>{' '}
            says why.
          </Note>
        )}
      </div>
      {on && (
        <div className="grid divide-y border-t md:grid-cols-2 md:divide-x md:divide-y-0">
          <Cell title="From outside" status={reach.badge}>
            <p>{reach.text}</p>
          </Cell>
          <Cell
            title="Devices can reach"
            status={
              <span className="text-sm font-medium">
                {allowed.length === 0
                  ? 'Only DNS on the router'
                  : `${String(allowed.length)} of ${String(4 + data.extras.length)}`}
              </span>
            }
          >
            <p>
              {allowed.length === 0
                ? 'Nothing else: each switch under Settings is off.'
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
        title="Remote access"
        description="Reach home from anywhere: phones and laptops connect to this router with WireGuard or OpenVPN."
      />
      <PageBoundary>
        <RemoteAccess />
      </PageBoundary>
    </>
  );
}

/** A server's switch, with the note about the VPNs already running while it's being turned on. */
function ServerSwitch({
  id,
  label,
  hint,
  why,
  status,
  checked,
  turningOn,
  disabled,
  others,
  kind,
  onChange,
}: {
  id: string;
  label: string;
  hint: string;
  why: ReactNode;
  status?: ReactNode;
  checked: boolean;
  turningOn: boolean;
  disabled: boolean;
  others: readonly RunningVpn[];
  kind: Kind;
  onChange: (v: boolean) => void;
}): ReactElement {
  return (
    <div>
      <Field id={id} label={label} hint={hint} why={why} status={status}>
        <Switch id={id} checked={checked} disabled={disabled} onCheckedChange={onChange} />
      </Field>
      {turningOn && <OtherVpnsNote others={others} kind={kind} className="pb-3.5" />}
    </div>
  );
}

function RemoteAccess(): ReactElement {
  const { data } = useSuspenseQuery(remoteAccessQueries.settings());
  const client = useQueryClient();
  // a static IP from the provider doesn't change; DHCP and PPPoE addresses can
  const fixedAddress = data.wan.proto === 'static';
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
  const status = useLive(remoteAccessQueries.status()).data;
  // OpenVPN's state only while it's set up
  const ovpnLive = useLive({ ...remoteAccessQueries.ovpnStatus(), enabled: data.ovpnExists }).data;

  const saved = data.form;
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
        setSaveError({ title: 'Couldn’t save', message: errorMessage(err) });
        return undefined;
      }
    }
    // OpenVPN's certificates, made the first time it's turned on (it's idempotent)
    if (needsOvpnSetup(f, data)) {
      try {
        await serverSetup(OVPN);
      } catch (err) {
        setSaveError({ title: 'Couldn’t turn OpenVPN on', message: ovpnMessage(err, 'make the OpenVPN server’s certificates') });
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
      if (ip === undefined) throw new Error('WireGuard’s tunnel has no address left.');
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
    if (ip === undefined) throw new Error('OpenVPN’s tunnel has no address left.');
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
      const base = { kind: 'wireguard' as const, section: p.section, label: peerLabel(p), ip: p.ip, enabled: p.enabled };
      // added here and not saved yet: nothing to say about it
      if (!saved.peers.some((x) => x.section === p.section))
        return { ...base, state: { tone: 'never', text: 'Not saved yet' }, traffic: undefined };
      return {
        ...base,
        state: wgState(p, st, now, running !== undefined),
        traffic: st === undefined || st.latest_handshake === 0 ? undefined : { down: st.tx_bytes, up: st.rx_bytes },
      };
    }),
    ...form.ovpnDevices.map((p): Row => {
      const base = { kind: 'openvpn' as const, section: p.section, label: peerLabel(p), ip: p.ip, enabled: p.enabled };
      if (!saved.ovpnDevices.some((x) => x.section === p.section))
        return { ...base, state: { tone: 'never', text: 'Not saved yet' }, traffic: undefined };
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
  const dco = ovpnLive?.instances[OVPN]?.dco;

  const moreSummary =
    errors['port'] !== undefined ||
    errors['address'] !== undefined ||
    errors['ovpnPort'] !== undefined ||
    errors['ovpnAddress'] !== undefined
      ? 'Something to fix here'
      : [
          // the servers that are on; with neither, what turning one on would use
          ...(form.enabled || !form.ovpnEnabled ? [`WireGuard ${wgPortText(form)}, ${subnetOf(form.address, form.prefix)}`] : []),
          ...((data.ovpnInstalled || data.ovpnExists) && (form.ovpnEnabled || !form.enabled)
            ? [`OpenVPN ${ovpnPortText(form)}, ${subnetOf(form.ovpnAddress, form.ovpnPrefix)}`]
            : []),
        ].join(' · ');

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
            <Answer saved={saved} data={data} rows={rows} wg={running} ovpnLive={ovpnLive} />
            {fix.length > 0 && (
              <Alert variant="warning">
                <TriangleAlertIcon />
                <AlertTitle>Changed outside this page</AlertTitle>
                <AlertDescription>
                  Some of its parts were edited in LuCI or on the Firewall page (
                  {[...new Set(fix.map((c) => ('section' in c ? c.section : c.config)))].join(', ')}). Saving here puts them back
                  as this page sets them.
                  <Button
                    variant="outline"
                    size="sm"
                    className="mt-2"
                    disabled={state.phase === 'applying'}
                    onClick={() => {
                      void apply(fix, { note: 'Put its parts back as this page sets them.' });
                    }}
                  >
                    <Undo2Icon />
                    Put back
                  </Button>
                </AlertDescription>
              </Alert>
            )}
            <div className="grid items-start gap-4 xl:grid-cols-[minmax(0,1fr)_22rem]">
              <div className="flex min-w-0 flex-col gap-4">
                <Devices
                  rows={rows}
                  onOpen={setOpen}
                  onAdd={() => {
                    setAdding(true);
                  }}
                />
                <Card>
                  <CardHeading
                    title="Settings"
                    description="Which servers run, where devices find the router, and what they may reach once connected."
                  />
                  <CardContent className="flex flex-col">
                    <div className="divide-y border-t">
                      <ServerSwitch
                        id="server-wireguard"
                        label="WireGuard"
                        hint="Fast and light on the router. Devices use the WireGuard app and scan a QR code."
                        why={
                          <>
                            OpenWrt’s own WireGuard interface, <span className="font-mono">network.{SERVER}</span>, with a peer
                            per device. Off keeps every part, turned off, and closes its port.
                          </>
                        }
                        status={data.installed ? undefined : 'Not in this router’s image: upgrade MilkFlint to get it.'}
                        checked={form.enabled}
                        turningOn={form.enabled && !saved.enabled}
                        disabled={!data.installed && !form.enabled}
                        others={others('wireguard')}
                        kind="wireguard"
                        onChange={(v) => {
                          set('enabled', v);
                        }}
                      />
                      <ServerSwitch
                        id="server-openvpn"
                        label="OpenVPN"
                        hint="For OpenVPN’s apps, or a network that blocks WireGuard. It can run over TCP."
                        why={
                          <>
                            OpenWrt’s own OpenVPN, <span className="font-mono">openvpn.{OVPN}</span>, with its certificates made
                            on this router. It costs the router more than WireGuard. Off keeps every part, turned off, and closes
                            its port.
                          </>
                        }
                        status={
                          data.ovpnInstalled || data.ovpnExists
                            ? undefined
                            : 'Not on this router yet: upgrade MilkFlint to get it.'
                        }
                        checked={form.ovpnEnabled}
                        turningOn={form.ovpnEnabled && !saved.ovpnEnabled}
                        disabled={!data.ovpnInstalled && !form.ovpnEnabled}
                        others={others('openvpn')}
                        kind="openvpn"
                        onChange={(v) => {
                          set('ovpnEnabled', v);
                        }}
                      />
                      <Field
                        id="endpoint"
                        label="Address devices connect to"
                        {...explain(
                          `Empty: this router’s internet address${data.wan.ipv4 === undefined ? '' : ` (${data.wan.ipv4})`}. ${data.ovpnInstalled || data.ovpnExists ? 'Both servers put it in' : 'It goes in'} each device’s config (its file or QR code), so it’s the address devices dial. ${
                            fixedAddress
                              ? 'Your provider gives this router a fixed address, so devices can rely on it.'
                              : 'Your provider hands this address out and can change it, and devices then stop connecting until they get a new config: use Dynamic DNS (below) or a static IP from your provider.'
                          } OpenWrt has no option for this, so MilkFlint saves it in its own settings.`,
                          ['milkflint.remote_access.endpoint'],
                        )}
                        error={errors['endpoint']}
                      >
                        <Input
                          id="endpoint"
                          value={form.endpoint}
                          placeholder={data.wan.ipv4 ?? 'home.example.com'}
                          aria-invalid={errors['endpoint'] !== undefined}
                          onChange={(e) => {
                            set('endpoint', e.target.value);
                          }}
                        />
                      </Field>
                      <div className="@container">
                        <div className="grid gap-2 py-3.5 @min-[40rem]:grid-cols-[minmax(10rem,15rem)_minmax(0,1fr)] @min-[40rem]:gap-8">
                          <p className="flex flex-wrap items-center gap-2 text-sm font-medium @min-[40rem]:pt-2">Dynamic DNS</p>
                          <p className="max-w-prose text-sm text-muted-foreground @min-[40rem]:pt-2">
                            Keeps a hostname pointing at your internet address, so devices still find home after your provider
                            changes it.{' '}
                            {fixedAddress ? (
                              'Your address is fixed, so you don’t need it.'
                            ) : (
                              <Link {...pageLink('ddns')} className="font-medium link underline-offset-4">
                                Set up Dynamic DNS
                              </Link>
                            )}
                          </p>
                        </div>
                      </div>
                      <section aria-labelledby="reach-heading" className="flex flex-col gap-1 pt-5 pb-1.5">
                        <h3 id="reach-heading" className="text-sm font-semibold">
                          What devices can reach
                        </h3>
                        <p className="text-xs text-muted-foreground">
                          For every device, whichever server it connects to. They get DNS from the router either way.
                        </p>
                      </section>
                      {(
                        [
                          [
                            'internet',
                            'Internet through home',
                            'For devices whose config sends all their traffic home: safe browsing on any Wi-Fi.',
                            'wan',
                          ],
                          [
                            'lan',
                            'Your home network',
                            'Devices, printers and drives at home, as if the device were there.',
                            'lan',
                          ],
                        ] as const
                      ).map(([key, label, hint, to]) => (
                        <Field
                          key={key}
                          id={`access-${key}`}
                          label={label}
                          hint={hint}
                          why={
                            <>
                              In the firewall: the forwardings <span className="font-mono">{`${SERVER}_${to}`}</span> and{' '}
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
                          hint="Its devices, from anywhere, as if the phone or laptop were on it."
                          why={
                            <>
                              In the firewall: the forwardings <span className="font-mono">{`${SERVER}_${x.id}`}</span> and{' '}
                              <span className="font-mono">{`${OVPN}_${x.id}`}</span> into zone {x.id}; OpenVPN sends devices a
                              route to it, and WireGuard’s “home networks only” config includes it.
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
                          [
                            'admin',
                            'This router’s settings',
                            'These pages, LuCI and SSH, from anywhere. Off, devices still get DNS from it.',
                            'input',
                          ],
                          ['between', 'Each other', 'Devices connected either way reach one another.', 'forward'],
                        ] as const
                      ).map(([key, label, hint, policy]) => (
                        <Field
                          key={key}
                          id={`access-${key}`}
                          label={label}
                          hint={hint}
                          why={
                            <>
                              In the firewall: the {policy} policy of zones {SERVER} and {OVPN}.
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
                    <MoreSettings
                      summary={moreSummary}
                      forceOpen={
                        errors['port'] !== undefined ||
                        errors['address'] !== undefined ||
                        errors['ovpnPort'] !== undefined ||
                        errors['ovpnAddress'] !== undefined
                      }
                    >
                      <Field
                        id="port"
                        label="WireGuard port"
                        hint="UDP. Devices’ configs carry it."
                        why={
                          <>
                            Changing it means giving each WireGuard device its config again. It’s{' '}
                            <span className="font-mono">listen_port</span> on interface {SERVER}, and the rule{' '}
                            <span className="font-mono">{SERVER}_port</span> that opens it.
                          </>
                        }
                        error={errors['port']}
                      >
                        <Input
                          id="port"
                          inputMode="numeric"
                          value={form.port}
                          className="max-w-32 tabular"
                          aria-invalid={errors['port'] !== undefined}
                          onChange={(e) => {
                            set('port', e.target.value.trim());
                          }}
                        />
                      </Field>
                      <Field
                        id="address"
                        label="WireGuard tunnel"
                        hint={`The router’s address inside it; devices get others in ${subnetOf(form.address, form.prefix) === '' ? 'its network' : subnetOf(form.address, form.prefix)}.`}
                        why={
                          <>
                            Changing it renumbers WireGuard’s devices, and each needs its config again. It’s{' '}
                            <span className="font-mono">addresses</span> on interface {SERVER}.
                          </>
                        }
                        error={errors['address']}
                      >
                        <Input
                          id="address"
                          value={form.address}
                          className="max-w-48 font-mono"
                          aria-invalid={errors['address'] !== undefined}
                          onChange={(e) => {
                            update(moveTo(form, e.target.value.trim()));
                          }}
                        />
                      </Field>
                      {(data.ovpnInstalled || data.ovpnExists) && (
                        <>
                          <Field
                            id="ovpn-proto"
                            label="OpenVPN protocol"
                            hint={
                              form.ovpnTcp
                                ? 'TCP gets through networks that let little else out, but it’s slower on a poor line.'
                                : 'UDP is faster. Choose TCP for networks that block it.'
                            }
                            why={
                              <>
                                Changing it means giving each OpenVPN device its file again. It’s{' '}
                                <span className="font-mono">proto</span> of <span className="font-mono">openvpn.{OVPN}</span>{' '}
                                (udp6 or tcp6-server, which take IPv4 too) and the rule{' '}
                                <span className="font-mono">{OVPN}_port</span>.
                              </>
                            }
                          >
                            <Segmented
                              id="ovpn-proto"
                              label="OpenVPN protocol"
                              value={form.ovpnTcp ? 'tcp' : 'udp'}
                              options={[
                                { value: 'udp', label: 'UDP' },
                                { value: 'tcp', label: 'TCP' },
                              ]}
                              onChange={(v) => {
                                set('ovpnTcp', v === 'tcp');
                              }}
                            />
                          </Field>
                          <Field
                            id="ovpn-port"
                            label="OpenVPN port"
                            hint={`${form.ovpnTcp ? 'TCP' : 'UDP'}. Devices’ files carry it.`}
                            why={
                              <>
                                Changing it means giving each OpenVPN device its file again. It’s{' '}
                                <span className="font-mono">port</span> of <span className="font-mono">openvpn.{OVPN}</span>, and
                                the rule <span className="font-mono">{OVPN}_port</span> that opens it.
                              </>
                            }
                            error={errors['ovpnPort']}
                          >
                            <Input
                              id="ovpn-port"
                              inputMode="numeric"
                              value={form.ovpnPort}
                              className="max-w-32 tabular"
                              aria-invalid={errors['ovpnPort'] !== undefined}
                              onChange={(e) => {
                                set('ovpnPort', e.target.value.trim());
                              }}
                            />
                          </Field>
                          <Field
                            id="ovpn-address"
                            label="OpenVPN tunnel"
                            hint={`The router’s address inside it, the first of its network; devices get others in ${subnetOf(form.ovpnAddress, form.ovpnPrefix) === '' ? 'its network' : subnetOf(form.ovpnAddress, form.ovpnPrefix)}.`}
                            why={
                              <>
                                Changing it renumbers OpenVPN’s devices; they get their new addresses when they next connect. It’s{' '}
                                <span className="font-mono">server</span> of <span className="font-mono">openvpn.{OVPN}</span>,
                                and each device’s <span className="font-mono">ip</span>.
                              </>
                            }
                            error={errors['ovpnAddress']}
                          >
                            <Input
                              id="ovpn-address"
                              value={form.ovpnAddress}
                              className="max-w-48 font-mono"
                              aria-invalid={errors['ovpnAddress'] !== undefined}
                              onChange={(e) => {
                                update(moveOvpnTo(form, e.target.value.trim()));
                              }}
                            />
                          </Field>
                          <Field
                            id="ovpn-dco"
                            label="OpenVPN kernel offload"
                            why={
                              <>
                                With its data channel offload (DCO), the kernel’s <span className="font-mono">ovpn</span> module
                                carries OpenVPN’s traffic rather than the openvpn program, which costs the router less. OpenVPN
                                uses it by itself where its settings allow; there’s nothing to set.
                              </>
                            }
                          >
                            <span id="ovpn-dco" className="py-2 text-sm text-muted-foreground">
                              {ovpnLive?.installed === true && !ovpnLive.dco_available
                                ? 'Not available: this router’s kernel has no OpenVPN module.'
                                : dco === true
                                  ? 'On: the kernel carries its traffic.'
                                  : dco === false
                                    ? 'Off: the openvpn program carries its traffic.'
                                    : 'Shows while OpenVPN runs.'}
                            </span>
                          </Field>
                        </>
                      )}
                    </MoreSettings>
                  </CardContent>
                </Card>
              </div>

              <div className="flex flex-col gap-4">
                <Card>
                  <CardHeading title="What this sets up" status={dirty ? 'Once saved.' : 'As saved.'} />
                  <CardContent className="flex flex-col gap-4">
                    <ul className="flex flex-col gap-2">
                      {describe(form, data).map((l) => (
                        <CheckItem key={l.text} yes={l.ok}>
                          {l.text}
                        </CheckItem>
                      ))}
                    </ul>
                    <p className="border-t pt-3 text-xs text-muted-foreground">
                      It’s OpenWrt’s own WireGuard and OpenVPN setup, so LuCI shows it too: Network → Interfaces ({SERVER}, with a
                      peer per device, and {OVPN}) and Network → Firewall; OpenVPN’s server and devices are in
                      /etc/config/openvpn. On the{' '}
                      <Link {...pageLink('firewall', 'zones')} className="font-medium link underline-offset-4">
                        Firewall page
                      </Link>{' '}
                      they’re zones {SERVER} and {OVPN}; DNS follows the{' '}
                      <Link {...pageLink('dns')} className="font-medium link underline-offset-4">
                        DNS page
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
                    Remove remote access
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
          data={data}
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
            <DialogTitle>Remove remote access?</DialogTitle>
            <DialogDescription>
              {data.exists && data.ovpnExists
                ? 'Both servers go, with every device, their firewall zones and rules, here and in LuCI, and every device’s config stops working. OpenVPN’s certificates stay on the router, but no removed device can connect with them again. To only pause a server, turn it off instead.'
                : data.ovpnExists
                  ? 'The OpenVPN server goes, with every device, its firewall zone and rules, here and in LuCI, and every device’s file stops working. Its certificates stay on the router, but no removed device can connect with them again. To only pause it, turn it off instead.'
                  : 'The WireGuard server goes, with every device, its firewall zone and rules, here and in LuCI, and every device’s config stops working. To only pause it, turn it off instead.'}
              {dirty ? ' Changes you haven’t saved are dropped too.' : ''}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              variant="ghost"
              onClick={() => {
                setConfirmRemove(false);
              }}
            >
              Cancel
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                setConfirmRemove(false);
                settings.discard();
                const ports = openPorts(data.form);
                void apply(removal(data), {
                  note: `${ports === '' ? 'Nothing was open.' : `Closed ${ports}.`} ${
                    data.exists && data.ovpnExists
                      ? 'Deleted both servers, their devices and their firewall zones and rules. OpenVPN’s certificates stay on the router.'
                      : data.ovpnExists
                        ? 'Deleted the OpenVPN server, its devices and its firewall zone and rules. Its certificates stay on the router.'
                        : 'Deleted the WireGuard server, its devices and its firewall zone and rules.'
                  }`,
                });
              }}
            >
              Remove
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
