// Remote access's devices: one list for both servers, each row saying which
// app the device uses (WireGuard or OpenVPN); a row opens the device's side
// sheet, with its QR code and .conf (WireGuard) or its .ovpn file (OpenVPN)
// once saved, and Add a device asks which app it uses.
import { useQuery } from '@tanstack/react-query';
import {
  CheckIcon,
  ChevronDownIcon,
  ChevronRightIcon,
  CopyIcon,
  DownloadIcon,
  FileKeyIcon,
  InfoIcon,
  LoaderCircleIcon,
  PlusIcon,
  QrCodeIcon,
  Trash2Icon,
  TriangleAlertIcon,
} from 'lucide-react';
import { type ReactElement, type ReactNode, useEffect, useId, useMemo, useRef, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { copyText } from '@/lib/clipboard';
import { type Column, DataTable } from '@/components/data-table';
import { EditorSheet } from '@/components/editor-sheet';
import { Field } from '@/components/field';
import { Note } from '@/components/note';
import { ChoiceCards } from '@/components/page-kit';
import { QrCode } from '@/components/qr-code';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Switch } from '@/components/ui/switch';
import { deviceConfig, ovpnFileName } from '@/lib/api/openvpn';
import { cn, errorMessage } from '@/lib/utils';
import { OtherVpnsNote } from '../other-vpns-note';
import type { RunningVpn } from '../vpn-running';
import {
  confFileName,
  type Errors,
  type Kind,
  type OvpnDeviceForm,
  ovpnTarget,
  type PeerForm,
  peerConfig,
  peerLabel,
  type ServerData,
  type ServerForm,
  subnetOf,
} from './model';
import { Traffic } from './parts';
import { KIND_NAME, ovpnMessage, type Row, type Tone } from './rows';
import { remoteAccessQueries } from './queries';
import { OVPN, SERVER } from './sections';

function StateBadge({ tone, text }: { tone: Tone; text: string }): ReactElement {
  return (
    <Badge variant={tone === 'connected' ? 'success' : tone === 'seen' || tone === 'never' ? 'outline' : 'secondary'}>
      {text}
    </Badge>
  );
}

function From({ from }: { from: string }): ReactElement {
  return (
    <span className="text-xs text-muted-foreground">
      from <span className="font-mono">{from}</span>
    </span>
  );
}

/** The columns; the last is a row's open button (the row opens it too). */
function columns(onOpen: (section: string) => void): Column<Row>[] {
  return [
    {
      label: 'Device',
      cell: (r) => <span className="block truncate">{r.label}</span>,
      className: 'max-w-64 font-medium',
    },
    { label: 'Type', cell: (r) => KIND_NAME[r.kind] },
    { label: 'Address', cell: (r) => <span className="font-mono text-xs">{r.ip}</span> },
    {
      label: 'Now',
      cell: ({ state }) => (
        <span className="flex flex-wrap items-center gap-x-2 gap-y-1">
          <StateBadge tone={state.tone} text={state.text} />
          {state.from !== undefined && <From from={state.from} />}
        </span>
      ),
    },
    {
      label: 'Carried',
      cell: ({ traffic }) => (traffic === undefined ? '–' : <Traffic down={traffic.down} up={traffic.up} />),
      className: 'text-xs text-muted-foreground',
    },
    {
      label: 'Open',
      hidden: true,
      cell: (r) => (
        <Button
          variant="ghost"
          size="sm"
          aria-label={`Open ${r.label}`}
          onClick={(e) => {
            e.stopPropagation();
            onOpen(r.section);
          }}
        >
          {r.kind === 'wireguard' ? <QrCodeIcon /> : <FileKeyIcon />}
          <ChevronRightIcon />
        </Button>
      ),
      className: 'py-1.5 text-right',
    },
  ];
}

