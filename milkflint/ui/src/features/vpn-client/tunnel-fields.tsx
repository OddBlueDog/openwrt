import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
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
        aria-label={show ? tx('vpn-client', 'tunnelFields.hide', { label }) : tx('vpn-client', 'tunnelFields.show', { label })}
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
                  <div className="truncate text-sm">{d?.name ?? tx('vpn-client', 'picker.unknown')}</div>
                  <div className="font-mono text-xs text-muted-foreground">
                    {[m, d?.ip].filter((x) => x !== undefined).join(' · ')}
                  </div>
                </div>
                <Button
                  variant="ghost"
                  size="icon"
                  aria-label={tx('vpn-client', 'tunnelFields.takeOffTheList', { value: d?.name ?? m })}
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
        placeholder={tx('vpn-client', 'picker.search')}
        onChange={add}
      />
      <div className="flex gap-2">
        <Input
          value={typed}
          placeholder={tx('vpn-client', 'picker.mac.placeholder')}
          className="font-mono placeholder:font-sans"
          aria-label={tx('vpn-client', 'picker.mac.label')}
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
          {tx('vpn-client', 'picker.add')}
        </Button>
      </div>
      {error !== undefined && <p className="text-xs text-destructive">{error}</p>}
    </div>
  );
}

const whoOptions: { value: Who; label: string; hint: string }[] = [
  {
    value: 'all',
    get label(): string {
      return tx('vpn-client', 'who.all.label');
    },
    get hint(): string {
      return tx('vpn-client', 'tunnelFields.everythingOnYourHomeNetworkGoesThrough');
    },
  },
  {
    value: 'only',
    get label(): string {
      return tx('vpn-client', 'who.only.label');
    },
    get hint(): string {
      return tx('vpn-client', 'tunnelFields.onlyTheDevicesListedGoThroughIt');
    },
  },
  {
    value: 'except',
    get label(): string {
      return tx('vpn-client', 'who.except.label');
    },
    get hint(): string {
      return tx('vpn-client', 'who.except.hint');
    },
  },
  {
    value: 'none',
    get label(): string {
      return tx('vpn-client', 'who.none.label');
    },
    get hint(): string {
      return tx('vpn-client', 'tunnelFields.onlyTheNetworksSwitchedOnBelowGo');
    },
  },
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
    <SheetSection title={tx('vpn-client', 'whoCard.title')} description={tx('vpn-client', 'whoCard.description')}>
      <div className="flex flex-col gap-4 pt-2">
        <Choice
          label={tx('vpn-client', 'whoCard.home')}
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
                label={tx('vpn-client', 'tunnelFields.everythingOn', { label: g.label })}
                hint={
                  g.noInternet === true
                    ? tx('vpn-client', 'tunnelFields.everyDeviceOnThisNetworkGoesThrough')
                    : tx('vpn-client', 'tunnelFields.everyDeviceOnThisNetworkGoesThrough2')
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
    <SheetSection title={tx('vpn-client', 'protection.title')}>
      <div className="divide-y">
        <Field
          id="vpn-t-kill"
          label={tx('vpn-client', 'answer.kill.title')}
          hint={tx('vpn-client', 'answer.kill.textOn')}
          why={
            <>
              <T
                ns="vpn-client"
                k="tunnelFields.aRoutingRuleSendsTheirTrafficNowhere"
                values={{ value: opt(`${t.name}_kill`), value2: opt(`${t.name}_leak_lan`) }}
              />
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
          label={tx('vpn-client', 'tunnelFields.useVPNsDNS')}
          hint={
            ovpn
              ? tx('vpn-client', 'tunnelFields.itsDevicesLookNamesUpWithThe')
              : tx('vpn-client', 'tunnelFields.itsDevicesLookNamesUpWithThe2')
          }
          why={
            <>
              <T
                ns="vpn-client"
                k="tunnelFields.lookupsFromItsDevicesGoToA"
                values={{ value: opt(`dns_${t.name}`), value2: opt('milkflint-vpn'), value3: opt(`milkflint.${t.name}`) }}
              />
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
                aria-label={tx('vpn-client', 'tunnelFields.vPNDNSServers')}
                value={t.dns.join(', ')}
                placeholder={ovpn ? tx('vpn-client', 'tunnelFields.whatItsServerSends') : '10.64.0.1'}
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
            label={tx('vpn-client', 'shaper.label')}
            hint={tx('vpn-client', 'shaper.hint')}
            why={
              <>
                <T
                  ns="vpn-client"
                  k="tunnelFields.theInternetPortsQueueSeesTheTunnel"
                  values={{
                    value: String(Math.round((1 - TUNNEL_SHARE) * 100)),
                    value2: data.wanRates === undefined ? '' : ` (${String(data.wanRates.down)}/${String(data.wanRates.up)})`,
                    value3: opt(`sqm.${t.name}`),
                  }}
                />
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
                      ['downMbit', tx('vpn-client', 'tunnelFields.download'), ArrowDownIcon],
                      ['upMbit', tx('vpn-client', 'tunnelFields.upload'), ArrowUpIcon],
                    ] as const
                  ).map(([key, label, Icon]) => (
                    <div key={key} className="relative">
                      <Input
                        aria-label={`${label}, ${tx('units', 'label.mbit')}`}
                        inputMode="decimal"
                        value={t[key]}
                        className="pr-20"
                        aria-invalid={errors['shaper'] !== undefined}
                        onChange={(e) => {
                          set(key, e.target.value.trim());
                        }}
                      />
                      <span className="pointer-events-none absolute inset-y-0 right-3 flex items-center gap-1 text-xs text-muted-foreground">
                        {tx('units', 'label.mbit')}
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
  const set = [
    t.presharedKey !== '' ? tx('vpn-client', 'server.psk.label') : undefined,
    t.mtu !== '' ? `MTU ${t.mtu}` : undefined,
  ].filter((x) => x !== undefined);
  return set.length === 0 ? undefined : set.join(', ');
}

/** A WireGuard tunnel's server, keys and addresses, as the provider's config gave them. */
export function WireGuardFields({ t, set, errors }: { t: TunnelForm; set: SetField; errors: Errors }): ReactElement {
  const peer = peerSection(t.name);
  return (
    <div className="divide-y">
      <Field
        id="vpn-t-host"
        label={tx('vpn-client', 'server.host.label')}
        hint={tx('vpn-client', 'server.host.hint')}
        why={
          <>
            <T
              ns="vpn-client"
              k="tunnelFields.theConfigsPeerEndpointItsOnPeer"
              values={{ value: opt('endpoint_host'), value2: opt(peer) }}
            />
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
        label={tx('vpn-client', 'server.port.label')}
        hint={tx('vpn-client', 'server.port.hint')}
        why={
          <>
            <T ns="vpn-client" k="tunnelFields.itsOnPeer" values={{ value: opt('endpoint_port'), value2: opt(peer) }} />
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
        label={tx('vpn-client', 'server.public.label')}
        hint={tx('vpn-client', 'server.public.hint')}
        why={
          <>
            <T ns="vpn-client" k="tunnelFields.itsOnPeer" values={{ value: opt('public_key'), value2: opt(peer) }} />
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
        label={tx('vpn-client', 'server.private.label')}
        hint={tx('vpn-client', 'server.private.hint')}
        why={
          <>
            <T
              ns="vpn-client"
              k="tunnelFields.theConfigsInterfacePrivateKeyOnInterface"
              values={{ value: opt('private_key'), value2: opt(t.name) }}
            />
          </>
        }
        error={errors['private']}
      >
        <SecretInput
          id="vpn-t-private"
          label={tx('vpn-client', 'tunnelFields.theKey')}
          value={t.privateKey}
          error={errors['private']}
          onChange={(v) => {
            set('privateKey', v);
          }}
        />
      </Field>
      <Field
        id="vpn-t-addresses"
        label={tx('vpn-client', 'server.addresses.label')}
        hint={tx('vpn-client', 'server.addresses.hint')}
        why={
          <>
            <T
              ns="vpn-client"
              k="tunnelFields.theConfigsInterfaceAddressAnIPv6One"
              values={{ value: opt('addresses'), value2: opt(t.name) }}
            />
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
            label={tx('vpn-client', 'server.psk.label')}
            hint={tx('vpn-client', 'server.psk.hint')}
            why={
              <>
                <T ns="vpn-client" k="tunnelFields.onPeer" values={{ value: opt('preshared_key'), value2: opt(peer) }} />
              </>
            }
            error={errors['psk']}
          >
            <SecretInput
              id="vpn-t-psk"
              label={tx('vpn-client', 'tunnelFields.theKey')}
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
            hint={tx('vpn-client', 'server.mtu.hint')}
            why={
              <>
                <T
                  ns="vpn-client"
                  k="tunnelFields.lowerItOnlyIfTheProviderSays"
                  values={{ value: opt('mtu'), value2: opt(t.name) }}
                />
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
            label={tx('vpn-client', 'tunnelFields.keepalive')}
            hint={tx('vpn-client', 'tunnelFields.secondsBetweenTheRoutersKeepalivesEmptyFor')}
            why={
              <>
                <T
                  ns="vpn-client"
                  k="tunnelFields.keepsTheProvidersServerAndAnyNAT"
                  values={{ value: opt('persistent_keepalive'), value2: opt(peer) }}
                />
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
        label={tx('vpn-client', 'import.textLabel')}
        value={text}
        placeholder={tx('vpn-client', 'tunnelFields.pasteTheProvidersWireGuardConfigOrDrop')}
        accept=".conf,text/plain"
        fileLabel={tx('vpn-client', 'tunnel-fields.fileLabel')}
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
            {first ? tx('vpn-client', 'tunnelFields.readItIn') : tx('vpn-client', 'tunnelFields.useThisConfig')}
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
          {busy
            ? tx('vpn-client', 'tunnelFields.checkingIt')
            : first
              ? tx('vpn-client', 'tunnelFields.chooseTheProvidersOvpnFile')
              : tx('vpn-client', 'tunnelFields.chooseANewOvpnFile')}
        </span>
        <span className="text-xs text-muted-foreground">{tx('vpn-client', 'tunnelFields.orDropItHereIfItComes')}</span>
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
        <Note tone="info" icon={<InfoIcon />} title={tx('vpn-client', 'server.readIn')}>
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
          <span className="text-xs text-muted-foreground">{tx('vpn-client', 'tunnelFields.connectsTo')}</span>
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
          {replacing ? tx('vpn-client', 'tunnelFields.keepThisFile') : tx('vpn-client', 'tunnelFields.useANewFile')}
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
              label={tx('vpn-client', 'tunnelFields.username')}
              hint={tx('vpn-client', 'tunnelFields.theOneYourProviderGaveYouFor')}
              why={
                <>
                  <T
                    ns="vpn-client"
                    k="tunnelFields.keptInAsOpenWrtsOpenVPNHandsIt"
                    values={{ value: opt(`openvpn.${t.name}`), value2: opt('username') }}
                  />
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
            <Field id="vpn-t-password" label={tx('vpn-client', 'tunnelFields.password')} error={errors['password']}>
              <SecretInput
                id="vpn-t-password"
                label={tx('vpn-client', 'tunnelFields.thePassword')}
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
            label={tx('vpn-client', 'tunnelFields.keyPassword')}
            hint={tx('vpn-client', 'tunnelFields.itsPrivateKeyIsLockedWithA')}
            why={
              <>
                <T
                  ns="vpn-client"
                  k="tunnelFields.keptInAs"
                  values={{ value: opt(`openvpn.${t.name}`), value2: opt('cert_password') }}
                />
              </>
            }
            error={errors['keyPassword']}
          >
            <SecretInput
              id="vpn-t-keypass"
              label={tx('vpn-client', 'tunnelFields.thePassword')}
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
          hint={tx('vpn-client', 'tunnelFields.emptyWhatFitsOnYourInternetLine', {
            value: mtuNow === undefined ? '' : tx('vpn-client', 'tunnelFields.itsNow', { mtuNow: String(mtuNow) }),
          })}
          why={
            <>
              <T
                ns="vpn-client"
                k="tunnelFields.theLargestPacketTheTunnelTakesOpenVPNs"
                values={{ value: opt('mtu'), value2: opt(`milkflint.${t.name}`) }}
              />
            </>
          }
          error={errors['mtu']}
        >
          <Input
            id="vpn-t-mtu"
            inputMode="numeric"
            value={t.mtu}
            placeholder={mtuNow === undefined ? tx('vpn-client', 'tunnelFields.automatic') : String(mtuNow)}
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
