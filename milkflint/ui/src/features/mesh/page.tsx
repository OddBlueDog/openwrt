import { carryOn } from '@/i18n/intl';
import { T, tx } from '@/i18n';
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
  MESH_BANDS,
  type MeshForm,
  type MeshPeer,
  type MeshRole,
  meshFormSchema,
  type MeshStatus,
  nodeTypeLabel,
  toChanges,
} from './model';
import { meshQueries, useSyncMesh } from './queries';

const meshSyntax = {
  daemon: 'mesh11sd',
  fullWpad: 'wpad-mbedtls',
  ipFull: 'ip-full',
  vxlan: 'vxlan',
  nftBridge: 'kmod-nft-bridge',
  basicWpad: 'wpad-basic',
  nodePrefix: 'meshnode-',
  portalDetect: 'portal_detect=1',
  meshId: 'MilkFlintMesh',
  packages: '-wpad-basic-mbedtls wpad-mbedtls mesh11sd ip-full vxlan kmod-nft-bridge',
  statusCommand: 'mesh11sd status',
  autoConfig: 'auto_config',
} as const;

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
        aria-label={shown ? tx('mesh', 'page.hidePassword') : tx('mesh', 'page.showPassword')}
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
    get label(): string {
      return tx('mesh', 'page.mainAuto');
    },
    get hint(): string {
      return tx('mesh', 'page.connectedToYourModemOnWANAuto');
    },
    icon: RouterIcon,
    get badge() {
      return <Badge>{tx('mesh', 'page.recommended')}</Badge>;
    },
  },
  {
    value: 'main-fixed',
    get label(): string {
      return tx('mesh', 'page.mainFixed');
    },
    get hint(): string {
      return tx('mesh', 'page.alwaysStaysTheMainRouterEvenWithout');
    },
    icon: RouterIcon,
  },
  {
    value: 'peer',
    get label(): string {
      return tx('mesh', 'page.accessPoint');
    },
    get hint(): string {
      return tx('mesh', 'page.extendsCoverageWirelesslyLeaveWANUnplugged');
    },
    icon: WaypointsIcon,
  },
];

const peerColumns: readonly Column<MeshPeer>[] = [
  {
    get label(): string {
      return tx('mesh', 'page.peerMAC');
    },
    cell: (p) => <span className="font-mono text-xs font-medium text-foreground">{p.mac}</span>,
    sort: (p) => p.mac,
  },
  {
    get label(): string {
      return tx('mesh', 'page.interface');
    },
    cell: (p) => <span className="font-mono text-xs text-muted-foreground">{p.iface}</span>,
  },
  {
    get label(): string {
      return tx('mesh', 'page.hops');
    },
    cell: (p) => <span className="tabular">{p.hop_count === null ? '—' : String(p.hop_count)}</span>,
    sort: (p) => p.hop_count ?? 99,
  },
  {
    get label(): string {
      return tx('mesh', 'page.signal');
    },
    cell: (p) => <span className="tabular">{p.signal === null ? '—' : `${String(p.signal)} dBm`}</span>,
    sort: (p) => p.signal ?? -999,
    sortDescFirst: true,
  },
  {
    get label(): string {
      return tx('mesh', 'page.metric');
    },
    cell: (p) => <span className="text-muted-foreground tabular">{p.metric === null ? '—' : String(p.metric)}</span>,
    sort: (p) => p.metric ?? 999999,
  },
  {
    get label(): string {
      return tx('mesh', 'page.nextHop');
    },
    cell: (p) => <span className="font-mono text-xs text-muted-foreground">{p.next_hop ?? '—'}</span>,
  },
];

function NotInFirmware(): ReactElement {
  return (
    <Alert variant="warning">
      <ShieldAlertIcon />
      <AlertTitle>{tx('mesh', 'page.notInThisFirmware')}</AlertTitle>
      <AlertDescription>
        <p>
          <T
            ns="mesh"
            k="page.missingPackages"
            values={{
              daemon: <code className="font-mono">{meshSyntax.daemon}</code>,
              wpad: <code className="font-mono">{meshSyntax.fullWpad}</code>,
              ip: <code className="font-mono">{meshSyntax.ipFull}</code>,
              vxlan: <code className="font-mono">{meshSyntax.vxlan}</code>,
              bridge: <code className="font-mono">{meshSyntax.nftBridge}</code>,
            }}
          />
        </p>
      </AlertDescription>
    </Alert>
  );
}

