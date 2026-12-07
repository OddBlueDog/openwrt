// A tunnel's sheet, in parts: who uses it, its protection and speed, and
// the provider's server (WireGuard's keys and addresses as its config gave
// them; OpenVPN's file, kept on the router, and the username and password it
// asks for), and the two ways a provider's file comes in.
import {
  ArrowDownIcon,
  ArrowUpIcon,
  EyeIcon,
  EyeOffIcon,
  FileUpIcon,
  InfoIcon,
  LoaderCircleIcon,
  PlusIcon,
  TriangleAlertIcon,
  XIcon,
} from 'lucide-react';
import { type ReactElement, type ReactNode, useId, useState } from 'react';
import { Field } from '@/components/field';
import { MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { SearchSelect } from '@/components/search-select';
import { TextDrop } from '@/components/text-drop';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Switch } from '@/components/ui/switch';
import { clientImport, type Imported } from '@/lib/api/openvpn';
import { cn, errorMessage } from '@/lib/utils';
import { isMac } from '../firewall/model';
import { Choice } from '../firewall/parts';
import {
  type ClientData,
  type Device,
  type Errors,
  pickerLabel,
  serverText,
  TUNNEL_SHARE,
  type TunnelForm,
  type Who,
} from './model';
import { peerSection } from './sections';

export type SetField = <K extends keyof TunnelForm>(key: K, value: TunnelForm[K]) => void;

/** A part of the sheet: its heading, a line on it, and its fields. */
export function SheetSection({
  title,
  description,
  action,
  children,
}: {
  title: string;
  description?: ReactNode;
  action?: ReactNode;
  children: ReactNode;
}): ReactElement {
  const id = useId();
  return (
    <section aria-labelledby={id} className="flex flex-col gap-1 border-t px-6 py-5 first:border-t-0">
      <div className="flex items-start justify-between gap-3">
        <div className="flex min-w-0 flex-col gap-0.5">
          <h3 id={id} className="text-sm font-semibold">
            {title}
          </h3>
          {description !== undefined && <p className="text-xs text-muted-foreground">{description}</p>}
        </div>
        {action}
      </div>
      {children}
    </section>
  );
}

const opt = (name: string): ReactElement => <span className="font-mono">{name}</span>;

export function SecretInput({
  id,
  value,
  error,
  mono = true,
  label,
  onChange,
}: {
  id: string;
  value: string;
  error: string | undefined;
  mono?: boolean;
  /** what the show button names: "the key", "the password" */
  label: string;
  onChange: (v: string) => void;
}): ReactElement {
  const [show, setShow] = useState(false);
  return (
    <div className="relative">
      <Input
        id={id}
        type={show ? 'text' : 'password'}
        autoComplete="off"
        value={value}
        className={cn('pr-10', mono && 'font-mono text-xs')}
        aria-invalid={error !== undefined}
        onChange={(e) => {
          onChange(mono ? e.target.value.trim() : e.target.value);
        }}
      />
      <button
        type="button"
        onClick={() => {
          setShow((v) => !v);
        }}
        className="absolute inset-y-0 right-0 flex w-10 cursor-pointer items-center justify-center rounded-r-md text-muted-foreground hover:text-foreground"
        aria-label={show ? `Hide ${label}` : `Show ${label}`}
      >
        {show ? <EyeOffIcon className="size-4" /> : <EyeIcon className="size-4" />}
      </button>
    </div>
  );
}