/** Both servers' devices, WireGuard's then OpenVPN's, each in the config's order: a table on a wide screen, a list on a phone. */
export function Devices({
  rows,
  onOpen,
  onAdd,
}: {
  rows: readonly Row[];
  onOpen: (section: string) => void;
  onAdd: () => void;
}): ReactElement {
  const cols = useMemo(() => columns(onOpen), [onOpen]);
  return (
    <Card className="pb-0">
      <CardHeading
        title="Devices"
        description={
          rows.length === 0
            ? 'Each phone or laptop that connects, with keys of its own.'
            : 'Each with keys of its own. Open one for its QR code or its file.'
        }
        action={
          <Button variant="outline" size="sm" onClick={onAdd}>
            <PlusIcon />
            Add a device
          </Button>
        }
      />
      <div className="border-t">
        <DataTable
          label="Devices"
          columns={cols}
          rows={rows}
          rowKey={(r) => r.section}
          empty="No device is set up. Add one, save, then scan its QR code in the WireGuard app or open its file in OpenVPN’s."
          framed={false}
          wide="md"
          rowProps={(r) => ({
            onClick: () => {
              onOpen(r.section);
            },
            className: cn('cursor-pointer', !r.enabled && 'text-muted-foreground'),
          })}
          card={(r) => (
            <button
              type="button"
              onClick={() => {
                onOpen(r.section);
              }}
              className="flex w-full cursor-pointer items-center gap-3 px-5 py-3 text-left hover:bg-muted/60"
            >
              <span className="flex min-w-0 flex-1 flex-col gap-1.5">
                <span className="flex min-w-0 items-baseline gap-2">
                  <span className="truncate text-sm font-medium">{r.label}</span>
                  <span className="shrink-0 font-mono text-xs text-muted-foreground">{r.ip}</span>
                </span>
                <span className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground">
                  <span>{KIND_NAME[r.kind]}</span>
                  <StateBadge tone={r.state.tone} text={r.state.text} />
                  {r.traffic !== undefined && <Traffic down={r.traffic.down} up={r.traffic.up} />}
                </span>
              </span>
              <ChevronRightIcon className="size-4 shrink-0 text-muted-foreground" aria-hidden />
            </button>
          )}
        />
      </div>
    </Card>
  );
}

function save(text: string, name: string): void {
  const url = URL.createObjectURL(new Blob([text], { type: 'text/plain' }));
  const a = document.createElement('a');
  a.href = url;
  a.download = name;
  a.click();
  URL.revokeObjectURL(url);
}

/** "Send all its traffic through home": the two configs a device can have. */
function Everything({ id, on, onChange }: { id: string; on: boolean; onChange: (v: boolean) => void }): ReactElement {
  return (
    <Field
      id={id}
      label="Send all its traffic through home"
      hint={
        on
          ? 'Safe on any Wi-Fi: everything goes through your connection.'
          : 'Only your home networks go through; the rest goes out where the device is.'
      }
    >
      <Switch id={id} checked={on} onCheckedChange={onChange} />
    </Field>
  );
}

/** A WireGuard device's config for its app: QR code, the text, a download. */
function WgConnect({ peer, form, data }: { peer: PeerForm; form: ServerForm; data: ServerData }): ReactElement {
  const [everything, setEverything] = useState(true);
  const conf = peerConfig(peer, form, data, everything);
  return (
    <div className="flex flex-col gap-4">
      <p className="text-sm text-muted-foreground">
        In the WireGuard app, add a tunnel, then scan this code or import the file.
        {conf !== undefined &&
          (peer.presharedKey === ''
            ? ' Both contain the device’s private key. Keep them private.'
            : ' Both contain the device’s private key and preshared key. Keep them private.')}
      </p>
      <Everything id="conf-everything" on={everything} onChange={setEverything} />
      {conf === undefined ? (
        <Note tone="warning" icon={<TriangleAlertIcon />}>
          {peer.privateKey === ''
            ? 'It was set up elsewhere with only its public key, so its config can’t be made here: its own device has it.'
            : 'There’s no address for devices to connect to yet: the internet port has none. Set one under “Address devices connect to”.'}
        </Note>
      ) : (
        <>
          <div className="flex justify-center">
            <QrCode
              text={conf}
              label={`QR code with the WireGuard config for ${peerLabel(peer)}`}
              className="size-64 max-w-full rounded-lg border"
            />
          </div>
          <pre className="overflow-x-auto rounded-lg border bg-muted p-3 font-mono text-xs leading-relaxed select-all">
            {conf}
          </pre>
          <Button
            variant="outline"
            className="self-start"
            onClick={() => {
              save(conf, confFileName(peer));
            }}
          >
            <DownloadIcon />
            Download {confFileName(peer)}
          </Button>
        </>
      )}
    </div>
  );
}