function Summary({ saved, status }: { saved: MeshForm; status: MeshStatus | undefined }): ReactElement {
  const peers = status?.peers ?? [];
  const stateBadge =
    status === undefined ? (
      <Badge variant="secondary">–</Badge>
    ) : status.running ? (
      <Badge variant="success">{tx('mesh', 'page.running')}</Badge>
    ) : saved.enabled ? (
      <Badge variant="warning">{tx('mesh', 'page.stopped')}</Badge>
    ) : (
      <Badge variant="secondary">{tx('mesh', 'page.off')}</Badge>
    );

  const roleText =
    saved.role === 'peer'
      ? tx('mesh', 'page.accessPoint')
      : saved.role === 'main-fixed'
        ? tx('mesh', 'page.mainFixed')
        : tx('mesh', 'page.mainAuto');
  const liveType = nodeTypeLabel(status?.local.node_type);
  const channel = status?.local.channel;
  const band = MESH_BANDS.find((b) => b === status?.local.band) ?? saved.band;

  return (
    <Answer columns={3} label={tx('mesh', 'page.meshSummary')}>
      <AnswerCell
        title={tx('mesh', 'page.80211sMesh')}
        value={
          <>
            {stateBadge}
            {saved.enabled && (
              <Badge variant="outline">{saved.autoConfig ? tx('mesh', 'page.autoConfig') : tx('mesh', 'page.testMode')}</Badge>
            )}
          </>
        }
        action={<GoLink to={pageLink('wifi-roaming')}>{tx('mesh', 'page.configureWiFiRoaming')}</GoLink>}
      >
        {status?.running !== saved.enabled
          ? null
          : saved.enabled
            ? saved.autoConfig
              ? tx('mesh', 'page.mesh11sdManagesThe80211sBackhaulAnd')
              : tx('mesh', 'page.daemonOnInTestModeAutoConfig')
            : tx('mesh', 'page.offNothingRunsInTheBackground')}
      </AnswerCell>
      <AnswerCell
        title={tx('mesh', 'page.thisNode')}
        value={
          <>
            <span className="text-base font-semibold text-foreground">{roleText}</span>
            {liveType !== null && <Badge variant="outline">{liveType}</Badge>}
          </>
        }
      >
        {channel !== null && channel !== undefined
          ? tx('mesh', 'page.backhaulChannel', { value: bandLabel(band), channel })
          : tx('mesh', 'page.backhaulMeshID', { value: bandLabel(band), autoMeshId: status?.local.mesh_id ?? saved.autoMeshId })}
      </AnswerCell>
      <AnswerCell
        title={tx('mesh', 'page.meshPeers')}
        value={<Figure>{status === undefined ? '–' : String(peers.length)}</Figure>}
      >
        {status?.running !== saved.enabled
          ? null
          : peers.length > 0
            ? tx('mesh', 'page.connectedOver80211sBackhaul')
            : saved.enabled
              ? tx('mesh', 'page.noPeersJoinedYetMatchMeshID')
              : tx('mesh', 'page.turnMeshOnToConnectWithOther')}
      </AnswerCell>
    </Answer>
  );
}