function DevicePicker({
  macs,
  devices,
  error,
  onChange,
}: {
  macs: string[];
  devices: readonly Device[];
  error: string | undefined;
  onChange: (m: string[]) => void;
}): ReactElement {
  const [typed, setTyped] = useState('');
  const known = new Map(devices.map((d) => [d.mac, d]));
  const add = (mac: string): void => {
    const m = mac.trim().toLowerCase().replace(/-/g, ':');
    if (m !== '' && !macs.includes(m)) onChange([...macs, m]);
  };
  return (
    <div className="flex flex-col gap-2">
      {macs.length > 0 && (
        <ul className="flex flex-col divide-y border-y">
          {macs.map((m) => {
            const d = known.get(m);
            return (
              <li key={m} className="flex items-center gap-2 py-1.5">
                <div className="min-w-0 flex-1">
                  <div className="truncate text-sm">{d?.name ?? 'Unknown device'}</div>
                  <div className="font-mono text-xs text-muted-foreground">
                    {[m, d?.ip].filter((x) => x !== undefined).join(' · ')}
                  </div>
                </div>
                <Button
                  variant="ghost"
                  size="icon"
                  aria-label={`Take ${d?.name ?? m} off the list`}
                  onClick={() => {
                    onChange(macs.filter((x) => x !== m));
                  }}
                >
                  <XIcon />
                </Button>
              </li>
            );
          })}
        </ul>
      )}
      <SearchSelect
        id="vpn-t-device"
        options={devices
          .filter((d) => !macs.includes(d.mac))
          .map((d) => ({ value: d.mac, label: pickerLabel(d, devices), keywords: `${d.mac} ${d.ip ?? ''}` }))}
        value=""
        placeholder="Add a device the router knows…"
        onChange={add}
      />
      <div className="flex gap-2">
        <Input
          value={typed}
          placeholder="or its MAC address"
          className="font-mono placeholder:font-sans"
          aria-label="A device’s MAC address"
          onChange={(e) => {
            setTyped(e.target.value);
          }}
        />
        <Button
          variant="outline"
          disabled={!isMac(typed.trim().replace(/-/g, ':'))}
          onClick={() => {
            add(typed);
            setTyped('');
          }}
        >
          <PlusIcon />
          Add
        </Button>
      </div>
      {error !== undefined && <p className="text-xs text-destructive">{error}</p>}
    </div>
  );
}

const whoOptions: { value: Who; label: string; hint: string }[] = [
  { value: 'all', label: 'Every home device', hint: 'Everything on your home network goes through it.' },
  { value: 'only', label: 'Only these', hint: 'Only the devices listed go through it.' },
  {
    value: 'except',
    label: 'All but these',
    hint: 'Everything on your home network but the devices listed: a games console, a work laptop, a TV app that blocks VPNs.',
  },
  { value: 'none', label: 'No home devices', hint: 'Only the networks switched on below go through it.' },
];

/** Who uses it: home-network devices (all, some, all but some, none) and whole guest and VLAN networks. */
export function WhoSection({
  t,
  set,
  errors,
  data,
  lost,
}: {
  t: TunnelForm;
  set: SetField;
  errors: Errors;
  data: ClientData;
  /** what a tunnel higher in the list takes first, in words */
  lost: string[];
}): ReactElement {
  return (
    <SheetSection title="Who uses it" description="The rest, and the router itself, go out directly as before.">
      <div className="flex flex-col gap-4 pt-2">
        <Choice
          label="Home-network devices"
          value={t.who}
          options={whoOptions}
          columns={2}
          onChange={(v) => {
            set('who', v);
          }}
        />
        {errors['who'] !== undefined && <p className="text-xs font-medium text-destructive">{errors['who']}</p>}
        {(t.who === 'only' || t.who === 'except') && (
          <DevicePicker
            macs={t.macs}
            devices={data.devices}
            error={errors['macs']}
            onChange={(m) => {
              set('macs', m);
            }}
          />
        )}
        {data.guestZones.length > 0 && (
          <div className="divide-y border-t">
            {data.guestZones.map((g) => (
              <Field
                key={g.id}
                id={`vpn-t-guest-${g.id}`}
                label={`Everything on ${g.label}`}
                hint={
                  g.noInternet === true
                    ? 'Every device on this network goes through it, which gives it internet: on Subnets & VLANs it’s set to have none.'
                    : 'Every device on this network goes through it.'
                }
              >
                <Switch
                  id={`vpn-t-guest-${g.id}`}
                  checked={t.guests.includes(g.id)}
                  onCheckedChange={(v) => {
                    set('guests', v ? [...t.guests, g.id] : t.guests.filter((x) => x !== g.id));
                  }}
                />
              </Field>
            ))}
          </div>
        )}
        {lost.map((l) => (
          <Note key={l} tone="info" icon={<InfoIcon />}>
            {l}
          </Note>
        ))}
      </div>
    </SheetSection>
  );
}