/** A Copy button that says it copied for a moment. */
function CopyFile({ text }: { text: string }): ReactElement {
  const [copied, setCopied] = useState(false);
  const timer = useRef<number | undefined>(undefined);
  useEffect(
    () => () => {
      window.clearTimeout(timer.current);
    },
    [],
  );
  return (
    <Button
      variant="outline"
      onClick={(e) => {
        if (!copyText(text, e.currentTarget.parentElement ?? document.body)) return;
        setCopied(true);
        window.clearTimeout(timer.current);
        timer.current = window.setTimeout(() => {
          setCopied(false);
        }, 1500);
      }}
    >
      {copied ? <CheckIcon /> : <CopyIcon />}
      {copied ? 'Copied' : 'Copy'}
    </Button>
  );
}

/** An OpenVPN device's .ovpn, made here from its certificate on the router: download, copy, and how to import it. */
function OvpnConnect({ device, form, data }: { device: OvpnDeviceForm; form: ServerForm; data: ServerData }): ReactElement {
  const [everything, setEverything] = useState(true);
  const [shown, setShown] = useState(false);
  const panel = useId();
  const files = useQuery(remoteAccessQueries.ovpnFiles(device.section));
  const target = ovpnTarget(device, form, data);
  const text =
    files.data === undefined || target === undefined ? undefined : deviceConfig({ files: files.data, ...target, everything });
  const name = ovpnFileName(peerLabel(device));
  let body: ReactNode;
  if (target === undefined)
    body = (
      <Note tone="warning" icon={<TriangleAlertIcon />}>
        There’s no address for devices to connect to yet: the internet port has none. Set one under “Address devices connect to”.
      </Note>
    );
  else if (files.isPending)
    body = (
      <p className="flex items-center gap-2 text-sm text-muted-foreground">
        <LoaderCircleIcon className="size-4 animate-spin" aria-hidden />
        Getting its certificate from the router…
      </p>
    );
  else if (files.isError)
    body = (
      <Note tone="destructive" icon={<TriangleAlertIcon />}>
        {ovpnMessage(files.error, 'give its certificate')}
      </Note>
    );
  else if (text === undefined)
    body = (
      <Note tone="warning" icon={<TriangleAlertIcon />}>
        The router has no certificate for it (it was set up elsewhere, or its files were removed). Remove it and add it again.
      </Note>
    );
  else
    body = (
      <>
        <div className="flex flex-wrap gap-2">
          <Button
            onClick={() => {
              save(text, name);
            }}
          >
            <DownloadIcon />
            Download {name}
          </Button>
          <CopyFile text={text} />
        </div>
        <button
          type="button"
          aria-expanded={shown}
          aria-controls={panel}
          onClick={() => {
            setShown((s) => !s);
          }}
          className="inline-flex w-fit cursor-pointer items-center gap-1 rounded-sm text-sm font-medium link"
        >
          {shown ? 'Hide the file' : 'Show the file'}
          <ChevronDownIcon className={cn('size-4 transition-transform duration-fast', shown && 'rotate-180')} aria-hidden />
        </button>
        <pre
          id={panel}
          hidden={!shown}
          className="max-h-80 overflow-auto rounded-lg border bg-muted p-3 font-mono text-xs leading-relaxed select-all"
        >
          {text}
        </pre>
      </>
    );
  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-col gap-2 text-sm text-muted-foreground">
        <p>
          Import this file in OpenVPN Connect (App Store, Google Play, openvpn.net for computers), Tunnelblick on a Mac or OpenVPN
          for Android. It holds the device’s own key, so keep it to that device.
        </p>
        <p>On a phone: download it and open it, or share it to OpenVPN Connect. It’s too long for a QR code.</p>
      </div>
      <Everything id="ovpn-everything" on={everything} onChange={setEverything} />
      {body}
    </div>
  );
}

