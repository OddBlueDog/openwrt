// 802.11s wireless mesh via mesh11sd: role, shared Mesh ID/key, backhaul band,
// gate AP settings, live peer paths, and a first-boot script for peer APs.
// Off by default so nothing runs in the background or touches wireless/network
// until opted in.
import { useSuspenseQuery } from '@tanstack/react-query';
import {
  CheckIcon,
  CopyIcon,
  DownloadIcon,
  EyeIcon,
  EyeOffIcon,
  RouterIcon,
  ShieldAlertIcon,
  TriangleAlertIcon,
  WaypointsIcon,
} from 'lucide-react';
import { type ReactElement, useId, useMemo, useState } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { type Column, DataTable } from '@/components/data-table';
import { explain } from '@/components/explain';
import { FormField, FormSaveBar, SegmentedField, SelectField, SwitchField, TextField } from '@/components/form';
import { PageHeader } from '@/components/layout/page-header';
import { MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { PageBoundary } from '@/components/page-boundary';
import { Answer, AnswerCell, ChoiceCards, type ChoiceOption, Figure, GoLink } from '@/components/page-kit';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { useApply } from '@/hooks/use-apply';
import { formErrors } from '@/lib/form/errors';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { useLive } from '@/lib/query/use-live';
import { pageLink } from '@/lib/router';
import type { MeshData } from './api';
import {
  bandLabel,
  encryptionLabel,
  firstBootScript,
  GATE_ENCRYPTIONS,
  gateNeedsKey,
  gateSummary,
  type MeshForm,
  type MeshPeer,
  type MeshRole,
  meshFormSchema,
  type MeshStatus,
  nodeTypeLabel,
  toChanges,
} from './model';
import { meshQueries, useSyncMesh } from './queries';

function copyText(text: string): void {
  if (window.isSecureContext && 'clipboard' in navigator) {
    void navigator.clipboard.writeText(text);
    return;
  }
  const t = document.createElement('textarea');
  t.value = text;
  document.body.append(t);
  t.select();
  // eslint-disable-next-line @typescript-eslint/no-deprecated -- plain-http fallback
  document.execCommand('copy');
  t.remove();
}

function downloadText(filename: string, text: string): void {
  const blob = new Blob([text], { type: 'text/plain' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  a.click();
  URL.revokeObjectURL(url);
}

function SecretInput({
  id,
  name,
  value,
  placeholder,
  invalid,
  describedBy,
  onChange,
  onBlur,
}: {
  id: string;
  name: string;
  value: string;
  placeholder: string;
  invalid: boolean;
  describedBy?: string | undefined;
  onChange: (value: string) => void;
  onBlur: () => void;
}): ReactElement {
  const [shown, setShown] = useState(false);
  return (
    <div className="relative">
      <Input
        id={id}
        name={name}
        type={shown ? 'text' : 'password'}
        autoComplete="off"
        spellCheck={false}
        className="pr-10 font-mono"
        value={value}
        placeholder={placeholder}
        aria-invalid={invalid || undefined}
        aria-describedby={describedBy}
        onChange={(e) => {
          onChange(e.target.value);
        }}
        onBlur={onBlur}
      />
      <button
        type="button"
        aria-label={shown ? 'Hide password' : 'Show password'}
        onClick={() => {
          setShown((s) => !s);
        }}
        className="absolute top-1/2 right-1.5 inline-flex size-7 -translate-y-1/2 cursor-pointer items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
      >
        {shown ? <EyeOffIcon className="size-4" /> : <EyeIcon className="size-4" />}
      </button>
    </div>
  );
}

const ROLE_OPTIONS: readonly ChoiceOption<MeshRole>[] = [
  {
    value: 'main-auto',
    label: 'Main · auto',
    hint: 'Connected to your modem on WAN; auto-detects portal vs peer.',
    icon: RouterIcon,
    badge: <Badge>Recommended</Badge>,
  },
  {
    value: 'main-fixed',
    label: 'Main · fixed',
    hint: 'Always stays the main router, even without a WAN link.',
    icon: RouterIcon,
  },
  {
    value: 'peer',
    label: 'Access point',
    hint: 'Extends coverage wirelessly. Leave WAN unplugged.',
    icon: WaypointsIcon,
  },
];

const peerColumns: readonly Column<MeshPeer>[] = [
  {
    label: 'Peer MAC',
    cell: (p) => <span className="font-mono text-xs font-medium text-foreground">{p.mac}</span>,
    sort: (p) => p.mac,
  },
  {
    label: 'Interface',
    cell: (p) => <span className="font-mono text-xs text-muted-foreground">{p.iface}</span>,
  },
  {
    label: 'Hops',
    cell: (p) => <span className="tabular">{p.hop_count === null ? '—' : String(p.hop_count)}</span>,
    sort: (p) => p.hop_count ?? 99,
  },
  {
    label: 'Signal',
    cell: (p) => <span className="tabular">{p.signal === null ? '—' : `${String(p.signal)} dBm`}</span>,
    sort: (p) => p.signal ?? -999,
    sortDescFirst: true,
  },
  {
    label: 'Metric',
    cell: (p) => <span className="text-muted-foreground tabular">{p.metric === null ? '—' : String(p.metric)}</span>,
    sort: (p) => p.metric ?? 999999,
  },
  {
    label: 'Next hop',
    cell: (p) => <span className="font-mono text-xs text-muted-foreground">{p.next_hop ?? '—'}</span>,
  },
];

function NotInFirmware(): ReactElement {
  return (
    <Alert variant="warning">
      <ShieldAlertIcon />
      <AlertTitle>Not in this firmware</AlertTitle>
      <AlertDescription>
        <p>
          The <span className="font-mono">mesh11sd</span> package isn’t installed on this router. Install{' '}
          <span className="font-mono">wpad-mbedtls</span>, <span className="font-mono">mesh11sd</span>,{' '}
          <span className="font-mono">ip-full</span>, <span className="font-mono">vxlan</span> and{' '}
          <span className="font-mono">kmod-nft-bridge</span> to use 802.11s mesh.
        </p>
      </AlertDescription>
    </Alert>
  );
}

function Summary({ saved, status }: { saved: MeshForm; status: MeshStatus | undefined }): ReactElement {
  const peers = status?.peers ?? [];
  const stateBadge =
    status?.running === true ? (
      <Badge variant="success">Running</Badge>
    ) : saved.enabled ? (
      <Badge variant="warning">Stopped</Badge>
    ) : (
      <Badge variant="secondary">Off</Badge>
    );

  const roleText = saved.role === 'peer' ? 'Access point' : saved.role === 'main-fixed' ? 'Main · fixed' : 'Main · auto';
  const liveType = nodeTypeLabel(status?.local.node_type);
  const channel = status?.local.channel;

  return (
    <Answer columns={3} label="Mesh summary">
      <AnswerCell
        title="802.11s mesh"
        value={
          <>
            {stateBadge}
            {saved.enabled && <Badge variant="outline">{saved.autoConfig ? 'Auto-config' : 'Test mode'}</Badge>}
          </>
        }
        action={<GoLink to={pageLink('wifi-roaming')}>Configure Wi-Fi roaming</GoLink>}
      >
        {saved.enabled
          ? saved.autoConfig
            ? 'mesh11sd manages the 802.11s backhaul and gate APs.'
            : 'Daemon on in test mode (auto-config off).'
          : 'Off — nothing runs in the background.'}
      </AnswerCell>
      <AnswerCell
        title="This node"
        value={
          <>
            <span className="text-base font-semibold text-foreground">{roleText}</span>
            {liveType !== null && <Badge variant="outline">{liveType}</Badge>}
          </>
        }
      >
        {channel !== null && channel !== undefined
          ? `${bandLabel(saved.band)} backhaul · channel ${channel}`
          : `${bandLabel(saved.band)} backhaul · Mesh ID ${saved.autoMeshId}`}
      </AnswerCell>
      <AnswerCell title="Mesh peers" value={<Figure>{status === undefined ? '–' : String(peers.length)}</Figure>}>
        {peers.length > 0
          ? 'Connected over 802.11s backhaul.'
          : saved.enabled
            ? 'No peers joined yet. Match Mesh ID, key and band on each AP.'
            : 'Turn mesh on to connect with other OpenWrt 25.12+ APs.'}
      </AnswerCell>
    </Answer>
  );
}

export function MeshPage(): ReactElement {
  return (
    <>
      <PageHeader title="Mesh" description="Wireless 802.11s backhaul between OpenWrt access points." />
      <PageBoundary>
        <MeshBody />
      </PageBoundary>
    </>
  );
}

function MeshBody(): ReactElement {
  const { data } = useSuspenseQuery(meshQueries.settings());
  const live = useLive(meshQueries.status());
  const status = live.data ?? data.status ?? undefined;
  if (!data.installed) return <NotInFirmware />;
  return <MeshSettings data={data} status={status} />;
}

function MeshSettings({ data, status }: { data: MeshData; status: MeshStatus | undefined }): ReactElement {
  const id = useId();
  const { state, apply } = useApply();
  const sync = useSyncMesh();
  const [copied, setCopied] = useState(false);

  const settings = useSettingsForm({
    schema: meshFormSchema,
    saved: data.form,
    onSave: async (values) => {
      const end = await apply(toChanges(values, data.mesh, data.milkflint), {
        note: values.enabled ? 'Mesh settings saved.' : 'Mesh turned off and stopped.',
      });
      if (end.phase === 'done' && !end.nothingChanged) {
        try {
          await sync.mutateAsync();
        } catch {
          // UCI is already saved; live status refreshes the daemon state.
        }
      }
      return end;
    },
  });
  const { form } = settings;
  const values = useFormValues(form);
  const errors = formErrors(meshFormSchema, values);
  const gateError = errors['gateSsid'] !== undefined || errors['gateKey'] !== undefined;
  const script = useMemo(() => firstBootScript(values), [values]);
  const peers = status?.peers ?? [];
  const busy = state.phase === 'applying' || sync.isPending;

  return (
    <>
      <div className="flex flex-col gap-4">
        <ApplyStatus state={state} />

        {status?.wpad_mesh === false && (
          <Alert variant="warning">
            <TriangleAlertIcon />
            <AlertTitle>Full wpad required for 802.11s mesh</AlertTitle>
            <AlertDescription>
              <p>
                This router appears to be running <span className="font-mono">wpad-basic</span>. Install{' '}
                <span className="font-mono">wpad-mbedtls</span> for encrypted 802.11s mesh links.
              </p>
            </AlertDescription>
          </Alert>
        )}

        {values.enabled && values.autoConfig && (
          <Alert variant="warning">
            <TriangleAlertIcon />
            <AlertTitle>Auto-config takes over this router’s Wi-Fi</AlertTitle>
            <AlertDescription>
              <p>
                mesh11sd gives every Wi-Fi network on this router, guest networks too, the gate’s name, encryption and password
                below, and renames the router <span className="font-mono">meshnode-</span> and four letters of its MAC. Devices
                reconnect with the gate’s password. The gate settings start from your home network; check them before you save,
                and change mesh identity here rather than editing mesh interfaces by hand.
              </p>
            </AlertDescription>
          </Alert>
        )}

        <Summary saved={data.form} status={status} />

        <Card>
          <CardHeading title="Settings" description="Every OpenWrt node in the mesh must use the same Mesh ID, key and band." />
          <CardContent className="flex flex-col gap-4">
            <div className="divide-y border-t">
              <form.Field name="enabled">
                {(field) => (
                  <SwitchField
                    field={field}
                    id={`${id}-enabled`}
                    label="Enable 802.11s mesh"
                    {...explain('Runs OpenWrt’s mesh11sd daemon. Off by default so nothing runs in the background.', [
                      'mesh11sd.setup.enabled',
                    ])}
                  />
                )}
              </form.Field>

              {values.enabled && (
                <form.Field name="autoConfig">
                  {(field) => (
                    <SwitchField
                      field={field}
                      id={`${id}-auto`}
                      label="Auto-configure mesh interfaces"
                      {...explain(
                        'Lets mesh11sd create and manage the 802.11s backhaul and gate APs, which also renames this router’s Wi-Fi networks and sets their password to the gate’s. Keep off for a dry run first.',
                        ['mesh11sd.setup.auto_config'],
                      )}
                    />
                  )}
                </form.Field>
              )}
            </div>

            {values.enabled && (
              <>
                <div className="grid gap-2">
                  <span className="text-sm font-medium">Role</span>
                  <ChoiceCards
                    label="Mesh role"
                    value={values.role}
                    options={ROLE_OPTIONS}
                    columns={3}
                    onChange={(next) => {
                      form.setFieldValue('role', next);
                    }}
                  />
                  {values.role === 'peer' && (
                    <Note tone="warning" icon={<TriangleAlertIcon />}>
                      Keep the WAN port unplugged on an access point peer so <span className="font-mono">mesh11sd</span> stays in
                      peer mode (<span className="font-mono">portal_detect=1</span>).
                    </Note>
                  )}
                </div>

                <div className="divide-y border-t">
                  <form.Field name="autoMeshId">
                    {(field) => (
                      <TextField
                        field={field}
                        id={`${id}-mesh-id`}
                        label="Mesh ID"
                        className="max-w-sm font-mono"
                        placeholder="MilkFlintMesh"
                        trim
                        {...explain('Shared name hashed into the 802.11s mesh ID on every node.', [
                          'mesh11sd.setup.auto_mesh_id',
                        ])}
                      />
                    )}
                  </form.Field>

                  <form.Field name="autoMeshKey">
                    {(field) => (
                      <FormField
                        field={field}
                        id={`${id}-mesh-key`}
                        label="Mesh key"
                        {...explain('Passphrase for the encrypted 802.11s backhaul, the same on every node.', [
                          'mesh11sd.setup.auto_mesh_key',
                        ])}
                      >
                        {(control) => (
                          <div className="max-w-sm">
                            <SecretInput
                              id={control.id}
                              name={field.name}
                              value={field.state.value}
                              placeholder="8 or more characters"
                              invalid={control['aria-invalid'] === true}
                              describedBy={control['aria-describedby']}
                              onChange={(v) => {
                                field.handleChange(v);
                              }}
                              onBlur={field.handleBlur}
                            />
                          </div>
                        )}
                      </FormField>
                    )}
                  </form.Field>

                  <form.Field name="band">
                    {(field) => (
                      <SegmentedField
                        field={field}
                        id={`${id}-band`}
                        label="Backhaul band"
                        options={data.bands.map((b) => ({ value: b, label: bandLabel(b) }))}
                        {...explain('Radio used for AP-to-AP backhaul. 5 GHz is faster; 2.4 GHz reaches further through walls.', [
                          'mesh11sd.setup.auto_mesh_band',
                        ])}
                      />
                    )}
                  </form.Field>
                </div>

                <MoreSettings summary={`Gate AP: ${gateSummary(values)}`} forceOpen={gateError}>
                  <form.Field name="gateSsid">
                    {(field) => (
                      <TextField
                        field={field}
                        id={`${id}-gate-ssid`}
                        label="Gate Wi-Fi name (SSID)"
                        className="max-w-sm"
                        maxLength={values.ssidSuffix ? 22 : 30}
                        placeholder="MilkFlint"
                        {...explain('Wi-Fi name broadcast by mesh gate APs; spaces are stripped.', [
                          'mesh11sd.setup.mesh_gate_base_ssid',
                        ])}
                      />
                    )}
                  </form.Field>

                  <form.Field name="gateEncryption">
                    {(field) => (
                      <SelectField
                        field={field}
                        id={`${id}-gate-enc`}
                        label="Gate encryption"
                        triggerClassName="max-w-xs"
                        options={GATE_ENCRYPTIONS.map((v) => ({ value: v, label: encryptionLabel(v) }))}
                        {...explain('Security mode for the mesh gate Wi-Fi.', ['mesh11sd.setup.mesh_gate_encryption'])}
                      />
                    )}
                  </form.Field>

                  {gateNeedsKey(values.gateEncryption) && (
                    <form.Field name="gateKey">
                      {(field) => (
                        <FormField
                          field={field}
                          id={`${id}-gate-key`}
                          label="Gate password"
                          {...explain('Wi-Fi password for the gate SSID (8–63 characters).', ['mesh11sd.setup.mesh_gate_key'])}
                        >
                          {(control) => (
                            <div className="max-w-sm">
                              <SecretInput
                                id={control.id}
                                name={field.name}
                                value={field.state.value}
                                placeholder="8–63 characters"
                                invalid={control['aria-invalid'] === true}
                                describedBy={control['aria-describedby']}
                                onChange={(v) => {
                                  field.handleChange(v);
                                }}
                                onBlur={field.handleBlur}
                              />
                            </div>
                          )}
                        </FormField>
                      )}
                    </form.Field>
                  )}

                  <form.Field name="ssidSuffix">
                    {(field) => (
                      <SwitchField
                        field={field}
                        id={`${id}-suffix`}
                        label="Append MAC suffix to SSID"
                        {...explain(
                          'Adds the last four hex digits of each AP’s MAC to its SSID. Leave off for one shared roaming SSID.',
                          ['mesh11sd.setup.ssid_suffix_enable'],
                        )}
                      />
                    )}
                  </form.Field>
                </MoreSettings>
              </>
            )}
          </CardContent>
        </Card>

        <Card className="pb-0">
          <CardHeading title="Mesh peers" description="Live 802.11s neighbours and path metrics seen by this router." />
          <DataTable
            label="Mesh peers"
            columns={peerColumns}
            rows={peers}
            rowKey={(p) => `${p.iface}-${p.mac}`}
            empty={
              data.form.enabled
                ? 'No peers connected yet. Power on another OpenWrt 25.12+ AP with the same Mesh ID, key and band.'
                : 'Mesh is off.'
            }
            framed={false}
            inset
            wide="md"
          />
        </Card>

        <Card>
          <CardHeading
            title="Add another OpenWrt AP"
            description="Flash an OpenWrt 25.12+ peer AP with this first-boot script to join the same mesh."
            action={
              <div className="flex gap-2">
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={() => {
                    copyText(script);
                    setCopied(true);
                    window.setTimeout(() => {
                      setCopied(false);
                    }, 1500);
                  }}
                >
                  {copied ? <CheckIcon /> : <CopyIcon />} {copied ? 'Copied' : 'Copy script'}
                </Button>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  onClick={() => {
                    downloadText('milkflint-mesh-peer.sh', script);
                  }}
                >
                  <DownloadIcon /> Download
                </Button>
              </div>
            }
          />
          <CardContent className="flex flex-col gap-3">
            <ol className="list-decimal space-y-1.5 pl-5 text-sm text-muted-foreground">
              <li>
                In OpenWrt Firmware Selector (25.12+), replace basic wpad with{' '}
                <code className="font-mono text-foreground">
                  -wpad-basic-mbedtls wpad-mbedtls mesh11sd ip-full vxlan kmod-nft-bridge
                </code>
                .
              </li>
              <li>Paste the script below into the first-boot box, flash the AP, and leave its WAN port unplugged.</li>
              <li>
                Once <code className="font-mono text-foreground">mesh11sd status</code> looks healthy, turn{' '}
                <code className="font-mono text-foreground">auto_config</code> on.
              </li>
            </ol>
            <pre className="max-h-56 overflow-auto rounded-lg border bg-muted/40 p-3 font-mono text-xs leading-5 text-foreground">
              {script}
            </pre>
          </CardContent>
        </Card>
      </div>

      <FormSaveBar settings={settings} busy={busy} />
    </>
  );
}