/** The kill switch, the VPN's DNS and a Smart Queue inside the tunnel. */
export function ProtectionSection({
  t,
  set,
  errors,
  data,
}: {
  t: TunnelForm;
  set: SetField;
  errors: Errors;
  data: ClientData;
}): ReactElement {
  const ovpn = t.kind === 'openvpn';
  return (
    <SheetSection title="Protection and speed">
      <div className="divide-y">
        <Field
          id="vpn-t-kill"
          label="Kill switch"
          hint="If the tunnel drops, its devices get no internet rather than going out unprotected."
          why={
            <>
              A routing rule ({opt(`${t.name}_kill`)}) sends their traffic nowhere when the tunnel’s routes are gone, and a
              firewall rule per network ({opt(`${t.name}_leak_lan`)}…) drops what would leave by the internet port.
            </>
          }
        >
          <Switch
            id="vpn-t-kill"
            checked={t.killSwitch}
            onCheckedChange={(v) => {
              set('killSwitch', v);
            }}
          />
        </Field>
        <Field
          id="vpn-t-dns"
          label="Use VPN’s DNS"
          hint={
            ovpn
              ? 'Its devices look names up with the DNS servers the VPN’s server sends, through the tunnel; other devices keep this router’s DNS. Enter them here if its server sends none.'
              : 'Its devices look names up with the VPN’s DNS server, through the tunnel; other devices keep this router’s DNS.'
          }
          why={
            <>
              Lookups from its devices go to a forwarder of their own ({opt(`dns_${t.name}`)} in {opt('milkflint-vpn')}) that asks
              the provider’s DNS through the tunnel, while names on your network still come from this router. Its servers are kept
              in {opt(`milkflint.${t.name}`)}.
            </>
          }
          error={errors['dns']}
        >
          <div className="flex flex-col gap-2">
            <Switch
              id="vpn-t-dns"
              checked={t.useVpnDns}
              onCheckedChange={(v) => {
                set('useVpnDns', v);
              }}
            />
            {t.useVpnDns && (
              <Input
                aria-label="VPN DNS servers"
                value={t.dns.join(', ')}
                placeholder={ovpn ? 'What its server sends' : '10.64.0.1'}
                className="font-mono placeholder:font-sans"
                aria-invalid={errors['dns'] !== undefined}
                onChange={(e) => {
                  set('dns', e.target.value.split(/,\s*/));
                }}
              />
            )}
          </div>
        </Field>
        {data.sqm && (
          <Field
            id="vpn-t-shaper"
            label="Smart Queue in the tunnel"
            hint="Keeps the tunnel’s devices apart, so one download doesn’t slow the rest."
            why={
              <>
                The internet port’s queue sees the tunnel as one connection, so it can’t keep its devices apart: this one can.
                Start {String(Math.round((1 - TUNNEL_SHARE) * 100))}% under the internet port’s rates
                {data.wanRates === undefined ? '' : ` (${String(data.wanRates.down)}/${String(data.wanRates.up)})`}, and lower
                them if latency still climbs while one device downloads. It’s SQM’s queue {opt(`sqm.${t.name}`)}.
              </>
            }
            error={errors['shaper']}
          >
            <div className="flex flex-col gap-2">
              <Switch
                id="vpn-t-shaper"
                checked={t.shaper}
                onCheckedChange={(v) => {
                  set('shaper', v);
                }}
              />
              {t.shaper && (
                <div className="grid grid-cols-2 gap-2">
                  {(
                    [
                      ['downMbit', 'Download', ArrowDownIcon],
                      ['upMbit', 'Upload', ArrowUpIcon],
                    ] as const
                  ).map(([key, label, Icon]) => (
                    <div key={key} className="relative">
                      <Input
                        aria-label={`${label}, Mbit/s`}
                        inputMode="decimal"
                        value={t[key]}
                        className="pr-20"
                        aria-invalid={errors['shaper'] !== undefined}
                        onChange={(e) => {
                          set(key, e.target.value.trim());
                        }}
                      />
                      <span className="pointer-events-none absolute inset-y-0 right-3 flex items-center gap-1 text-xs text-muted-foreground">
                        Mbit/s
                        <Icon className="size-3.5" aria-hidden />
                      </span>
                    </div>
                  ))}
                </div>
              )}
            </div>
          </Field>
        )}
      </div>
    </SheetSection>
  );
}

