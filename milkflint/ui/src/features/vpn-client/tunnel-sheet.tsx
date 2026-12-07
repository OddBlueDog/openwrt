// A tunnel's sheet: adding one (WireGuard or OpenVPN, from the provider's
// file), or one of the list's, with how it's doing, who uses it, its
// protection, the provider's server and (WireGuard) its saved profiles.
// Save applies at once and closes the sheet.
import { BookmarkPlusIcon, CheckIcon, Trash2Icon } from 'lucide-react';
import { evaluate } from '@tanstack/react-form';
import { type ReactElement, useMemo, useState } from 'react';
import { EditorSheet } from '@/components/editor-sheet';
import { Field } from '@/components/field';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Switch } from '@/components/ui/switch';
import type { Imported } from '@/lib/api/openvpn';
import type { Change } from '@/lib/api/uci';
import { formErrors } from '@/lib/form/errors';
import { useSheetForm } from '@/lib/form/use-sheet-form';
import { CheckItem, Traffic } from '../remote-access/parts';
import { OtherVpnsNote } from '../other-vpns-note';
import type { RunningVpn } from '../vpn-running';
import { ChoiceCards } from '@/components/page-kit';
import type { TunnelLive } from './live';
import {
  blankTunnel,
  type ClientData,
  describeTunnel,
  fromImported,
  isBlank,
  kindName,
  labelOf,
  lostText,
  MAX_LABEL,
  presentTunnels,
  queueMemoryNote,
  readConf,
  tunnelErrors,
  tunnelFormKeys,
  tunnelFormSchema,
  tunnelSummary,
  type TunnelForm,
  withTunnel,
} from './model';
import {
  formOf,
  nameError,
  type Profile,
  profileSummary,
  runsIn,
  saveAsChanges,
  saveWithProfile,
  updateChanges,
  withProfile,
} from './profiles';
import { freeSlot, newTunnelName, type TunnelKind } from './sections';
import {
  ImportNotes,
  OpenVpnFields,
  OpenVpnImport,
  ProtectionSection,
  type SetField,
  SheetSection,
  WhoSection,
  WireGuardFields,
  WireGuardImport,
} from './tunnel-fields';
import { LiveBadge } from './tunnels-table';

/** What the page does with a sheet's save: apply, and say how it went (a failure's message keeps the sheet open). */
export type Submit = (changes: Change[], note: string) => Promise<string | undefined>;

const KINDS: { value: TunnelKind; label: string; hint: string }[] = [
  {
    value: 'wireguard',
    label: 'WireGuard',
    hint: 'Faster and lighter on the router. Most VPN providers offer it: look for a WireGuard file for a router or Linux.',
  },
  {
    value: 'openvpn',
    label: 'OpenVPN',
    hint: 'For providers and work networks that only offer OpenVPN: their .ovpn file. It takes more of the router’s processor.',
  },
];

/** A new tunnel of a kind: the kind's first free name and the lowest free slot. */
function freshTunnel(kind: TunnelKind, data: ClientData): TunnelForm {
  const taken = new Set([...presentTunnels(data.present.network), ...data.tunnels.map((t) => t.name)]);
  return blankTunnel(kind, newTunnelName(kind, taken), freeSlot(data.tunnels.map((t) => t.slot)), data);
}

