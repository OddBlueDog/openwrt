// Wi-Fi roaming: 802.11r (Fast Transition), 802.11k (neighbour reports),
// 802.11v (BSS transition) and OpenWrt's usteer steering daemon. Off by
// default so nothing runs in the background on a single router.
import { useSuspenseQuery } from '@tanstack/react-query';
import { InfoIcon, TriangleAlertIcon } from 'lucide-react';
import { type ReactElement, useId } from 'react';
import { ApplyStatus } from '@/components/apply-status';
import { CardHeading } from '@/components/card-heading';
import { type Column, DataTable } from '@/components/data-table';
import { explain } from '@/components/explain';
import { FormSaveBar, SwitchField, TextField } from '@/components/form';
import { PageHeader } from '@/components/layout/page-header';
import { MoreSettings } from '@/components/more-settings';
import { Note } from '@/components/note';
import { PageBoundary } from '@/components/page-boundary';
import { Answer, AnswerCell, Figure, GoLink } from '@/components/page-kit';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Card, CardContent } from '@/components/ui/card';
import { useApply } from '@/hooks/use-apply';
import { useFormValues, useSettingsForm } from '@/lib/form/use-settings-form';
import { useLive } from '@/lib/query/use-live';
import { pageLink } from '@/lib/router';
import type { RoamingData } from './api';
import {
  bandLabel,
  enabledStandards,
  formatFreq,
  moreSettingsSummary,
  type RoamingForm,
  type RoamingNeighbor,
  roamingFormSchema,
  type RoamingStatus,
  toChanges,
} from './model';
import { roamingQueries, useSyncRoaming } from './queries';

const plural = (n: number, one: string, many: string): string => `${String(n)} ${n === 1 ? one : many}`;

function Summary({ saved, status }: { saved: RoamingForm; status: RoamingStatus | undefined }): ReactElement {
  const standards = enabledStandards(saved);
  const roamingOn = standards.length > 0;
  const neighbors = status?.neighbors ?? [];

  const usteerBadge =
    status?.usteer_running === true ? (
      <Badge variant="success">Running</Badge>
    ) : saved.usteer ? (
      <Badge variant="warning">Stopped</Badge>
    ) : (
      <Badge variant="secondary">Off</Badge>
    );

  return (
    <Answer columns={3} label="Wi-Fi roaming summary">
      <AnswerCell
        title="Roaming"
        value={
          <>
            {roamingOn ? <Badge variant="success">On</Badge> : <Badge variant="secondary">Off</Badge>}
            {roamingOn && <span className="text-sm font-medium text-foreground">{standards.join(' · ')}</span>}
          </>
        }
        action={<GoLink to={pageLink('mesh')}>Set up wireless mesh</GoLink>}
      >
        {roamingOn
          ? 'Use the same Wi-Fi name, password and mobility domain on every AP.'
          : 'Turn on when you have more than one access point sharing the same Wi-Fi name.'}
      </AnswerCell>
      <AnswerCell title="Steering (usteer)" value={usteerBadge}>
        {status?.usteer_running === true
          ? `Tracking ${plural(status.local_nodes, 'local radio', 'local radios')} and sharing neighbour lists.`
          : saved.usteer
            ? 'Configured, waiting for usteer to start.'
            : 'Off — nothing runs in the background.'}
      </AnswerCell>
      <AnswerCell title="Neighbour APs" value={<Figure>{status === undefined ? '–' : String(neighbors.length)}</Figure>}>
        {neighbors.length > 0
          ? 'Other APs seen over your network by usteer.'
          : saved.usteer
            ? 'None seen yet. Empty is normal on a single router.'
            : 'Turn on usteer to see other access points.'}
      </AnswerCell>
    </Answer>
  );
}

const neighborColumns: readonly Column<RoamingNeighbor>[] = [
  {
    label: 'Network',
    cell: (n) => <span className="font-medium text-foreground">{n.ssid ?? '—'}</span>,
    sort: (n) => n.ssid ?? '',
  },
  {
    label: 'BSSID',
    cell: (n) => <span className="font-mono text-xs">{n.bssid ?? n.node}</span>,
    sort: (n) => n.bssid ?? n.node,
  },
  {
    label: 'Band',
    cell: (n) => <span className="text-sm text-muted-foreground tabular">{formatFreq(n.freq)}</span>,
    sort: (n) => n.freq ?? 0,
  },
  {
    label: 'Clients',
    cell: (n) => <span className="tabular">{n.n_assoc === null ? '—' : String(n.n_assoc)}</span>,
    sort: (n) => n.n_assoc ?? -1,
    sortDescFirst: true,
  },
  {
    label: 'Load',
    cell: (n) => <span className="text-muted-foreground tabular">{n.load === null ? '—' : `${String(n.load)}%`}</span>,
    sort: (n) => n.load ?? -1,
    sortDescFirst: true,
  },
];