/** What a device's sheet shows under its name: its state, where from, what it carried. */
function stateLine(row: Row | undefined): ReactNode {
  if (row === undefined) return undefined;
  return (
    <span className="inline-flex flex-wrap items-center gap-x-2 gap-y-1">
      {KIND_NAME[row.kind]} · {row.state.text}
      {row.state.from !== undefined && <From from={row.state.from} />}
      {row.traffic !== undefined && <Traffic down={row.traffic.down} up={row.traffic.up} />}
    </span>
  );
}

/** The parts every device's sheet has: its name, whether it may connect, its address, and how to connect it. */
function SheetBody({
  at,
  label,
  name,
  enabled,
  ip,
  subnet,
  why,
  pausedHint,
  canShow,
  connect,
  later,
  errors,
  onName,
  onEnabled,
  onIp,
  extra,
}: {
  at: string;
  label: string;
  name: string;
  enabled: boolean;
  ip: string;
  subnet: string;
  why: ReactNode;
  pausedHint: string;
  canShow: boolean;
  connect: ReactNode;
  /** why its config isn't shown yet */
  later: string;
  errors: Errors;
  onName: (v: string) => void;
  onEnabled: (v: boolean) => void;
  onIp: (v: string) => void;
  extra?: ReactNode;
}): ReactElement {
  const section = (
    <section className={cn('flex flex-col gap-3', !canShow && 'border-t pt-4')} aria-labelledby={`${at}-conf`}>
      <h3 id={`${at}-conf`} className="text-sm font-semibold">
        Connect it
      </h3>
      {canShow ? (
        connect
      ) : (
        <Note tone="info" icon={<InfoIcon />}>
          {later}
        </Note>
      )}
    </section>
  );
  return (
    <div className="flex flex-col gap-6 px-6 py-4">
      {canShow && section}
      <div className={cn('divide-y', canShow && 'border-t')}>
        <Field id={`${at}-name`} label="Name" hint="What this page calls it." error={errors[`${at}-name`]}>
          <Input
            id={`${at}-name`}
            value={name}
            placeholder={label}
            maxLength={40}
            aria-invalid={errors[`${at}-name`] !== undefined}
            onChange={(e) => {
              onName(e.target.value);
            }}
          />
        </Field>
        <Field id={`${at}-enabled`} label="May connect" hint={pausedHint}>
          <Switch id={`${at}-enabled`} checked={enabled} onCheckedChange={onEnabled} />
        </Field>
        <Field id={`${at}-ip`} label="Address in the tunnel" status={`In ${subnet}.`} why={why} error={errors[`${at}-ip`]}>
          {errors[`${at}-ip`] === undefined ? (
            <span className="py-2 font-mono text-sm">{ip}</span>
          ) : (
            <Input
              id={`${at}-ip`}
              value={ip}
              aria-invalid
              className="max-w-48 font-mono"
              onChange={(e) => {
                onIp(e.target.value.trim());
              }}
            />
          )}
        </Field>
        {extra}
      </div>
      {!canShow && section}
    </div>
  );
}

interface SheetProps<T> {
  device: T;
  row: Row | undefined;
  form: ServerForm;
  saved: ServerForm;
  data: ServerData;
  canShow: boolean;
  errors: Errors;
  onChange: (d: T) => void;
  onRemove: () => void;
  onClose: () => void;
}

function RemoveButton({ onRemove }: { onRemove: () => void }): ReactElement {
  return (
    <Button variant="ghost" className="text-destructive hover:bg-destructive-subtle hover:text-destructive" onClick={onRemove}>
      <Trash2Icon />
      Remove
    </Button>
  );
}