export function TunnelSheet({
  data,
  tunnel,
  live,
  running,
  onSubmit,
  onRemove,
  onDeleteProfile,
  onClose,
}: {
  data: ClientData;
  /** the tunnel to edit; undefined adds one */
  tunnel: TunnelForm | undefined;
  live: TunnelLive | undefined;
  /** the VPNs on as the config stands, this one included when it's on */
  running: readonly RunningVpn[];
  onSubmit: Submit;
  /** asks first, then removes the tunnel */
  onRemove: () => void;
  onDeleteProfile: (p: Profile) => void;
  onClose: () => void;
}): ReactElement {
  const adding = tunnel === undefined;
  const kinds = KINDS.filter((k) => (k.value === 'openvpn' ? data.openvpn : data.installed));
  const [start] = useState(() => tunnel ?? freshTunnel(kinds[0]?.value ?? 'wireguard', data));
  const others = useMemo(() => data.tunnels.filter((o) => o.name !== start.name), [data, start.name]);
  const schema = useMemo(() => tunnelFormSchema(data, others), [data, others]);
  const [notes, setNotes] = useState<{ notes: string[]; warn: string[] }>({ notes: [], warn: [] });
  const [picked, setProfile] = useState<string | undefined>(() => (tunnel === undefined ? undefined : data.actives[tunnel.name]));
  const [naming, setNaming] = useState(false);
  const [profileName, setProfileName] = useState('');
  const chosen = data.profiles.find((p) => p.id === picked);
  // the profile picked, while it's still there (one deleted meanwhile isn't)
  const profile = chosen?.id;

  // `using`: the profile the save keeps in step, or none (Save as makes a new one)
  const submitWith = async (
    values: TunnelForm,
    extra: Change[],
    note: string[],
    using: Profile | undefined,
  ): Promise<string | undefined> => {
    const memory = queueMemoryNote(withTunnel(data.tunnels, values), data);
    const said = [...tunnelSummary(tunnel, values, data), ...(memory === undefined ? [] : [memory])];
    const changes = [...saveWithProfile(values, data, using), ...extra];
    const kept = tunnel !== undefined && using !== undefined && updateChanges(using, formOf(values)).length > 0;
    return onSubmit(changes, [...said, ...(kept ? [`${using.name} is updated too.`] : []), ...note].join(' '));
  };
  const {
    settings,
    values: t,
    failed,
    submitting,
  } = useSheetForm({
    schema,
    saved: start,
    submit: (values) => submitWith(values, [], [], chosen),
  });
  const { form } = settings;
  const errors = tunnelErrors(t, data, others);
  const valid = Object.keys(formErrors(schema, t)).length === 0;
  const blank = isBlank(t);

  // several fields at once (a config read in, a kind chosen, a profile used): each that changes
  const update = (next: TunnelForm): void => {
    for (const key of tunnelFormKeys) if (!evaluate(t[key], next[key])) form.setFieldValue(key, next[key]);
  };
  const set: SetField = (key, value) => {
    update({ ...t, [key]: value });
  };
  const readConfig = (text: string): string | undefined => {
    const read = readConf(t, text);
    if ('error' in read) return read.error;
    setNotes({ notes: read.notes, warn: [] });
    // a new config is a new server: the profile it ran isn't what runs any more
    if (!adding) setProfile(undefined);
    update(read.form);
    return undefined;
  };
  const takeImported = (i: Imported): void => {
    const read = fromImported(t, i);
    setNotes({ notes: read.notes, warn: read.warn });
    update(read.form);
  };
  const pickProfile = (p: Profile): void => {
    setProfile(p.id);
    setNotes({ notes: [], warn: [] });
    update(withProfile(t, p));
  };
  const saveAs = (): void => {
    const name = profileName.trim();
    // the profile it ran stays as it was: the new one holds the tunnel's settings
    void submitWith(
      t,
      saveAsChanges(name, t, { ...data, tunnels: withTunnel(data.tunnels, t) }),
      [`Saved its settings as ${name}.`],
      undefined,
    ).then((err) => {
      if (err === undefined) setNaming(false);
    });
  };

  const othersOn = running.filter((r) => r.id !== t.name);
  const turningOn = t.enabled && tunnel?.enabled !== true;
  const lost = lostText(withTunnel(data.tunnels, t), t, data);
  const missing = [blank ? `the provider’s ${t.kind === 'openvpn' ? '.ovpn file' : 'config'}` : undefined].filter(
    (x) => x !== undefined,
  );
  const changed = tunnel === undefined || !evaluate(t, tunnel) || profile !== data.actives[t.name];
  const freeProfiles = data.profiles.filter((p) => {
    const inUse = runsIn(p, data);
    return inUse === undefined || inUse === t.name;
  });

  const nameField = (
    <Field id="vpn-t-label" label="Name" hint="What this page and Home call it, like “Sweden” or “Work”." error={errors['label']}>
      <Input
        id="vpn-t-label"
        value={t.label}
        maxLength={MAX_LABEL}
        placeholder={labelOf({ ...t, label: '' })}
        autoComplete="off"
        aria-invalid={errors['label'] !== undefined}
        onChange={(e) => {
          set('label', e.target.value);
        }}
      />
    </Field>
  );

  return (
    <EditorSheet
      title={adding ? 'Add a tunnel' : labelOf(t)}
      description={
        adding
          ? 'Send chosen devices through a VPN provider’s server. Everything here can be checked before it’s saved.'
          : `${kindName(t.kind)} · ${t.enabled ? (live?.word ?? 'On') : 'Off'}`
      }
      focusSheet={!adding}
      onClose={onClose}
      status={
        <>
          {!adding && (
            <Button variant="ghost" className="-ml-2 text-destructive hover:text-destructive" onClick={onRemove}>
              <Trash2Icon /> Remove
            </Button>
          )}
          {failed !== undefined && <p className="text-xs font-medium text-destructive">{failed}</p>}
          {failed === undefined && !valid && (
            <p className="text-xs text-muted-foreground">
              {missing.length > 0
                ? `Still needed: ${new Intl.ListFormat('en-GB').format(missing)}.`
                : 'Fix what’s marked to save.'}
            </p>
          )}
        </>
      }
      actions={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button disabled={!valid || submitting || !changed} onClick={settings.save}>
            {adding ? 'Add tunnel' : 'Save'}
          </Button>
        </>
      }
    >
      {turningOn && othersOn.length > 0 && (
        <div className="px-6 pt-5">
          <OtherVpnsNote others={othersOn} kind={t.kind} />
        </div>
      )}

      {adding ? (
        <SheetSection title="The provider’s file">
          <div className="flex flex-col gap-4 pt-2">
            {kinds.length > 1 && (
              <ChoiceCards
                label="Kind of VPN"
                value={t.kind}
                columns={2}
                options={KINDS}
                onChange={(k) => {
                  setNotes({ notes: [], warn: [] });
                  setProfile(undefined);
                  const fresh = freshTunnel(k, data);
                  // what's been chosen about who and how stays; the server's parts go
                  update({ ...fresh, label: t.label, who: t.who, macs: t.macs, guests: t.guests, killSwitch: t.killSwitch });
                }}
              />
            )}
            {t.kind === 'openvpn' ? (
              blank ? (
                <OpenVpnImport tunnel={t.name} first onImported={takeImported} />
              ) : null
            ) : blank ? (
              <>
                <WireGuardImport first onUse={readConfig} />
                {freeProfiles.length > 0 && (
                  <div className="flex flex-col gap-2">
                    <span className="text-xs text-muted-foreground">Or start from a saved profile:</span>
                    <div className="flex flex-wrap gap-1.5">
                      {freeProfiles.map((p) => (
                        <Button
                          key={p.id}
                          variant="outline"
                          size="sm"
                          onClick={() => {
                            pickProfile(p);
                          }}
                        >
                          {p.name}
                        </Button>
                      ))}
                    </div>
                  </div>
                )}
              </>
            ) : null}
            {!blank && (
              <div className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-muted px-3 py-2 text-sm">
                <span className="flex min-w-0 items-center gap-2">
                  <CheckIcon className="size-4 shrink-0 text-success" aria-hidden />
                  <span className="truncate">
                    {chosen === undefined ? 'Read in: ' : `${chosen.name}: `}
                    <span className="font-mono">{labelOf({ ...t, label: '' })}</span>
                  </span>
                </span>
                <Button
                  variant="link"
                  size="sm"
                  className="h-auto p-0"
                  onClick={() => {
                    setNotes({ notes: [], warn: [] });
                    setProfile(undefined);
                    const fresh = freshTunnel(t.kind, data);
                    update({ ...fresh, label: t.label, who: t.who, macs: t.macs, guests: t.guests });
                  }}
                >
                  Use another
                </Button>
              </div>
            )}
            <ImportNotes notes={notes.notes} warn={notes.warn} />
            {!blank && nameField}
          </div>
        </SheetSection>
      ) : (
        <SheetSection title="Connection">
          {live !== undefined && (
            <div className="flex flex-col gap-1.5 pt-2">
              <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
                <LiveBadge live={live} />
                {live.traffic !== undefined && (
                  <span className="text-sm text-muted-foreground">
                    <Traffic down={live.traffic.down} up={live.traffic.up} />
                  </span>
                )}
              </div>
              <p className="text-sm text-muted-foreground">{live.text}</p>
              {live.note !== undefined && <p className="text-sm text-muted-foreground">{live.note}</p>}
            </div>
          )}
          <div className="divide-y">
            {nameField}
            <Field id="vpn-t-on" label="On" hint="Off keeps its settings: its devices go out directly meanwhile.">
              <Switch
                id="vpn-t-on"
                checked={t.enabled}
                onCheckedChange={(v) => {
                  set('enabled', v);
                }}
              />
            </Field>
          </div>
        </SheetSection>
      )}

      {!blank && (
        <>
          <WhoSection t={t} set={set} errors={errors} data={data} lost={lost} />
          <ProtectionSection t={t} set={set} errors={errors} data={data} />
          <SheetSection
            title="The provider’s server"
            description={
              t.kind === 'openvpn'
                ? 'As its file gave it, kept on this router.'
                : 'As its config gave it: change it here only if the provider says so.'
            }
          >
            {t.kind === 'openvpn' ? (
              <OpenVpnFields t={t} set={set} errors={errors} onImported={takeImported} mtuNow={live?.mtu} />
            ) : (
              <WireGuardServer t={t} set={set} errors={errors} adding={adding} onUse={readConfig} />
            )}
            {!adding && <ImportNotes notes={notes.notes} warn={notes.warn} />}
          </SheetSection>
          {t.kind === 'wireguard' && (
            <SheetSection
              title="Profiles"
              description="Saved servers and settings, like “USA” and “France”: switch between them here."
              action={
                naming ? undefined : (
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={!valid || submitting}
                    onClick={() => {
                      setNaming(true);
                    }}
                  >
                    <BookmarkPlusIcon />
                    Save as a profile
                  </Button>
                )
              }
            >
              {naming && (
                <ProfileNamer
                  name={profileName}
                  error={nameError(profileName, data.profiles)}
                  busy={submitting}
                  onChange={setProfileName}
                  onSave={saveAs}
                  onCancel={() => {
                    setNaming(false);
                  }}
                />
              )}
              {data.profiles.length === 0 ? (
                !naming && <p className="pt-2 text-sm text-muted-foreground">None yet.</p>
              ) : (
                <ul className="mt-2 flex flex-col divide-y border-y">
                  {data.profiles.map((p) => (
                    <ProfileRow
                      key={p.id}
                      p={p}
                      data={data}
                      current={profile === p.id}
                      elsewhere={runsIn(p, data) !== undefined && runsIn(p, data) !== t.name}
                      onUse={() => {
                        pickProfile(p);
                      }}
                      onDelete={() => {
                        onDeleteProfile(p);
                      }}
                    />
                  ))}
                </ul>
              )}
              {profile !== undefined && profile !== data.actives[t.name] && (
                <p className="pt-2 text-xs text-muted-foreground">Save to switch the tunnel to it.</p>
              )}
            </SheetSection>
          )}
          <SheetSection title={adding ? 'What this sets up' : 'What it sets up'}>
            <ul className="flex flex-col gap-2 pt-2">
              {describeTunnel(t, withTunnel(data.tunnels, t), data.direct, data).map((l) => (
                <CheckItem key={l.text} yes={l.ok}>
                  {l.text}
                </CheckItem>
              ))}
            </ul>
            <p className="mt-3 border-t pt-3 text-xs text-muted-foreground">
              It’s OpenWrt’s own setup, so LuCI shows each part under the name <span className="font-mono">{t.name}</span>:
              Network → Interfaces, Network → Routing, Network → Firewall
              {t.kind === 'openvpn' ? ', VPN → OpenVPN' : ''}
              {data.sqm && t.shaper ? ' and Network → SQM QoS' : ''}.
            </p>
          </SheetSection>
        </>
      )}
    </EditorSheet>
  );
}