/** What More settings holds that isn't at its usual value. */
function unusual(t: TunnelForm): string | undefined {
  const set = [t.presharedKey !== '' ? 'Preshared key' : undefined, t.mtu !== '' ? `MTU ${t.mtu}` : undefined].filter(
    (x) => x !== undefined,
  );
  return set.length === 0 ? undefined : set.join(', ');
}

/** A WireGuard tunnel's server, keys and addresses, as the provider's config gave them. */
export function WireGuardFields({ t, set, errors }: { t: TunnelForm; set: SetField; errors: Errors }): ReactElement {
  const peer = peerSection(t.name);
  return (
    <div className="divide-y">
      <Field
        id="vpn-t-host"
        label="Server"
        hint="The provider’s server: a hostname or address."
        why={
          <>
            The config’s [Peer] Endpoint. It’s {opt('endpoint_host')} on peer {opt(peer)}.
          </>
        }
        error={errors['host']}
      >
        <Input
          id="vpn-t-host"
          value={t.endpointHost}
          aria-invalid={errors['host'] !== undefined}
          onChange={(e) => {
            set('endpointHost', e.target.value.trim());
          }}
        />
      </Field>
      <Field
        id="vpn-t-port"
        label="Port"
        hint="UDP, from the same Endpoint."
        why={
          <>
            It’s {opt('endpoint_port')} on peer {opt(peer)}.
          </>
        }
        error={errors['port']}
      >
        <Input
          id="vpn-t-port"
          inputMode="numeric"
          value={t.endpointPort}
          className="max-w-32 tabular"
          aria-invalid={errors['port'] !== undefined}
          onChange={(e) => {
            set('endpointPort', e.target.value.trim());
          }}
        />
      </Field>
      <Field
        id="vpn-t-public"
        label="Server’s public key"
        hint="The config’s [Peer] PublicKey."
        why={
          <>
            It’s {opt('public_key')} on peer {opt(peer)}.
          </>
        }
        error={errors['public']}
      >
        <Input
          id="vpn-t-public"
          value={t.publicKey}
          className="font-mono text-xs"
          aria-invalid={errors['public'] !== undefined}
          onChange={(e) => {
            set('publicKey', e.target.value.trim());
          }}
        />
      </Field>
      <Field
        id="vpn-t-private"
        label="This router’s private key"
        hint="What the provider knows this router by."
        why={
          <>
            The config’s [Interface] PrivateKey: {opt('private_key')} on interface {opt(t.name)}.
          </>
        }
        error={errors['private']}
      >
        <SecretInput
          id="vpn-t-private"
          label="the key"
          value={t.privateKey}
          error={errors['private']}
          onChange={(v) => {
            set('privateKey', v);
          }}
        />
      </Field>
      <Field
        id="vpn-t-addresses"
        label="Addresses"
        hint="This router’s in the provider’s network, separated by commas."
        why={
          <>
            The config’s [Interface] Address. An IPv6 one carries IPv6 too. It’s {opt('addresses')} on interface {opt(t.name)}.
          </>
        }
        error={errors['addresses']}
      >
        <Input
          id="vpn-t-addresses"
          value={t.addresses.join(', ')}
          className="font-mono"
          aria-invalid={errors['addresses'] !== undefined}
          onChange={(e) => {
            set('addresses', e.target.value.split(/,\s*/));
          }}
        />
      </Field>
      <MoreSettings
        layout="stacked"
        summary={unusual(t)}
        forceOpen={errors['psk'] !== undefined || errors['mtu'] !== undefined || errors['keepalive'] !== undefined}
      >
        <div className="divide-y">
          <Field
            id="vpn-t-psk"
            label="Preshared key"
            hint="Only if the config has one."
            why={
              <>
                {opt('preshared_key')} on peer {opt(peer)}.
              </>
            }
            error={errors['psk']}
          >
            <SecretInput
              id="vpn-t-psk"
              label="the key"
              value={t.presharedKey}
              error={errors['psk']}
              onChange={(v) => {
                set('presharedKey', v);
              }}
            />
          </Field>
          <Field
            id="vpn-t-mtu"
            label="MTU"
            hint="Empty for WireGuard’s 1420."
            why={
              <>
                Lower it only if the provider says so. It’s {opt('mtu')} on interface {opt(t.name)}.
              </>
            }
            error={errors['mtu']}
          >
            <Input
              id="vpn-t-mtu"
              inputMode="numeric"
              value={t.mtu}
              placeholder="1420"
              className="max-w-32 tabular"
              aria-invalid={errors['mtu'] !== undefined}
              onChange={(e) => {
                set('mtu', e.target.value.trim());
              }}
            />
          </Field>
          <Field
            id="vpn-t-keepalive"
            label="Keepalive"
            hint="Seconds between the router’s keepalives: empty for none."
            why={
              <>
                Keeps the provider’s server and any NAT on the way from forgetting the tunnel while it’s quiet. It’s{' '}
                {opt('persistent_keepalive')} on peer {opt(peer)}.
              </>
            }
            error={errors['keepalive']}
          >
            <Input
              id="vpn-t-keepalive"
              inputMode="numeric"
              value={t.keepalive}
              className="max-w-32 tabular"
              aria-invalid={errors['keepalive'] !== undefined}
              onChange={(e) => {
                set('keepalive', e.target.value.trim());
              }}
            />
          </Field>
        </div>
      </MoreSettings>
    </div>
  );
}

