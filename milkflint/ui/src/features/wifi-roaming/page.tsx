import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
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

const roamingSyntax = { basicWpad: 'wpad-basic', fullWpad: 'wpad-mbedtls', domain: '4f57' } as const;

function Summary({ saved, status }: { saved: RoamingForm; status: RoamingStatus | undefined }): ReactElement {
  const standards = enabledStandards(saved);
  const roamingOn = standards.length > 0;
  const neighbors = status?.neighbors ?? [];

  const usteerBadge =
    status?.usteer_running === true ? (
      <Badge variant="success">{tx('wifi-roaming', 'page.running')}</Badge>
    ) : saved.usteer ? (
      <Badge variant="warning">{tx('wifi-roaming', 'page.stopped')}</Badge>
    ) : (
      <Badge variant="secondary">{tx('wifi-roaming', 'page.off')}</Badge>
    );

  return (
    <Answer columns={3} label={tx('wifi-roaming', 'page.wiFiRoamingSummary')}>
      <AnswerCell
        title={tx('wifi-roaming', 'page.roaming')}
        value={
          <>
            {roamingOn ? (
              <Badge variant="success">{tx('wifi-roaming', 'page.on')}</Badge>
            ) : (
              <Badge variant="secondary">{tx('wifi-roaming', 'page.off')}</Badge>
            )}
            {roamingOn && <span className="text-sm font-medium text-foreground">{standards.join(' · ')}</span>}
          </>
        }
        action={<GoLink to={pageLink('mesh')}>{tx('wifi-roaming', 'page.setUpWirelessMesh')}</GoLink>}
      >
        {roamingOn ? tx('wifi-roaming', 'page.useTheSameWiFiNamePassword') : tx('wifi-roaming', 'page.turnOnWhenYouHaveMoreThan')}
      </AnswerCell>
      <AnswerCell title={tx('wifi-roaming', 'page.steeringUsteer')} value={usteerBadge}>
        {status?.usteer_running === true
          ? tx('wifi-roaming', 'page.trackingCountPluralOneOtherAndSharing', { count: status.local_nodes })
          : saved.usteer
            ? tx('wifi-roaming', 'page.configuredWaitingForUsteerToStart')
            : tx('wifi-roaming', 'page.offNothingRunsInTheBackground')}
      </AnswerCell>
      <AnswerCell
        title={tx('wifi-roaming', 'page.neighbourAPs')}
        value={<Figure>{status === undefined ? '–' : String(neighbors.length)}</Figure>}
      >
        {neighbors.length > 0
          ? tx('wifi-roaming', 'page.otherAPsSeenOverYourNetworkBy')
          : saved.usteer
            ? tx('wifi-roaming', 'page.noneSeenYetEmptyIsNormalOn')
            : tx('wifi-roaming', 'page.turnOnUsteerToSeeOtherAccess')}
      </AnswerCell>
    </Answer>
  );
}

const neighborColumns: readonly Column<RoamingNeighbor>[] = [
  {
    get label(): string {
      return tx('wifi-roaming', 'page.network');
    },
    cell: (n) => <span className="font-medium text-foreground">{n.ssid ?? '—'}</span>,
    sort: (n) => n.ssid ?? '',
  },
  {
    label: 'BSSID',
    cell: (n) => <span className="font-mono text-xs">{n.bssid ?? n.node}</span>,
    sort: (n) => n.bssid ?? n.node,
  },
  {
    get label(): string {
      return tx('wifi-roaming', 'page.band');
    },
    cell: (n) => <span className="text-sm text-muted-foreground tabular">{formatFreq(n.freq)}</span>,
    sort: (n) => n.freq ?? 0,
  },
  {
    get label(): string {
      return tx('wifi-roaming', 'page.clients');
    },
    cell: (n) => <span className="tabular">{n.n_assoc === null ? '—' : String(n.n_assoc)}</span>,
    sort: (n) => n.n_assoc ?? -1,
    sortDescFirst: true,
  },
  {
    get label(): string {
      return tx('wifi-roaming', 'page.load');
    },
    cell: (n) => <span className="text-muted-foreground tabular">{n.load === null ? '—' : `${String(n.load)}%`}</span>,
    sort: (n) => n.load ?? -1,
    sortDescFirst: true,
  },
];