function WireGuardServer({
  t,
  set,
  errors,
  adding,
  onUse,
}: {
  t: TunnelForm;
  set: SetField;
  errors: ReturnType<typeof tunnelErrors>;
  adding: boolean;
  onUse: (text: string) => string | undefined;
}): ReactElement {
  const [replacing, setReplacing] = useState(false);
  return (
    <div className="flex flex-col gap-3 pt-2">
      {!adding && (
        <div className="flex flex-col gap-2">
          <Button
            variant="outline"
            size="sm"
            className="self-start"
            aria-expanded={replacing}
            onClick={() => {
              setReplacing((r) => !r);
            }}
          >
            {replacing ? 'Keep this config' : 'Use a new config'}
          </Button>
          {replacing && (
            <WireGuardImport
              first={false}
              onUse={(text) => {
                const err = onUse(text);
                if (err === undefined) setReplacing(false);
                return err;
              }}
            />
          )}
        </div>
      )}
      <WireGuardFields t={t} set={set} errors={errors} />
    </div>
  );
}

function ProfileNamer({
  name,
  error,
  busy,
  onChange,
  onSave,
  onCancel,
}: {
  name: string;
  error: string | undefined;
  busy: boolean;
  onChange: (name: string) => void;
  onSave: () => void;
  onCancel: () => void;
}): ReactElement {
  return (
    <form
      className="flex flex-col gap-2 pt-2"
      onSubmit={(e) => {
        e.preventDefault();
        if (error === undefined && !busy) onSave();
      }}
    >
      <Field
        id="vpn-t-profile-name"
        label="Profile name"
        hint="Saves the tunnel as it is here, under a name: it’s then the profile the tunnel runs."
        // a name not typed yet isn't an error, only not done
        error={name.trim() === '' ? undefined : error}
      >
        <Input
          id="vpn-t-profile-name"
          value={name}
          autoComplete="off"
          // eslint-disable-next-line jsx-a11y/no-autofocus -- it opens on a press of Save as a profile, to type the name
          autoFocus
          aria-invalid={name.trim() !== '' && error !== undefined}
          onChange={(e) => {
            onChange(e.target.value);
          }}
        />
      </Field>
      <div className="flex justify-end gap-2">
        <Button type="button" variant="ghost" size="sm" onClick={onCancel}>
          Cancel
        </Button>
        <Button type="submit" size="sm" disabled={error !== undefined || busy}>
          Save the tunnel and the profile
        </Button>
      </div>
    </form>
  );
}