export function MeshPage(): ReactElement {
  return (
    <>
      <PageHeader title={tx('mesh', 'page.mesh')} description={tx('mesh', 'page.wireless80211sBackhaulBetweenOpenWrtAccess')} />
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
        note: tx('mesh', 'page.meshSettingsSaved'),
      });
      if (end.phase === 'done' && !end.nothingChanged) {
        // The settings are already committed. A retry only needs to sync the service.
        sync.mutate();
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

        {!busy &&
          (sync.isError || sync.data?.synced === false || (status !== undefined && status.running !== data.form.enabled)) && (
            <Alert variant="warning" role="alert">
              <TriangleAlertIcon />
              <AlertTitle>{tx('mesh', 'page.syncFailed')}</AlertTitle>
              <AlertDescription>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={() => {
                    sync.mutate();
                  }}
                >
                  {tx('common', 'tryAgain')}
                </Button>
              </AlertDescription>
            </Alert>
          )}

        {status?.wpad_mesh === false && (
          <Alert variant="warning">
            <TriangleAlertIcon />
            <AlertTitle>{tx('mesh', 'page.fullWpadRequiredFor80211sMesh')}</AlertTitle>
            <AlertDescription>
              <p>
                {tx('mesh', 'page.thisRouterAppearsToBeRunning')} <span className="font-mono">{meshSyntax.basicWpad}</span>
                {tx('mesh', 'page.install')} <span className="font-mono">{meshSyntax.fullWpad}</span>{' '}
                {tx('mesh', 'page.forEncrypted80211sMeshLinks')}
              </p>
            </AlertDescription>
          </Alert>
        )}

        {values.enabled && values.autoConfig && (
          <Alert variant="warning">
            <TriangleAlertIcon />
            <AlertTitle>{tx('mesh', 'page.autoConfigTakesOverThisRoutersWi')}</AlertTitle>
            <AlertDescription>
              <p>
                {tx('mesh', 'page.mesh11sdGivesEveryWiFiNetworkOn')} <span className="font-mono">{meshSyntax.nodePrefix}</span>{' '}
                {tx('mesh', 'page.andFourLettersOfItsMACDevices')}
              </p>
            </AlertDescription>
          </Alert>
        )}

        <Summary saved={data.form} status={status} />

        <Card>
          <CardHeading title={tx('mesh', 'page.settings')} description={tx('mesh', 'page.everyOpenWrtNodeInTheMeshMust')} />
          <CardContent className="flex flex-col gap-4">
            <div className="divide-y border-t">
              <form.Field name="enabled">
                {(field) => (
                  <SwitchField
                    field={field}
                    id={`${id}-enabled`}
                    label={tx('mesh', 'page.enable80211sMesh')}
                    {...explain(tx('mesh', 'page.runsOpenWrtsMesh11sdDaemonOffByDefault'), ['mesh11sd.setup.enabled'])}
                  />
                )}
              </form.Field>

              {values.enabled && (
                <form.Field name="autoConfig">
                  {(field) => (
                    <SwitchField
                      field={field}
                      id={`${id}-auto`}
                      label={tx('mesh', 'page.autoConfigureMeshInterfaces')}
                      {...explain(tx('mesh', 'page.letsMesh11sdCreateAndManageThe802'), ['mesh11sd.setup.auto_config'])}
                    />
                  )}
                </form.Field>
              )}
            </div>

            {values.enabled && (
              <>
                <div className="grid gap-2">
                  <span className="text-sm font-medium">{tx('mesh', 'page.role')}</span>
                  <ChoiceCards
                    label={tx('mesh', 'page.meshRole')}
                    value={values.role}
                    options={ROLE_OPTIONS}
                    columns={3}
                    onChange={(next) => {
                      form.setFieldValue('role', next);
                    }}
                  />
                  {values.role === 'peer' && (
                    <Note tone="warning" icon={<TriangleAlertIcon />}>
                      {tx('mesh', 'page.keepTheWANPortUnpluggedOnAn')} <span className="font-mono">{meshSyntax.daemon}</span>{' '}
                      {tx('mesh', 'page.staysInPeerMode')}
                      <span className="font-mono">{meshSyntax.portalDetect}</span>).
                    </Note>
                  )}
                </div>

                <div className="divide-y border-t">
                  <form.Field name="autoMeshId">
                    {(field) => (
                      <TextField
                        field={field}
                        id={`${id}-mesh-id`}
                        label={tx('mesh', 'page.meshID')}
                        className="max-w-sm font-mono"
                        placeholder={meshSyntax.meshId}
                        trim
                        {...explain(tx('mesh', 'page.sharedNameHashedIntoThe80211s'), ['mesh11sd.setup.auto_mesh_id'])}
                      />
                    )}
                  </form.Field>

                  <form.Field name="autoMeshKey">
                    {(field) => (
                      <FormField
                        field={field}
                        id={`${id}-mesh-key`}
                        label={tx('mesh', 'page.meshKey')}
                        {...explain(tx('mesh', 'page.passphraseForTheEncrypted80211sBackhaul'), ['mesh11sd.setup.auto_mesh_key'])}
                      >
                        {(control) => (
                          <div className="max-w-sm">
                            <SecretInput
                              id={control.id}
                              name={field.name}
                              value={field.state.value}
                              placeholder={tx('mesh', 'page.8OrMoreCharacters')}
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
                        label={tx('mesh', 'page.backhaulBand')}
                        options={data.bands.map((b) => ({ value: b, label: bandLabel(b) }))}
                        {...explain(tx('mesh', 'page.radioUsedForAPToAPBackhaul'), ['mesh11sd.setup.auto_mesh_band'])}
                      />
                    )}
                  </form.Field>
                </div>

                <MoreSettings summary={tx('mesh', 'page.gateAP', { value: gateSummary(values) })} forceOpen={gateError}>
                  <form.Field name="gateSsid">
                    {(field) => (
                      <TextField
                        field={field}
                        id={`${id}-gate-ssid`}
                        label={tx('mesh', 'page.gateWiFiNameSSID')}
                        className="max-w-sm"
                        maxLength={values.ssidSuffix ? 22 : 30}
                        placeholder="MilkFlint"
                        {...explain(tx('mesh', 'page.wiFiNameBroadcastByMeshGate'), ['mesh11sd.setup.mesh_gate_base_ssid'])}
                      />
                    )}
                  </form.Field>

                  <form.Field name="gateEncryption">
                    {(field) => (
                      <SelectField
                        field={field}
                        id={`${id}-gate-enc`}
                        label={tx('mesh', 'page.gateEncryption')}
                        triggerClassName="max-w-xs"
                        options={GATE_ENCRYPTIONS.map((v) => ({ value: v, label: encryptionLabel(v) }))}
                        {...explain(tx('mesh', 'page.securityModeForTheMeshGateWi'), ['mesh11sd.setup.mesh_gate_encryption'])}
                      />
                    )}
                  </form.Field>

                  {gateNeedsKey(values.gateEncryption) && (
                    <form.Field name="gateKey">
                      {(field) => (
                        <FormField
                          field={field}
                          id={`${id}-gate-key`}
                          label={tx('mesh', 'page.gatePassword')}
                          {...explain(tx('mesh', 'page.wiFiPasswordForTheGateSSID'), ['mesh11sd.setup.mesh_gate_key'])}
                        >
                          {(control) => (
                            <div className="max-w-sm">
                              <SecretInput
                                id={control.id}
                                name={field.name}
                                value={field.state.value}
                                placeholder={tx('mesh', 'page.863Characters')}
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
                        label={tx('mesh', 'page.appendMACSuffixToSSID')}
                        {...explain(tx('mesh', 'page.addsTheLastFourHexDigitsOf'), ['mesh11sd.setup.ssid_suffix_enable'])}
                      />
                    )}
                  </form.Field>
                </MoreSettings>
              </>
            )}
          </CardContent>
        </Card>

        <Card className="pb-0">
          <CardHeading title={tx('mesh', 'page.meshPeers')} description={tx('mesh', 'page.live80211sNeighboursAndPathMetrics')} />
          <DataTable
            label={tx('mesh', 'page.meshPeers')}
            columns={peerColumns}
            rows={peers}
            rowKey={(p) => `${p.iface}-${p.mac}`}
            empty={
              status?.running !== data.form.enabled
                ? '–'
                : data.form.enabled
                  ? tx('mesh', 'page.noPeersConnectedYetPowerOnAnother')
                  : tx('mesh', 'page.meshIsOff')
            }
            framed={false}
            inset
            wide="md"
          />
        </Card>

        <Card>
          <CardHeading
            title={tx('mesh', 'page.addAnotherOpenWrtAP')}
            description={tx('mesh', 'page.flashAnOpenWrt2512PeerAP')}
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
                  {copied ? <CheckIcon /> : <CopyIcon />} {copied ? tx('mesh', 'page.copied') : tx('mesh', 'page.copyScript')}
                </Button>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  onClick={() => {
                    downloadText('milkflint-mesh-peer.sh', script);
                  }}
                >
                  <DownloadIcon /> {tx('mesh', 'page.download')}
                </Button>
              </div>
            }
          />
          <CardContent className="flex flex-col gap-3">
            <ol className="list-decimal space-y-1.5 pl-5 text-sm text-muted-foreground">
              <li>
                {tx('mesh', 'page.inOpenWrtFirmwareSelector2512Replace')}{' '}
                <code className="font-mono text-foreground">{meshSyntax.packages}</code>.
              </li>
              <li>{tx('mesh', 'page.pasteTheScriptBelowIntoTheFirst')}</li>
              <li>
                {tx('mesh', 'page.once')} <code className="font-mono text-foreground">{meshSyntax.statusCommand}</code>{' '}
                {tx('mesh', 'page.looksHealthyTurn')} <code className="font-mono text-foreground">{meshSyntax.autoConfig}</code>
                {carryOn(tx('mesh', 'page.on'))}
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