/** A WireGuard config pasted, dropped or opened; `onUse` says why it can't be read, or takes it. */
export function WireGuardImport({
  onUse,
  first,
}: {
  onUse: (text: string) => string | undefined;
  /** the tunnel's first config: the button says Read it in */
  first: boolean;
}): ReactElement {
  const [text, setText] = useState('');
  const [error, setError] = useState<string>();
  const use = (s: string): void => {
    const err = onUse(s);
    setError(err);
    if (err === undefined) setText('');
  };
  return (
    <div className="flex flex-col gap-2">
      <TextDrop
        id="vpn-t-conf"
        label="The WireGuard config"
        value={text}
        placeholder="Paste the provider’s WireGuard config, or drop its .conf file here"
        accept=".conf,text/plain"
        fileLabel="Open a .conf file"
        invalid={error !== undefined}
        describedBy={error === undefined ? undefined : 'vpn-t-conf-error'}
        onChange={(s, file) => {
          setText(s);
          // a file is read in at once: there's nothing to type
          if (file !== undefined) use(s);
        }}
        actions={
          <Button
            size="sm"
            disabled={text.trim() === ''}
            onClick={() => {
              use(text);
            }}
          >
            {first ? 'Read it in' : 'Use this config'}
          </Button>
        }
      />
      {error !== undefined && (
        <p id="vpn-t-conf-error" className="text-xs text-destructive">
          {error}
        </p>
      )}
    </div>
  );
}

const CONFIG_FILE = /\.(ovpn|conf)$/i;

/**
 * A provider's OpenVPN file, with any files it names (a certificate, a key,
 * a password file), chosen or dropped together: the router checks it, keeps
 * it, and says what it needs.
 */