/** A WireGuard device's sheet. Edits go into the page's form, saved with the save bar. */
export function WgDeviceSheet({
  device: peer,
  row,
  form,
  saved,
  data,
  canShow,
  errors,
  onChange,
  onRemove,
  onClose,
}: SheetProps<PeerForm>): ReactElement {
  const at = `peer-${peer.section}`;
  return (
    <EditorSheet
      title={peerLabel(peer)}
      description={stateLine(row)}
      status={<RemoveButton onRemove={onRemove} />}
      actions={<Button onClick={onClose}>Done</Button>}
      onClose={onClose}
    >
      <SheetBody
        at={at}
        label={peerLabel(peer)}
        name={peer.name}
        enabled={peer.enabled}
        ip={peer.ip}
        subnet={subnetOf(form.address, form.prefix)}
        why={
          <>
            Its <span className="font-mono">allowed_ips</span> on peer <span className="font-mono">{peer.section}</span> of{' '}
            {SERVER}
            {peer.otherIps.length > 0 ? `, with ${peer.otherIps.join(', ')} kept as set in LuCI` : ''}.
          </>
        }
        pausedHint="Off pauses it: its key stops working until you turn it back on."
        canShow={canShow}
        connect={<WgConnect peer={peer} form={saved} data={data} />}
        later={
          !saved.enabled && saved.peers.some((p) => p.section === peer.section)
            ? 'Its QR code and config file show here while the WireGuard server is on.'
            : 'Save first: its QR code and config file show here once the settings are saved.'
        }
        errors={errors}
        onName={(v) => {
          onChange({ ...peer, name: v });
        }}
        onEnabled={(v) => {
          onChange({ ...peer, enabled: v });
        }}
        onIp={(v) => {
          onChange({ ...peer, ip: v });
        }}
        extra={
          errors[`${at}-key`] !== undefined && <p className="py-3 text-xs font-medium text-destructive">{errors[`${at}-key`]}</p>
        }
      />
    </EditorSheet>
  );
}

/** An OpenVPN device's sheet. Edits go into the page's form, saved with the save bar. */
export function OvpnDeviceSheet({
  device,
  row,
  form,
  saved,
  data,
  canShow,
  errors,
  onChange,
  onRemove,
  onClose,
}: SheetProps<OvpnDeviceForm>): ReactElement {
  return (
    <EditorSheet
      title={peerLabel(device)}
      description={stateLine(row)}
      status={<RemoveButton onRemove={onRemove} />}
      actions={<Button onClick={onClose}>Done</Button>}
      onClose={onClose}
    >
      <SheetBody
        at={`ovpn-${device.section}`}
        label={peerLabel(device)}
        name={device.name}
        enabled={device.enabled}
        ip={device.ip}
        subnet={subnetOf(form.ovpnAddress, form.ovpnPrefix)}
        why={
          <>
            Its <span className="font-mono">ip</span> in <span className="font-mono">openvpn.{device.section}</span>, which the
            router turns into its <span className="font-mono">ifconfig-push</span> in {OVPN}’s client config directory. Its
            certificate is named {device.section}.
          </>
        }
        pausedHint="Off pauses it: the server turns its certificate away until you turn it back on. If it’s connected, the server restarts to send it away, and other OpenVPN devices reconnect within a few seconds."
        canShow={canShow}
        connect={<OvpnConnect device={device} form={saved} data={data} />}
        later={
          !saved.ovpnEnabled && saved.ovpnDevices.some((p) => p.section === device.section)
            ? 'Its file shows here while the OpenVPN server is on.'
            : 'Save first: its file shows here once the settings are saved.'
        }
        errors={errors}
        onName={(v) => {
          onChange({ ...device, name: v });
        }}
        onEnabled={(v) => {
          onChange({ ...device, enabled: v });
        }}
        onIp={(v) => {
          onChange({ ...device, ip: v });
        }}
      />
    </EditorSheet>
  );
}

