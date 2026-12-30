import { tx } from '@/i18n/core';
import { carryOn } from '@/i18n/intl';
import { T } from '@/i18n/react';
// Each server tab lists its own devices. Add always uses that tab's protocol.
// A saved device opens its app's QR code or configuration file.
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
import { fitsQr } from '@/lib/qr';
import { validAwg } from '@/lib/api/amneziawg';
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

// Protocol names and configuration keys are literal, including in the translated help.
const technical = { allowedIps: 'allowed_ips', ip: 'ip', ifconfigPush: 'ifconfig-push' } as const;

const protocolOf = (r: Row): string => (r.amneziawg === true ? 'AmneziaWG' : KIND_NAME[r.kind]);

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
      {tx('remote-access', 'devices.from')} <span className="font-mono">{from}</span>
    </span>
  );
}

/** The columns; the last is a row's open button (the row opens it too). */
function columns(onOpen: (section: string) => void): Column<Row>[] {
  return [
    {
      label: tx('remote-access', 'devices.column.device'),
      cell: (r) => <span className="block truncate">{r.label}</span>,
      className: 'max-w-64 font-medium',
    },
    { label: tx('remote-access', 'devices.type'), cell: (r) => protocolOf(r) },
    { label: tx('remote-access', 'devices.column.address'), cell: (r) => <span className="font-mono text-xs">{r.ip}</span> },
    {
      label: tx('remote-access', 'devices.column.now'),
      cell: ({ state }) => (
        <span className="flex flex-wrap items-center gap-x-2 gap-y-1">
          <StateBadge tone={state.tone} text={state.text} />
          {state.from !== undefined && <From from={state.from} />}
        </span>
      ),
    },
    {
      label: tx('remote-access', 'devices.column.carried'),
      cell: ({ traffic }) => (traffic === undefined ? '–' : <Traffic down={traffic.down} up={traffic.up} />),
      className: 'text-xs text-muted-foreground',
    },
    {
      label: tx('remote-access', 'devices.column.open'),
      hidden: true,
      cell: (r) => (
        <Button
          variant="ghost"
          size="sm"
          aria-label={tx('remote-access', 'devices.open2', { label: r.label })}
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

/** The selected server's devices, each in the config's order: a table on a wide screen, a list on a phone. */
export function Devices({
  rows,
  onOpen,
  onAdd,
  disabled,
}: {
  disabled: boolean;
  rows: readonly Row[];
  onOpen: (section: string) => void;
  onAdd: () => void;
}): ReactElement {
  const cols = useMemo(() => columns(onOpen), [onOpen]);
  return (
    <Card className="pb-0">
      <CardHeading
        title={tx('remote-access', 'devices.title')}
        description={
          rows.length === 0
            ? tx('remote-access', 'devices.descriptionEmpty')
            : tx('remote-access', 'devices.eachWithKeysOfItsOwnOpen')
        }
        action={
          <Button variant="outline" size="sm" onClick={onAdd} disabled={disabled}>
            <PlusIcon />
            {tx('remote-access', 'devices.add')}
          </Button>
        }
      />
      <div className="border-t">
        <DataTable
          label={tx('remote-access', 'devices.title')}
          columns={cols}
          rows={rows}
          rowKey={(r) => r.section}
          empty={tx('remote-access', 'answer.heading.noDevices')}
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
                  <span>{protocolOf(r)}</span>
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
      label={tx('remote-access', 'config.everything.label')}
      hint={on ? tx('remote-access', 'config.everything.on') : tx('remote-access', 'devices.onlyYourHomeNetworksGoThroughThe')}
    >
      <Switch id={id} checked={on} onCheckedChange={onChange} />
    </Field>
  );
}

/** A WireGuard device's config for its app: QR code, the text, a download. */
function WgConnect({ peer, form, data }: { peer: PeerForm; form: ServerForm; data: ServerData }): ReactElement {
  const [everything, setEverything] = useState(true);
  const conf = peerConfig(peer, form, data, everything);
  const canScan = conf !== undefined && fitsQr(conf);
  if (form.awg !== undefined && !validAwg(form.awg))
    return (
      <Note tone="warning" icon={<TriangleAlertIcon />}>
        {tx('vpn', 'awg.invalid')}
      </Note>
    );
  return (
    <div className="flex flex-col gap-4">
      <p className="text-sm text-muted-foreground">
        {conf !== undefined && !canScan
          ? tx('vpn', 'server.fileOnly')
          : form.awg === undefined
            ? tx('remote-access', 'devices.inTheWireGuardAppAddATunnel')
            : tx('vpn', 'awg.app')}
        {canScan &&
          (peer.presharedKey === ''
            ? tx('remote-access', 'devices.bothContainTheDevicesPrivateKeyKeep')
            : tx('remote-access', 'devices.bothContainTheDevicesPrivateKeyAnd'))}
      </p>
      <Everything id="conf-everything" on={everything} onChange={setEverything} />
      {conf === undefined ? (
        <Note tone="warning" icon={<TriangleAlertIcon />}>
          {peer.privateKey === '' ? tx('remote-access', 'config.noKey') : tx('remote-access', 'config.noEndpoint')}
        </Note>
      ) : (
        <>
          {canScan && (
            <div className="flex justify-center">
              <QrCode
                text={conf}
                label={tx('remote-access', 'devices.qRCodeWithTheWireGuardConfigFor', {
                  value: peerLabel(peer),
                  protocol: form.awg === undefined ? 'WireGuard' : 'AmneziaWG',
                })}
                className="size-64 max-w-full rounded-lg border"
              />
            </div>
          )}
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
            {tx('remote-access', 'devices.download')} {confFileName(peer)}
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
      {copied ? tx('remote-access', 'devices.copied') : tx('remote-access', 'devices.copy')}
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
        {tx('remote-access', 'config.noEndpoint')}
      </Note>
    );
  else if (files.isPending)
    body = (
      <p className="flex items-center gap-2 text-sm text-muted-foreground">
        <LoaderCircleIcon className="size-4 animate-spin" aria-hidden />
        {tx('remote-access', 'devices.gettingItsCertificateFromTheRouter')}
      </p>
    );
  else if (files.isError)
    body = (
      <Note tone="destructive" icon={<TriangleAlertIcon />}>
        {ovpnMessage(files.error, tx('remote-access', 'devices.giveItsCertificate'))}
      </Note>
    );
  else if (text === undefined)
    body = (
      <Note tone="warning" icon={<TriangleAlertIcon />}>
        {tx('remote-access', 'devices.theRouterHasNoCertificateForIt')}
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
            {tx('remote-access', 'devices.download')} {name}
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
          {shown ? tx('remote-access', 'devices.hideTheFile') : tx('remote-access', 'devices.showTheFile')}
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
        <p>{tx('remote-access', 'devices.importThisFileInOpenVPNConnectApp')}</p>
        <p>{tx('remote-access', 'devices.onAPhoneDownloadItAndOpen')}</p>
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
      {protocolOf(row)} · {row.state.text}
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
        {tx('remote-access', 'sheet.connect')}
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
        <Field
          id={`${at}-name`}
          label={tx('remote-access', 'sheet.name.label')}
          hint={tx('remote-access', 'sheet.name.hint')}
          error={errors[`${at}-name`]}
        >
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
        <Field id={`${at}-enabled`} label={tx('remote-access', 'sheet.enabled.label')} hint={pausedHint}>
          <Switch id={`${at}-enabled`} checked={enabled} onCheckedChange={onEnabled} />
        </Field>
        <Field
          id={`${at}-ip`}
          label={tx('remote-access', 'sheet.ip.label')}
          status={tx('remote-access', 'devices.subnet', { subnet })}
          why={why}
          error={errors[`${at}-ip`]}
        >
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
      {tx('remote-access', 'sheet.remove')}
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
      actions={<Button onClick={onClose}>{tx('remote-access', 'sheet.done')}</Button>}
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
            {tx('remote-access', 'devices.its')} <span className="font-mono">{technical.allowedIps}</span>
            {carryOn(tx('remote-access', 'devices.onPeer'))} <span className="font-mono">{peer.section}</span>{' '}
            {tx('remote-access', 'devices.of')} {SERVER}
            {peer.otherIps.length > 0
              ? tx('remote-access', 'devices.withKeptAsSetInLuCI', { value: peer.otherIps.join(', ') })
              : ''}
            .
          </>
        }
        pausedHint={tx('remote-access', 'devices.pausedHint')}
        canShow={canShow}
        connect={<WgConnect peer={peer} form={saved} data={data} />}
        later={
          !saved.enabled && saved.peers.some((p) => p.section === peer.section)
            ? tx('remote-access', 'devices.itsQRCodeAndConfigFileShow')
            : tx('remote-access', 'sheet.connect.saveFirst')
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
      actions={<Button onClick={onClose}>{tx('remote-access', 'sheet.done')}</Button>}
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
            {tx('remote-access', 'devices.its')} <span className="font-mono">{technical.ip}</span>{' '}
            {tx('remote-access', 'devices.in')} <span className="font-mono">{'openvpn.' + device.section}</span>
            {tx('remote-access', 'devices.whichTheRouterTurnsIntoIts')}{' '}
            <span className="font-mono">{technical.ifconfigPush}</span> {tx('remote-access', 'devices.in')} {OVPN}
            {tx('remote-access', 'devices.sClientConfigDirectoryItsCertificateIs')} {device.section}.
          </>
        }
        pausedHint={tx('remote-access', 'devices.pausedHint.OffPausesItTheServer')}
        canShow={canShow}
        connect={<OvpnConnect device={device} form={saved} data={data} />}
        later={
          !saved.ovpnEnabled && saved.ovpnDevices.some((p) => p.section === device.section)
            ? tx('remote-access', 'devices.itsFileShowsHereWhileTheOpenVPN')
            : tx('remote-access', 'devices.saveFirstItsFileShowsHereOnce')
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

/** Adding a device: adding the first one turns its server on. */
export function AddSheet({
  form,
  kind,
  others,
  onClose,
  onAdd,
}: {
  form: ServerForm;
  kind: Kind;
  /** the VPNs that will run besides the one this device's server is */
  others: (kind: Kind) => RunningVpn[];
  onClose: () => void;
  onAdd: (name: string, kind: Kind) => Promise<void>;
}): ReactElement {
  const [name, setName] = useState('');
  const awg = kind === 'wireguard' && form.awg !== undefined;
  const app = awg ? 'AmneziaWG' : KIND_NAME[kind];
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
      setError(kind === 'openvpn' ? ovpnMessage(err, tx('remote-access', 'devices.makeItsCertificate')) : errorMessage(err));
    } finally {
      setBusy(false);
    }
  };
  return (
    <EditorSheet
      title={tx('remote-access', 'devices.add')}
      description={tx('remote-access', 'devices.eachPhoneOrLaptopGetsKeysOf')}
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            {tx('remote-access', 'add.cancel')}
          </Button>
          <Button disabled={name.trim() === '' || busy} onClick={() => void add()}>
            {busy && <LoaderCircleIcon className="animate-spin" />}
            {tx('remote-access', 'add.add')}
          </Button>
        </>
      }
      onClose={onClose}
    >
      <div className="flex flex-col gap-5 px-6 py-4">
        <div className="-my-3.5">
          <Field id="new-peer-name" label={tx('remote-access', 'sheet.name.label')} hint={tx('remote-access', 'add.name.hint')}>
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
            {app}
          </h3>
          <p className="text-sm text-muted-foreground">
            {awg
              ? tx('vpn', 'awg.app')
              : kind === 'wireguard'
                ? tx('remote-access', 'devices.theRouterGeneratesANewCurve25519Key')
                : tx('remote-access', 'devices.forOpenVPNConnectTunnelblickOrOpenVPNFor')}
          </p>
          {off && (
            <div className="flex flex-col gap-3">
              <Note tone="info" icon={<InfoIcon />}>
                <T
                  ns="remote-access"
                  k="devices.addingItTurnsTheServerOn"
                  values={{
                    value: app,
                    value2:
                      kind === 'openvpn'
                        ? tx('remote-access', 'devices.onPort', { value: form.ovpnTcp ? 'TCP' : 'UDP', ovpnPort: form.ovpnPort })
                        : tx('remote-access', 'devices.onUDPPort', { port: form.port }),
                  }}
                />
              </Note>
              <OtherVpnsNote others={others(kind)} kind={kind} />
            </div>
          )}
        </section>
        <div role="alert" className="empty:hidden">
          {error !== undefined && (
            <Note tone="destructive" icon={<TriangleAlertIcon />} title={tx('remote-access', 'devices.couldntAddIt')}>
              {error}
            </Note>
          )}
        </div>
      </div>
    </EditorSheet>
  );
}