export function WifiRoamingPage(): ReactElement {
  return (
    <>
      <PageHeader title="Wi-Fi roaming" description="Smooth handoff between this router and your other access points." />
      <PageBoundary>
        <RoamingBody />
      </PageBoundary>
    </>
  );
}

function RoamingBody(): ReactElement {
  const { data } = useSuspenseQuery(roamingQueries.settings());
  const live = useLive(roamingQueries.status());
  const status = live.data ?? data.status ?? undefined;
  return <RoamingSettings data={data} status={status} />;
}

function RoamingSettings({ data, status }: { data: RoamingData; status: RoamingStatus | undefined }): ReactElement {
  const id = useId();
  const { state, apply } = useApply();
  const sync = useSyncRoaming();

  const settings = useSettingsForm({
    schema: roamingFormSchema,
    saved: data.form,
    onSave: async (values) => {
      const end = await apply(toChanges(values, data.wireless, data.usteer, data.milkflint, status?.wpad_full !== false), {
        note: 'Wi-Fi roaming settings saved.',
      });
      if (end.phase === 'done' && !end.nothingChanged) {
        try {
          await sync.mutateAsync();
        } catch {
          // UCI is already applied; live status will reflect the daemon state.
        }
      }
      return end;
    },
  });
  const { form } = settings;
  const values = useFormValues(form);

  const targetedAps = values.applyAll ? data.aps : data.aps.filter((a) => values.selected.includes(a.name));
  const unsupportedFtAps = values.ieee80211r ? targetedAps.filter((a) => !a.supportsFt) : [];
  const usteerInstalled = status?.usteer_installed ?? true;
  const neighbors = status?.neighbors ?? [];
  const busy = state.phase === 'applying' || sync.isPending;

  return (
    <>
      <div className="flex flex-col gap-4">
        <ApplyStatus state={state} />

        {status?.wpad_full === false && (
          <Alert variant="warning">
            <TriangleAlertIcon />
            <AlertTitle>Full wpad not installed</AlertTitle>
            <AlertDescription>
              <p>
                This router appears to be running <span className="font-mono">wpad-basic</span>, which has no 802.11v BSS
                transition (an access point set up with it wouldn’t start), so it stays off. Install{' '}
                <span className="font-mono">wpad-mbedtls</span> for full roaming support.
              </p>
            </AlertDescription>
          </Alert>
        )}

        <Summary saved={data.form} status={status} />

        <div className="grid items-start gap-4 xl:grid-cols-[minmax(0,34rem)_minmax(0,1fr)]">
          <Card>
            <CardHeading title="Settings" description="Copy the same settings onto every OpenWrt AP sharing your Wi-Fi name." />
            <CardContent className="flex flex-col">
              <div className="divide-y border-t">
                <form.Field name="ieee80211r">
                  {(field) => (
                    <SwitchField
                      field={field}
                      id={`${id}-11r`}
                      label="Fast Transition (802.11r)"
                      {...explain(
                        'Cuts reconnect time when moving between APs. Leave off if mixing with older APs or devices that do not support 802.11r.',
                        ['wireless.<iface>.ieee80211r'],
                      )}
                    />
                  )}
                </form.Field>

                {values.ieee80211r && (
                  <form.Field name="mobilityDomain">
                    {(field) => (
                      <TextField
                        field={field}
                        id={`${id}-md`}
                        label="Mobility domain"
                        maxLength={4}
                        className="max-w-28 font-mono uppercase"
                        placeholder="4f57"
                        trim
                        {...explain('Four hex characters shared by every AP in your roaming group. Must match on every AP.', [
                          'wireless.<iface>.mobility_domain',
                        ])}
                      />
                    )}
                  </form.Field>
                )}

                <form.Field name="ieee80211k">
                  {(field) => (
                    <SwitchField
                      field={field}
                      id={`${id}-11k`}
                      label="Neighbour reports (802.11k)"
                      {...explain('Tells devices which nearby APs share this network so they scan less before roaming.', [
                        'wireless.<iface>.ieee80211k',
                      ])}
                    />
                  )}
                </form.Field>

                <form.Field name="bssTransition">
                  {(field) => (
                    <SwitchField
                      field={field}
                      id={`${id}-11v`}
                      label="BSS transition (802.11v)"
                      disabled={status?.wpad_full === false}
                      status={
                        status?.wpad_full === false ? (
                          <span className="text-xs text-warning">Needs the full wpad.</span>
                        ) : undefined
                      }
                      {...explain(
                        'Lets the router suggest a stronger AP when signal drops. Devices may ignore it if they prefer.',
                        ['wireless.<iface>.bss_transition'],
                      )}
                    />
                  )}
                </form.Field>

                <form.Field name="usteer">
                  {(field) => (
                    <SwitchField
                      field={field}
                      id={`${id}-usteer`}
                      label="Steering helper (usteer)"
                      disabled={!usteerInstalled}
                      status={
                        !usteerInstalled ? (
                          <span className="text-xs text-warning">Package usteer is not installed.</span>
                        ) : undefined
                      }
                      {...explain(
                        'Shares neighbour lists across OpenWrt APs on your LAN and nudges sticky clients via 802.11v.',
                        ['usteer.@usteer[-1].enabled'],
                      )}
                    />
                  )}
                </form.Field>
              </div>

              {unsupportedFtAps.length > 0 && (
                <Note tone="info" icon={<InfoIcon />} className="pb-3">
                  Open or OWE networks ({unsupportedFtAps.map((a) => a.ssid).join(', ')}) skip 802.11r automatically.
                </Note>
              )}

              <MoreSettings summary={moreSettingsSummary(values, data.aps.length)} forceOpen={!values.applyAll}>
                <form.Field name="ftOverDs">
                  {(field) => (
                    <SwitchField
                      field={field}
                      id={`${id}-ft-ds`}
                      label="Fast Transition over LAN"
                      disabled={!values.ieee80211r}
                      {...explain(
                        'Runs the 802.11r handshake over Ethernet between APs. Off (over the air) is more reliable on most phones.',
                        ['wireless.<iface>.ft_over_ds'],
                      )}
                    />
                  )}
                </form.Field>

                <form.Field name="applyAll">
                  {(field) => (
                    <SwitchField
                      field={field}
                      id={`${id}-all`}
                      label="Apply to all home networks"
                      {...explain('Applies these settings to every non-guest AP interface. Guest networks stay separate.', [
                        'milkflint.roaming.apply_all',
                        'milkflint.roaming.iface',
                      ])}
                    />
                  )}
                </form.Field>

                {!values.applyAll && (
                  <div className="flex flex-col gap-2 py-3">
                    {data.aps.length === 0 ? (
                      <p className="text-sm text-muted-foreground">No home Wi-Fi networks configured yet.</p>
                    ) : (
                      data.aps.map((ap) => {
                        const checked = values.selected.includes(ap.name);
                        return (
                          <label key={ap.name} className="flex min-h-7 cursor-pointer items-center gap-2.5 text-sm">
                            <input
                              type="checkbox"
                              className="size-4 accent-primary"
                              checked={checked}
                              onChange={(e) => {
                                const on = e.target.checked;
                                form.setFieldValue(
                                  'selected',
                                  on ? [...new Set([...values.selected, ap.name])] : values.selected.filter((n) => n !== ap.name),
                                );
                              }}
                            />
                            <span className="font-medium text-foreground">{ap.ssid}</span>
                            {ap.band !== '' && <Badge variant="outline">{bandLabel(ap.band)}</Badge>}
                            <span className="font-mono text-xs text-muted-foreground">{ap.name}</span>
                            {ap.disabled && <Badge variant="secondary">Off</Badge>}
                          </label>
                        );
                      })
                    )}
                  </div>
                )}
              </MoreSettings>
            </CardContent>
          </Card>

          <Card className="pb-0">
            <CardHeading title="Neighbour APs" description="Other access points sharing steering data with usteer on your LAN." />
            <DataTable
              label="Neighbour access points"
              columns={neighborColumns}
              rows={neighbors}
              rowKey={(n) => n.bssid ?? n.node}
              empty={
                data.form.usteer
                  ? 'No other usteer APs seen yet. Enable usteer on your other OpenWrt APs on the same LAN.'
                  : 'Steering (usteer) is off. Turn it on when running multiple access points.'
              }
              framed={false}
              inset
              wide="sm"
            />
          </Card>
        </div>
      </div>

      <FormSaveBar settings={settings} busy={busy} />
    </>
  );
}