export function OpenVpnImport({
  tunnel,
  first,
  onImported,
}: {
  /** the tunnel it's for: the router names the kept file after it */
  tunnel: string;
  first: boolean;
  onImported: (i: Imported) => void;
}): ReactElement {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const [over, setOver] = useState(false);
  const take = async (list: FileList | null): Promise<void> => {
    const files = [...(list ?? [])];
    if (files.length === 0) return;
    const main = files.find((f) => /\.ovpn$/i.test(f.name)) ?? files.find((f) => CONFIG_FILE.test(f.name)) ?? files[0];
    if (main === undefined) return;
    setBusy(true);
    setError(undefined);
    try {
      const texts = await Promise.all(files.map(async (f) => [f.name, await f.text()] as const));
      const config = texts.find(([n]) => n === main.name)?.[1] ?? '';
      const others = Object.fromEntries(texts.filter(([n]) => n !== main.name));
      onImported(await clientImport(tunnel, config, others));
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    // eslint-disable-next-line jsx-a11y/no-static-element-interactions -- a drop target only: the file button inside it is the way in from the keyboard
    <div
      className="flex flex-col gap-2"
      onDragOver={(e) => {
        e.preventDefault();
        e.dataTransfer.dropEffect = 'copy';
        setOver(true);
      }}
      onDragLeave={() => {
        setOver(false);
      }}
      onDrop={(e) => {
        e.preventDefault();
        setOver(false);
        void take(e.dataTransfer.files);
      }}
    >
      <label
        className={cn(
          'flex cursor-pointer flex-col items-center gap-1.5 rounded-lg border border-dashed px-4 py-6 text-center text-sm transition-colors duration-fast hover:bg-accent has-focus-visible:outline-2 has-focus-visible:outline-offset-2 has-focus-visible:outline-ring',
          over && 'border-ring bg-primary/5',
          error !== undefined && 'border-destructive',
          busy && 'pointer-events-none opacity-70',
        )}
      >
        {busy ? (
          <LoaderCircleIcon className="size-5 animate-spin text-muted-foreground" aria-hidden />
        ) : (
          <FileUpIcon className="size-5 text-muted-foreground" aria-hidden />
        )}
        <span className="font-medium">
          {busy ? 'Checking it…' : first ? 'Choose the provider’s .ovpn file' : 'Choose a new .ovpn file'}
        </span>
        <span className="text-xs text-muted-foreground">
          Or drop it here. If it comes with a certificate or key in files of their own, choose them with it.
        </span>
        <input
          type="file"
          multiple
          accept=".ovpn,.conf,.crt,.pem,.key,.txt,text/plain"
          className="sr-only"
          disabled={busy}
          aria-describedby={error === undefined ? undefined : 'vpn-t-ovpn-error'}
          onChange={(e) => {
            void take(e.target.files);
            e.target.value = '';
          }}
        />
      </label>
      {error !== undefined && (
        <p id="vpn-t-ovpn-error" role="alert" className="text-xs text-destructive">
          {error}
        </p>
      )}
    </div>
  );
}

/** What reading a provider's file in left out or wants known, as notes. */
export function ImportNotes({ notes, warn = [] }: { notes: readonly string[]; warn?: readonly string[] }): ReactElement | null {
  if (notes.length === 0 && warn.length === 0) return null;
  return (
    <div className="flex flex-col gap-2">
      {warn.map((w) => (
        <Note key={w} tone="warning" icon={<TriangleAlertIcon />}>
          {w}
        </Note>
      ))}
      {notes.length > 0 && (
        <Note tone="info" icon={<InfoIcon />} title="Read in, apart from:">
          <ul className="list-disc pl-4">
            {notes.map((n) => (
              <li key={n}>{n}</li>
            ))}
          </ul>
        </Note>
      )}
    </div>
  );
}

/** An OpenVPN tunnel's file and what it asks for: a username and password, its key's password. */
export function OpenVpnFields({
  t,
  set,
  errors,
  onImported,
  mtuNow,
}: {
  t: TunnelForm;
  set: SetField;
  errors: Errors;
  onImported: (i: Imported) => void;
  /** its MTU while it's connected */
  mtuNow?: number | undefined;
}): ReactElement {
  const [replacing, setReplacing] = useState(false);
  return (
    <div className="flex flex-col gap-3 pt-2">
      <div className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-muted px-3 py-2">
        <div className="flex min-w-0 flex-col">
          <span className="text-xs text-muted-foreground">Connects to</span>
          <span className="truncate font-mono text-sm">{serverText(t)}</span>
        </div>
        <Button
          variant="outline"
          size="sm"
          aria-expanded={replacing}
          onClick={() => {
            setReplacing((r) => !r);
          }}
        >
          <FileUpIcon />
          {replacing ? 'Keep this file' : 'Use a new file'}
        </Button>
      </div>
      {replacing && (
        <OpenVpnImport
          tunnel={t.name}
          first={false}
          onImported={(i) => {
            setReplacing(false);
            onImported(i);
          }}
        />
      )}
      {errors['config'] !== undefined && <p className="text-xs text-destructive">{errors['config']}</p>}
      <div className="divide-y">
        {t.ovpnAuth && (
          <>
            <Field
              id="vpn-t-user"
              label="Username"
              hint="The one your provider gave you for OpenVPN (often not your account’s email)."
              why={
                <>
                  Kept in {opt(`openvpn.${t.name}`)} as {opt('username')}: OpenWrt’s OpenVPN hands it to the server.
                </>
              }
              error={errors['username']}
            >
              <Input
                id="vpn-t-user"
                value={t.username}
                autoComplete="off"
                aria-invalid={errors['username'] !== undefined}
                onChange={(e) => {
                  set('username', e.target.value);
                }}
              />
            </Field>
            <Field id="vpn-t-password" label="Password" error={errors['password']}>
              <SecretInput
                id="vpn-t-password"
                label="the password"
                mono={false}
                value={t.password}
                error={errors['password']}
                onChange={(v) => {
                  set('password', v);
                }}
              />
            </Field>
          </>
        )}
        {t.ovpnKeyPassword && (
          <Field
            id="vpn-t-keypass"
            label="Key password"
            hint="Its private key is locked with a password."
            why={
              <>
                Kept in {opt(`openvpn.${t.name}`)} as {opt('cert_password')}.
              </>
            }
            error={errors['keyPassword']}
          >
            <SecretInput
              id="vpn-t-keypass"
              label="the password"
              mono={false}
              value={t.keyPassword}
              error={errors['keyPassword']}
              onChange={(v) => {
                set('keyPassword', v);
              }}
            />
          </Field>
        )}
      </div>
      <MoreSettings layout="stacked" summary={t.mtu === '' ? undefined : `MTU ${t.mtu}`} forceOpen={errors['mtu'] !== undefined}>
        <Field
          id="vpn-t-mtu"
          label="MTU"
          hint={`Empty: what fits on your internet line, worked out as it connects.${
            mtuNow === undefined ? '' : ` It’s ${String(mtuNow)} now.`
          }`}
          why={
            <>
              The largest packet the tunnel takes. OpenVPN’s own size fix (mssfix) doesn’t run when the router’s kernel carries
              the tunnel, so the router sizes it to fit in one packet to the server: 1440 on PPPoE to an IPv4 server, where the
              provider’s usual 1500 would send every full-size packet in two pieces. Enter one only if the provider asks for
              something smaller. It’s {opt('mtu')} in {opt(`milkflint.${t.name}`)}.
            </>
          }
          error={errors['mtu']}
        >
          <Input
            id="vpn-t-mtu"
            inputMode="numeric"
            value={t.mtu}
            placeholder={mtuNow === undefined ? 'Automatic' : String(mtuNow)}
            className="max-w-32 tabular"
            aria-invalid={errors['mtu'] !== undefined}
            onChange={(e) => {
              set('mtu', e.target.value.trim());
            }}
          />
        </Field>
      </MoreSettings>
    </div>
  );
}