/** Adding a device: its name and which app it uses; one of a server that's off turns that server on. */
export function AddSheet({
  form,
  data,
  others,
  onClose,
  onAdd,
}: {
  form: ServerForm;
  data: ServerData;
  /** the VPNs that will run besides the one this device's server is */
  others: (kind: Kind) => RunningVpn[];
  onClose: () => void;
  onAdd: (name: string, kind: Kind) => Promise<void>;
}): ReactElement {
  const [name, setName] = useState('');
  const [kind, setKind] = useState<Kind>(data.installed || !data.ovpnInstalled ? 'wireguard' : 'openvpn');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const off = kind === 'wireguard' ? !form.enabled : !form.ovpnEnabled;
  const add = async (): Promise<void> => {
    setBusy(true);
    setError(undefined);
    try {
      await onAdd(name.trim(), kind);
      onClose();
    } catch (err) {
      setError(kind === 'openvpn' ? ovpnMessage(err, 'make its certificate') : errorMessage(err));
    } finally {
      setBusy(false);
    }
  };
  return (
    <EditorSheet
      title="Add a device"
      description="Each phone or laptop gets keys of its own, made on the router, so pausing or removing one leaves the others’ keys working."
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button disabled={name.trim() === '' || busy} onClick={() => void add()}>
            {busy && <LoaderCircleIcon className="animate-spin" />}
            Add
          </Button>
        </>
      }
      onClose={onClose}
    >
      <div className="flex flex-col gap-5 px-6 py-4">
        <div className="-my-3.5">
          <Field id="new-peer-name" label="Name" hint="What this page calls it, e.g. Sam’s phone.">
            <Input
              id="new-peer-name"
              value={name}
              maxLength={40}
              onChange={(e) => {
                setName(e.target.value);
              }}
              onKeyDown={(e) => {
                if (e.key === 'Enter' && name.trim() !== '' && !busy) void add();
              }}
            />
          </Field>
        </div>
        <section className="flex flex-col gap-3 border-t pt-4" aria-labelledby="new-peer-app">
          <h3 id="new-peer-app" className="text-sm font-medium">
            Which app it uses
          </h3>
          <ChoiceCards
            label="Which app it uses"
            value={kind}
            onChange={(next) => {
              setKind(next);
              setError(undefined);
            }}
            options={[
              {
                value: 'wireguard',
                label: 'WireGuard',
                badge: <Badge>Recommended</Badge>,
                hint: 'Faster and lighter on the router. The WireGuard app scans a QR code.',
                disabled: !data.installed,
              },
              {
                value: 'openvpn',
                label: 'OpenVPN',
                hint: data.ovpnInstalled
                  ? 'For OpenVPN Connect, Tunnelblick or OpenVPN for Android, or a network that blocks WireGuard. It can run over TCP.'
                  : 'Not on this router yet: upgrade MilkFlint to get it.',
                disabled: !data.ovpnInstalled,
              },
            ]}
          />
          {kind === 'wireguard' && (
            <p className="text-sm text-muted-foreground">
              The router generates a new Curve25519 key pair and a separate 256-bit preshared key for each WireGuard device.
            </p>
          )}
          {off && (
            <div className="flex flex-col gap-3">
              <Note tone="info" icon={<InfoIcon />}>
                Adding it turns the {KIND_NAME[kind]} server on
                {kind === 'openvpn' ? `, on ${form.ovpnTcp ? 'TCP' : 'UDP'} port ${form.ovpnPort}` : `, on UDP port ${form.port}`}
                .
              </Note>
              <OtherVpnsNote others={others(kind)} kind={kind} />
            </div>
          )}
        </section>
        <div role="alert" className="empty:hidden">
          {error !== undefined && (
            <Note tone="destructive" icon={<TriangleAlertIcon />} title="Couldn’t add it">
              {error}
            </Note>
          )}
        </div>
      </div>
    </EditorSheet>
  );
}