function ProfileRow({
  p,
  data,
  current,
  elsewhere,
  onUse,
  onDelete,
}: {
  p: Profile;
  data: ClientData;
  /** the one the tunnel runs, or will once saved */
  current: boolean;
  /** another tunnel runs it */
  elsewhere: boolean;
  onUse: () => void;
  onDelete: () => void;
}): ReactElement {
  const where = data.tunnels.find((x) => x.name === runsIn(p, data));
  return (
    <li className="flex items-center gap-2 py-2">
      <div className="flex min-w-0 flex-1 flex-col">
        <span className="flex items-center gap-2 text-sm font-medium">
          <span className="truncate">{p.name}</span>
          {current && <Badge variant="secondary">This tunnel’s</Badge>}
        </span>
        <span className="truncate text-xs text-muted-foreground">
          {elsewhere && where !== undefined ? `Runs in ${labelOf(where)}` : profileSummary(p, data)}
        </span>
      </div>
      {!current && (
        <Button variant="outline" size="sm" disabled={elsewhere} onClick={onUse}>
          Use
        </Button>
      )}
      <Button
        variant="ghost"
        size="icon"
        className="size-8 text-muted-foreground hover:text-destructive"
        aria-label={`Delete the profile ${p.name}`}
        title={`Delete ${p.name}`}
        onClick={onDelete}
      >
        <Trash2Icon />
      </Button>
    </li>
  );
}