export function WifiRoamingPage(): ReactElement {
  return (
    <>
      <PageHeader
        title={tx('wifi-roaming', 'page.wiFiRoaming')}
        description={tx('wifi-roaming', 'page.smoothHandoffBetweenThisRouterAndYour')}
      />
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
        note: tx('wifi-roaming', 'page.wiFiRoamingSettingsSaved'),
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
            <AlertTitle>{tx('wifi-roaming', 'page.fullWpadNotInstalled')}</AlertTitle>
            <AlertDescription>
              <p>
                {tx('wifi-roaming', 'page.thisRouterAppearsToBeRunning')}{' '}
                <span className="font-mono">{roamingSyntax.basicWpad}</span>
                {tx('wifi-roaming', 'page.whichHasNo80211vBSSTransition')}{' '}
                <span className="font-mono">{roamingSyntax.fullWpad}</span> {tx('wifi-roaming', 'page.forFullRoamingSupport')}
              </p>
            </AlertDescription>
          </Alert>
        )}

        <Summary saved={data.form} status={status} />

        <div className="grid items-start gap-4 xl:grid-cols-[minmax(0,34rem)_minmax(0,1fr)]">
          <Card>
            <CardHeading
              title={tx('wifi-roaming', 'page.settings')}
              description={tx('wifi-roaming', 'page.copyTheSameSettingsOntoEveryOpenWrt')}
            />
            <CardContent className="flex flex-col">
              <div className="divide-y border-t">
                <form.Field name="ieee80211r">
                  {(field) => (
                    <SwitchField
                      field={field}
                      id={`${id}-11r`}
                      label={tx('wifi-roaming', 'page.fastTransition80211r')}
                      {...explain(tx('wifi-roaming', 'page.cutsReconnectTimeWhenMovingBetweenAPs'), [
                        'wireless.<iface>.ieee80211r',
                      ])}
                    />
                  )}
                </form.Field>

                {values.ieee80211r && (
                  <form.Field name="mobilityDomain">
                    {(field) => (
                      <TextField
                        field={field}
                        id={`${id}-md`}
                        label={tx('wifi-roaming', 'page.mobilityDomain')}
                        maxLength={4}
                        className="max-w-28 font-mono uppercase"
                        placeholder={roamingSyntax.domain}
                        trim
                        {...explain(tx('wifi-roaming', 'page.fourHexCharactersSharedByEveryAP'), [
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
                      label={tx('wifi-roaming', 'page.neighbourReports80211k')}
                      {...explain(tx('wifi-roaming', 'page.tellsDevicesWhichNearbyAPsShareThis'), [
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
                      label={tx('wifi-roaming', 'page.bSSTransition80211v')}
                      disabled={status?.wpad_full === false}
                      status={
                        status?.wpad_full === false ? (
                          <span className="text-xs text-warning">{tx('wifi-roaming', 'page.needsTheFullWpad')}</span>
                        ) : undefined
                      }
                      {...explain(tx('wifi-roaming', 'page.letsTheRouterSuggestAStrongerAP'), [
                        'wireless.<iface>.bss_transition',
                      ])}
                    />
                  )}
                </form.Field>

                <form.Field name="usteer">
                  {(field) => (
                    <SwitchField
                      field={field}
                      id={`${id}-usteer`}
                      label={tx('wifi-roaming', 'page.steeringHelperUsteer')}
                      disabled={!usteerInstalled}
                      status={
                        !usteerInstalled ? (
                          <span className="text-xs text-warning">{tx('wifi-roaming', 'page.packageUsteerIsNotInstalled')}</span>
                        ) : undefined
                      }
                      {...explain(tx('wifi-roaming', 'page.sharesNeighbourListsAcrossOpenWrtAPsOn'), [
                        'usteer.@usteer[-1].enabled',
                      ])}
                    />
                  )}
                </form.Field>
              </div>

              {unsupportedFtAps.length > 0 && (
                <Note tone="info" icon={<InfoIcon />} className="pb-3">
                  <T
                    ns="wifi-roaming"
                    k="page.openOrOWENetworksSkip80211r"
                    values={{ value: unsupportedFtAps.map((a) => a.ssid).join(', ') }}
                  />
                </Note>
              )}

              <MoreSettings summary={moreSettingsSummary(values, data.aps.length)} forceOpen={!values.applyAll}>
                <form.Field name="ftOverDs">
                  {(field) => (
                    <SwitchField
                      field={field}
                      id={`${id}-ft-ds`}
                      label={tx('wifi-roaming', 'page.fastTransitionOverLAN')}
                      disabled={!values.ieee80211r}
                      {...explain(tx('wifi-roaming', 'page.runsThe80211rHandshakeOverEthernet'), ['wireless.<iface>.ft_over_ds'])}
                    />
                  )}
                </form.Field>

                <form.Field name="applyAll">
                  {(field) => (
                    <SwitchField
                      field={field}
                      id={`${id}-all`}
                      label={tx('wifi-roaming', 'page.applyToAllHomeNetworks')}
                      {...explain(tx('wifi-roaming', 'page.appliesTheseSettingsToEveryNonGuest'), [
                        'milkflint.roaming.apply_all',
                        'milkflint.roaming.iface',
                      ])}
                    />
                  )}
                </form.Field>

                {!values.applyAll && (
                  <div className="flex flex-col gap-2 py-3">
                    {data.aps.length === 0 ? (
                      <p className="text-sm text-muted-foreground">
                        {tx('wifi-roaming', 'page.noHomeWiFiNetworksConfiguredYet')}
                      </p>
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
                            {ap.disabled && <Badge variant="secondary">{tx('wifi-roaming', 'page.off')}</Badge>}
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
            <CardHeading
              title={tx('wifi-roaming', 'page.neighbourAPs')}
              description={tx('wifi-roaming', 'page.otherAccessPointsSharingSteeringDataWith')}
            />
            <DataTable
              label={tx('wifi-roaming', 'page.neighbourAccessPoints')}
              columns={neighborColumns}
              rows={neighbors}
              rowKey={(n) => n.bssid ?? n.node}
              empty={
                data.form.usteer
                  ? tx('wifi-roaming', 'page.noOtherUsteerAPsSeenYetEnable')
                  : tx('wifi-roaming', 'page.steeringUsteerIsOffTurnItOn')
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
