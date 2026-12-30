import { priorityLabel, queueName } from './priority-labels';
import { readStateLabel } from '../sqm/priority-readings';
import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { Link } from '@tanstack/react-router';
import { ArrowDownIcon, ArrowUpIcon, ChevronRightIcon, CircleHelpIcon, GlobeIcon, NetworkIcon, WifiIcon } from 'lucide-react';
import { type ReactElement, type ReactNode, use, useId, useState } from 'react';
import { Badge } from '@/components/ui/badge';
import { type TabItem, TabPanel, Tabs } from '@/components/ui/tabs';
import { Button } from '@/components/ui/button';
import { Card, CardContent, CardTitle } from '@/components/ui/card';
import { Input } from '@/components/ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { SheetDescription, SheetTitle } from '@/components/ui/sheet';
import { formatBitrate, listText } from '@/lib/format';
import { pageLink } from '@/lib/router';
import { focusAfterRender } from '@/lib/focus';
import { useOpenWifiMap } from '../priority-entry';
import { qosMapChoice } from '../wifi/qos-map';
import type { PriorityAp } from './api';
import { isOn, type PriorityData, type PriorityForm } from './model';
import { sideLabel, classNames, directions, type ClassIndex } from '../sqm/priority-classes';
import { classShare, runningWash } from '../sqm/priority-diagnostics';
import { directionText, queueLabel } from '../sqm/priority-figures';
import { categories, diffserv4, markingLabel, parseMark, priorityMap, userPriority, wifiQueues } from './priority-match';
import { MapContext } from './priority-map-context';
import { PrioritySheet } from './priority-sheet';
import { OrderTable } from './priority-order';
import { priorities, type Service } from './priority-presets';
import type { PriorityReadings } from './priority-readings';
import { restoredByWorker } from './priority-diagnostics';

type Priority = Service['priority'];
const wifiBand = (band: string) => ({ '2g': '2.4 GHz', '5g': '5 GHz', '6g': '6 GHz' })[band] ?? band;
const apName = (ap: PriorityAp) =>
  [ap.ssid === '' ? tx('priorities', 'priorityOverview.unnamed') : ap.ssid, wifiBand(ap.band), ap.iface]
    .filter(Boolean)
    .join(' · ');

function lookup(dscp: number, map: string): string {
  const up = userPriority(dscp, map);
  return up === undefined
    ? tx('priorities', 'priorityCompare.unknown')
    : (categories[up] === undefined ? tx('priorities', 'priorityCompare.unknown') : queueName(categories[up])) +
        tx('priorities', 'priorityOverview.uP') +
        String(up);
}

export function MarkLookup({ apply }: { apply?: (mark: number) => void }): ReactElement {
  const id = useId();
  const [text, edit] = useState('');
  const { maps, ethernet } = use(MapContext);
  const number = parseMark(text);
  const fields = (
    <div className="grid justify-items-start gap-2">
      <label htmlFor={id} className="grid gap-1">
        {tx('priorities', 'priorityOverview.dSCPNameOrNumber')}
        <Input
          id={id}
          placeholder={tx('priorities', 'priorityOverview.eFOr063')}
          value={text}
          onChange={(e) => {
            edit(e.target.value);
          }}
        />
      </label>
      {number === undefined ? (
        text !== '' && <p role="status">{tx('priorities', 'priorityOverview.enterADSCPNameOrANumber')}</p>
      ) : (
        <>
          <p role="status">
            <T
              ns="priorities"
              k="priorityOverview.ifUnchangedDiffserv4"
              values={{
                value: markingLabel(number),
                value2: classNames[diffserv4(number)],
                value3: ethernet
                  ? tx('priorities', 'priorityOverview.ethernetHasNoWiFiCategory')
                  : ((maps?.length ?? 0) > 0
                      ? tx('priorities', 'priorityOverview.wiFi')
                      : tx('priorities', 'priorityOverview.wiFiDefault')) +
                    [...new Set((maps && maps.length > 0 ? maps : ['']).map((map) => lookup(number, map)))].join(' / '),
              }}
            />
          </p>
          {(number === 48 || number === 56) && (
            <p>{tx('priorities', 'priorityOverview.automaticPrioritiesResetRemainingCS6AndCS7')}</p>
          )}
          {apply && (
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() => {
                apply(number);
              }}
            >
              {tx('priorities', 'priorityOverview.useAsIncomingFilter')}
            </Button>
          )}
        </>
      )}
    </div>
  );
  return apply ? (
    <details className="text-xs">
      <summary className="cursor-pointer py-2 font-medium hover:text-primary">
        {tx('priorities', 'priorityOverview.lookUpAMark')}
      </summary>
      {fields}
    </details>
  ) : (
    fields
  );
}

function EligibleNetworks({ shaping }: { shaping: boolean }): ReactElement {
  return (
    <div className="grid gap-4">
      <SheetTitle>{tx('priorities', 'priorityOverview.eligibleNetworks')}</SheetTitle>
      <SheetDescription>{tx('priorities', 'priorityOverview.rulesApplyToOutgoingInternetTrafficFrom')}</SheetDescription>
      <section className="grid gap-2">
        <h3 className="font-semibold">{tx('priorities', 'priorityOverview.whichDevicesQualify')}</h3>
        <p>{tx('priorities', 'priorityOverview.theRouterNeedsAMainLANIt')}</p>
        <p>{tx('priorities', 'priorityOverview.localTransfersTrafficFromTheRouterAnd')}</p>
      </section>
      <section className="grid gap-2 border-t pt-4">
        <h3 className="font-semibold">{tx('priorities', 'priorityOverview.mainLAN')}</h3>
        <p>{tx('priorities', 'priorityOverview.networksOnTheSameInterfaceFollowThese')}</p>
        <ol className="grid list-decimal gap-2 pl-5">
          <li>
            <strong>{tx('priorities', 'priorityOverview.explicitRules')}</strong>{' '}
            {tx('priorities', 'priorityOverview.theFirstMatchWinsUnmarkedMeansDSCP')}
          </li>
          <li>
            <strong>{tx('priorities', 'priorityOverview.deviceTrust')}</strong>{' '}
            {tx('priorities', 'priorityOverview.ignoredMarksBecomeNormalAutomaticPrioritiesReset')}
          </li>
          <li>
            <strong>{tx('priorities', 'priorityOverview.gamingPresets')}</strong>{' '}
            {tx('priorities', 'priorityOverview.theseCheckUnmarkedPacketsEvenWithAutomatic')}
          </li>
          <li>
            <strong>{tx('priorities', 'priorityOverview.automaticPriorities')}</strong>{' '}
            {tx('priorities', 'priorityOverview.teamsAudioRequestsVoiceTeamsVideoAnd')}
          </li>
        </ol>
      </section>
      <section className="grid gap-2 border-t pt-4">
        <h3 className="font-semibold">{tx('priorities', 'priorityOverview.separateGuestsAndVLANs')}</h3>
        <p>{tx('priorities', 'priorityOverview.explicitRulesRunFirstAutomaticPrioritiesThen')}</p>
      </section>
      <p className="border-t pt-4">
        {shaping ? (
          <>
            {tx('priorities', 'priorityOverview.whileSmartQueueIsOnADevice')}{' '}
            <Link className="link" {...pageLink('vpn-client')}>
              {tx('priorities', 'priorityOverview.sendThroughAVPN')}
            </Link>{' '}
            {tx('priorities', 'priorityOverview.and')}{' '}
            <Link className="link" {...pageLink('tailscale')}>
              {tx('menu', 'page.tailscale.title')}
            </Link>
            .
          </>
        ) : (
          tx('priorities', 'priorityOverview.devicesThatGoThroughAVPNOr')
        )}{' '}
        <T
          ns="priorities"
          k="priorityOverview.firewallEffects"
          values={{
            link: (text) => (
              <Link className="link" {...pageLink('firewall')}>
                {text}
              </Link>
            ),
          }}
        />
      </p>
    </div>
  );
}

function Networks({
  aps,
  pick,
  priority,
}: {
  aps: PriorityAp[];
  pick: (iface: string) => void;
  priority: Priority;
}): ReactElement {
  const open = useOpenWifiMap();
  const groups = new Map<string, PriorityAp[]>();
  for (const ap of aps) groups.set(ap.map, [...(groups.get(ap.map) ?? []), ap]);
  return (
    <div className="grid gap-4">
      <SheetTitle>{tx('priorities', 'priorityOverview.wiFiToDevices')}</SheetTitle>
      <SheetDescription>{tx('priorities', 'priorityOverview.enabledAccessPointsInYourSettingsChoosing')}</SheetDescription>
      {aps.length === 0 && <p>{tx('priorities', 'priorityOverview.noEnabledAccessPointsConfirmedTheComparison')}</p>}
      {[...groups].map(([map, group]) => (
        <section key={map} className="grid gap-3 border-t pt-3">
          <h3 className="font-semibold">
            {map === 'unknown'
              ? tx('priorities', 'priorityOverview.radioUnavailable')
              : {
                  edge: tx('priorities', 'priorityOverview.milkFlintDefault'),
                  openwrt: 'OpenWrt',
                  custom: tx('priorities', 'priorityMatch.customMap'),
                }[qosMapChoice(map)]}{' '}
            · {priorityLabel(priority)} → {lookup(priorityMap[priority].dscp, map)}
          </h3>
          {group.map((ap) => (
            <div key={ap.iface} className="grid justify-items-start gap-1">
              <span className="font-medium">{apName(ap)}</span>
              <span className="text-xs text-muted-foreground">{[ap.radio, ...ap.networks].filter(Boolean).join(' · ')}</span>
              <div className="flex flex-wrap items-center gap-x-4">
                <Button
                  type="button"
                  variant="link"
                  className="min-h-11"
                  aria-label={tx('priorities', 'priorityOverview.preview') + apName(ap)}
                  onClick={() => {
                    pick(ap.iface);
                  }}
                >
                  {tx('priorities', 'priorityOverview.preview')}
                </Button>
                {ap.editable ? (
                  <Button
                    type="button"
                    variant="link"
                    className="min-h-11"
                    onClick={() => {
                      open(ap.iface);
                    }}
                  >
                    {tx('priorities', 'priorityOverview.wiFiDriver')} <ChevronRightIcon />
                  </Button>
                ) : (
                  <span className="text-xs">{tx('priorities', 'priorityOverview.manageInLuCIWireless')}</span>
                )}
              </div>
            </div>
          ))}
          {map !== '' && map !== 'unknown' && (
            <details>
              <summary className="cursor-pointer">{tx('priorities', 'priorityOverview.qoSMap')}</summary>
              <code className="text-xs">{map}</code>
            </details>
          )}
        </section>
      ))}
      <Button
        type="button"
        variant="outline"
        onClick={() => {
          pick('');
        }}
      >
        {tx('priorities', 'priorityOverview.compareNetworks')}
      </Button>
    </div>
  );
}

function PriorityGuide({
  priority,
  data,
  readings,
}: {
  priority: Priority;
  data: PriorityData;
  readings: PriorityReadings;
}): ReactElement {
  const { maps, ethernet } = use(MapContext);
  const output = priorityMap[priority];
  const { lan, queues } = readings;
  const { shaping } = use(MapContext);
  const restored = lan.status?.restored;
  // Smart Queue's queues put marks back, unless they run with other settings
  const byWorker = restoredByWorker(restored);
  const byQueue = shaping && !byWorker;
  const flags = byQueue
    ? ([
        [tx('priorities', 'priorityOverview.restoreRepliesInSettings'), data.sqm.form.restoreDscp],
        [tx('priorities', 'priorityOverview.kernelLearning'), lan.status?.dscp_learn],
        [tx('priorities', 'priorityOverview.kernelRestoration'), lan.status?.dscp_restore],
        [tx('priorities', 'priorityOverview.runningWash'), runningWash(queues.lines.Download?.source)],
      ] as const)
    : ([
        [tx('priorities', 'priorityOverview.restoredOnTheWayToYourDevices'), byWorker ? restored === 'router' : undefined],
      ] as const);
  return (
    <div className="grid gap-5">
      <header className="grid gap-1">
        <SheetTitle>{tx('priorities', 'priorityOverview.howPrioritiesWork')}</SheetTitle>
        <SheetDescription>{tx('priorities', 'priorityOverview.dSCPIsAPriorityLabelOnA')}</SheetDescription>
      </header>
      <section className="grid gap-2">
        <h3 className="font-semibold">{tx('priorities', 'priorityOverview.lookUpAMark')}</h3>
        <MarkLookup />
      </section>
      <section className="grid gap-2 border-t pt-4">
        <h3 className="font-semibold">
          <T ns="priorities" k="priorityOverview.onTheInternet" values={{ value: priorityLabel(priority) }} />
        </h3>
        <p>
          <T
            ns="priorities"
            k="priorityOverview.matchingPacketsRequest"
            values={{
              code: output.code,
              dscp: output.dscp,
              value: shaping
                ? tx('priorities', 'priorityOverview.classDetail', { name: queueName(output.cake) })
                : tx('priorities', 'priorityOverview.smartQueueIsOffSoYourRouter'),
            }}
          />
        </p>
        {shaping && <p>{tx('priorities', 'priorityOverview.trafficOverAClasssPriorityLimitGives')}</p>}
      </section>
      <section className="grid gap-2 border-t pt-4">
        <h3 className="font-semibold">{tx('priorities', 'priorityOverview.repliesToYourDevice')}</h3>
        <p>
          {byQueue
            ? tx('priorities', 'priorityOverview.cAKECanRestoreTheOutgoingMarkBefore')
            : restored === 'nowhere'
              ? tx('priorities', 'priorityOverview.thisRoutersKernelCantPutTheOutgoing')
              : restored === 'retrying'
                ? tx('priorities', 'priorityOverview.theRouterCouldntSetUpPuttingThe')
                : tx('priorities', 'priorityOverview.theRouterNotesTheMarkEachConnection')}
        </p>
        <dl className="divide-y">
          {flags.map(([label, value]) => (
            <div key={label} className="flex items-baseline justify-between gap-3 py-2">
              <dt className="text-muted-foreground">{label}</dt>
              <dd className="font-medium">
                {value === true
                  ? tx('priorities', 'priorityOverview.on')
                  : value === false
                    ? tx('priorities', 'priorityActivity.off')
                    : tx('priorities', 'priorityCompare.unknown')}
              </dd>
            </div>
          ))}
        </dl>
        <p>
          {ethernet
            ? tx('priorities', 'priorityOverview.ethernetHasNoWiFiCategoryLocal')
            : tx('priorities', 'priorityOverview.expectedQueue', {
                code: output.code,
                queues: [...new Set((maps && maps.length > 0 ? maps : ['']).map((map) => lookup(output.dscp, map)))].join(' / '),
              })}
        </p>
      </section>
      <p className="text-xs text-muted-foreground">
        {tx('priorities', 'priorityOverview.previewingANetworkLeavesYourSettingsUnchanged')}
      </p>
    </div>
  );
}

function Explanation({ priority, data }: { priority: Priority; data: PriorityData }): ReactElement {
  const { maps, ethernet, shaping } = use(MapContext);
  const line = data.sqm.form;
  const { tin } = priorityMap[priority];
  const peer = priorities.find((key) => key !== priority && priorityMap[key].tin === tin);
  const categories = wifiQueues(priority, maps);
  const others = priorities
    .filter((key) => key !== priority && wifiQueues(key, maps).join() === categories.join())
    .map(priorityLabel);
  const share = classShare[tin];
  const speeds =
    share && shaping
      ? (['downloadMbit', 'uploadMbit'] as const).flatMap((key) => {
          const mbit = Number(line[key]);
          return Number.isFinite(mbit) && mbit > 0
            ? [
                tx('priorities', key === 'downloadMbit' ? 'priorityOverview.downSpeed' : 'priorityOverview.upSpeed', {
                  rate: formatBitrate(mbit * 1e6 * share.fraction),
                }),
              ]
            : [];
        })
      : [];
  return (
    <div role="status" className="grid gap-1">
      <p className="font-medium">
        {shaping &&
          priorityLabel(priority) +
            (peer !== undefined
              ? tx('priorities', 'priorityOverview.sharesTheTopInternetClassWith') + priorityLabel(peer)
              : tx('priorities', 'priorityOverview.hasItsOwnInternetClass')) +
            '. '}
        {ethernet
          ? tx('priorities', 'priorityOrder.ethernetHasNoWiFiCategory')
          : categories.length > 1
            ? tx('priorities', 'priorityOverview.wiFiPriorityVariesByNetwork')
            : categories[0] === 'Custom map'
              ? tx('priorities', 'priorityOverview.wiFiPriorityIsUnknown')
              : others.length > 0
                ? tx('priorities', 'priorityOverview.onWiFi') +
                  (shaping ? tx('priorities', 'priorityOverview.it') : ', ' + priorityLabel(priority)) +
                  tx('priorities', 'priorityOverview.sharesAQueueWith') +
                  listText(others) +
                  '.'
                : tx('priorities', 'priorityOverview.wiFiUses') + queueName(categories[0] ?? 'Custom map') + '.'}
      </p>
      <p className="text-xs text-muted-foreground tabular">
        {!shaping
          ? tx('priorities', 'priorityOverview.yourInternetConnectionHasNoClassesWhile')
          : tin === 0
            ? tx('priorities', 'priorityOverview.backgroundWaitsBehindEverythingElseButKeeps')
            : !share
              ? tx('priorities', 'priorityOverview.normalUsesWhateverTheClassesAboveIt')
              : classNames[tin] +
                tx('priorities', 'priorityOverview.keepsPriorityUpTo') +
                String(share.fraction * 100) +
                tx('priorities', 'priorityOverview.ofTheLine') +
                (speeds.length > 0 ? ' · ' + speeds.join(' · ') : '')}
      </p>
    </div>
  );
}

export type PriorityView = 'map' | 'activity' | 'matches';

interface OverviewProps {
  data: PriorityData;
  values: PriorityForm;
  readings: PriorityReadings;
  aps: PriorityAp[];
  mapIssue: string | undefined;
  iface: string;
  pick: (id: string) => void;
  priority: Priority;
  select: (priority: Priority) => void;
  filter: (priority: Priority) => void;
  activity: (tin?: ClassIndex) => void;
  setup: () => void;
  view: PriorityView;
  changeView: (view: PriorityView) => void;
  dashboard: ReactNode;
  matches: ReactNode;
  settings: () => void;
  trust: () => void;
}

function RunningNow({
  data,
  values,
  readings,
  aps,
  mapIssue,
  setup,
  settings,
  trust,
  networks,
  eligible,
}: Pick<OverviewProps, 'data' | 'values' | 'readings' | 'aps' | 'mapIssue' | 'setup' | 'settings' | 'trust'> & {
  networks: () => void;
  eligible: () => void;
}): ReactElement {
  const { lan, queues } = readings;
  const saved = data.form;
  const shaping = data.sqm.form.enabled;
  const active = isOn(saved);
  const restored = active ? lan.status?.restored : undefined;
  const state = lan.status?.classifier_state;
  const count = saved.custom ? saved.rules.filter((r) => r.enabled).length : saved.rules.length;
  const apMaps = new Set(aps.map((ap) => ap.map)).size;
  const status = !active
    ? tx('priorities', 'priorityOverview.paused')
    : lan.changed
      ? tx('priorities', 'priorityOverview.changed')
      : state === 'active'
        ? tx('priorities', 'priorityMatch.active')
        : state === 'off'
          ? tx('priorities', 'priorityActivity.off')
          : state === 'uncertain'
            ? tx('priorities', 'priorityMatch.uncertain')
            : lan.state === 'Ready'
              ? tx('priorities', 'priorityOverview.statusUnknown')
              : readStateLabel(lan.state);
  return (
    <Card aria-labelledby="priority-now" className="@container/now gap-0 py-0">
      <CardTitle id="priority-now" className="border-b px-5 pt-4 pb-3">
        {tx('priorities', 'priorityOverview.runningNow')}
      </CardTitle>
      <CardContent className="grid grid-cols-1 divide-y px-4 text-sm @min-[40rem]/now:grid-cols-3 @min-[40rem]/now:divide-x @min-[40rem]/now:divide-y-0 @min-[40rem]/now:px-0 [&_button]:h-auto [&_button]:min-h-8 [&_button]:justify-start [&_button]:gap-0.5 [&_button]:px-0 [&_button]:text-xs [&>section]:flex [&>section]:min-w-0 [&>section]:flex-col [&>section]:gap-2 [&>section]:py-3 @min-[40rem]/now:[&>section]:px-4 @min-[55rem]/overview:[&>section]:py-4">
        <section>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h3 className="flex items-center gap-2 font-medium">
              <NetworkIcon className="size-4 text-muted-foreground" aria-hidden /> {tx('priorities', 'priorityOverview.lANRules')}
            </h3>
            <Badge
              variant={
                active && !lan.changed && state === 'active'
                  ? 'success'
                  : lan.changed || state === 'uncertain'
                    ? 'warning'
                    : 'secondary'
              }
            >
              {status}
            </Badge>
          </div>
          <p className="text-xs text-muted-foreground">
            {saved.automatic && tx('priorities', 'priorityOverview.automaticOn')}
            {count} {tx('priorities', 'presetDialog.ruleWord', { count })}{' '}
            {saved.custom ? tx('priorities', 'priorityOverview.enabled') : tx('priorities', 'priorityOverview.saved')}
            {!saved.custom && saved.rules.length > 0 && tx('priorities', 'priorityOverview.customRulesPaused')}
          </p>
          <div className="mt-auto flex flex-wrap gap-x-4">
            <Button type="button" variant="link" aria-haspopup="dialog" onClick={eligible}>
              {tx('priorities', 'priorityOverview.eligibleNetworks')} <ChevronRightIcon />
            </Button>
            {(values.automatic || values.custom) && (
              <Button type="button" variant="link" aria-haspopup="dialog" onClick={trust}>
                {tx('priorities', 'priorityOverview.deviceTrustAndAlerts')} <ChevronRightIcon />
              </Button>
            )}
          </div>
        </section>
        <section aria-label={tx('priorities', 'priorityOverview.internetQueues')}>
          <h3 className="flex min-h-6 items-center gap-2 font-medium">
            <GlobeIcon className="size-4 text-muted-foreground" aria-hidden />{' '}
            {tx('priorities', 'priorityOverview.internetQueues')}
          </h3>
          {shaping ? (
            <dl className="grid grid-cols-2 gap-2 text-xs tabular @min-[40rem]/now:grid-cols-1">
              {directions.map((side) => {
                const Icon = side === 'Download' ? ArrowDownIcon : ArrowUpIcon;
                const mode = queueLabel(data.sqm, queues, side);
                const detail = directionText(data.sqm, queues, side);
                const rate = queues.lines[side]?.latest?.rate;
                return (
                  <div
                    key={side}
                    className="flex flex-col gap-1 @min-[40rem]/now:flex-row @min-[40rem]/now:flex-wrap @min-[40rem]/now:items-baseline @min-[40rem]/now:justify-between"
                  >
                    <dt className="flex items-center gap-1.5 text-muted-foreground">
                      <Icon aria-hidden className="size-4" />
                      {sideLabel(side)}
                    </dt>
                    <dd className="text-sm font-medium @min-[40rem]/now:text-xs">{mode}</dd>
                    {detail !== mode ? (
                      <dd className="text-muted-foreground">{detail}</dd>
                    ) : (
                      rate !== undefined && <dd className="text-muted-foreground">{formatBitrate(rate)}</dd>
                    )}
                  </div>
                );
              })}
            </dl>
          ) : (
            <p className="text-xs text-muted-foreground">{tx('priorities', 'priorityOverview.smartQueueIsOffNothingSortsBy')}</p>
          )}
          <Button variant="link" type="button" className="mt-auto" onClick={shaping ? settings : setup}>
            {shaping ? tx('priorities', 'priorityDashboard.queueSettings') : tx('priorities', 'priorityOverview.setUpSmartQueue')}{' '}
            <ChevronRightIcon />
          </Button>
        </section>
        <section>
          <h3 className="flex min-h-6 items-center gap-2 font-medium">
            <WifiIcon className="size-4 text-muted-foreground" aria-hidden /> {tx('priorities', 'priorityOverview.wiFiToDevices')}
          </h3>
          <p className="flex flex-wrap gap-x-2 text-xs text-muted-foreground">
            <span>
              {mapIssue ??
                String(aps.length) +
                  (aps.length === 1
                    ? tx('priorities', 'priorityOverview.network')
                    : tx('priorities', 'priorityOverview.networks'))}
            </span>
            <span aria-hidden>·</span>
            <span>
              {mapIssue !== undefined || aps.length === 0
                ? tx('priorities', 'priorityOverview.defaultMapShown')
                : apMaps > 1
                  ? String(apMaps) + tx('priorities', 'priorityOverview.configuredMaps')
                  : aps[0]?.map === 'unknown'
                    ? tx('priorities', 'priorityOverview.unknownMap')
                    : aps.length === 1
                      ? tx('priorities', 'priorityOverview.configuredAccessPoint')
                      : tx('priorities', 'priorityOverview.sameMap')}
            </span>
          </p>
          {restored !== undefined && restored !== null && (
            <p className="text-xs text-muted-foreground">
              {restored === 'nowhere'
                ? tx('priorities', 'priorityOverview.downloadsDontGetTheirMarkBack')
                : restored === 'retrying'
                  ? tx('priorities', 'priorityOverview.downloadsDontGetTheirMarkBackYet')
                  : tx('priorities', 'priorityOverview.downloadsGetTheirConnectionsMarkBack')}
            </p>
          )}
          <Button type="button" variant="link" className="mt-auto" aria-haspopup="dialog" onClick={networks}>
            {tx('priorities', 'priorityOverview.viewNetworks')} <ChevronRightIcon />
          </Button>
        </section>
      </CardContent>
    </Card>
  );
}

const tabLabel = (name: string, short: string) => (
  <>
    <span className="hidden @min-[27rem]/monitor:inline">{name}</span>
    <span className="@min-[27rem]/monitor:hidden">{short}</span>
  </>
);

export function PriorityOverview(props: OverviewProps): ReactElement {
  const { data, values, readings, aps, iface, pick, priority, select, filter, activity, view, changeView, dashboard, matches } =
    props;
  const [sheet, show] = useState<'lan' | 'wifi' | 'guide'>();
  const { maps, ethernet } = use(MapContext);
  const saved = data.form;
  const shaping = data.sqm.form.enabled;
  const output = priorityMap[priority];
  const network = aps.find((ap) => ap.iface === iface);
  const diffserv = directions.every((side) => queueLabel(data.sqm, readings.queues, side) === 'Diffserv4');
  const hasMatches = isOn(saved);
  const items: TabItem<PriorityView>[] = [
    { id: 'map', label: tabLabel(tx('priorities', 'priorityOverview.priorityMap'), tx('priorities', 'priorityOverview.map')) },
  ];
  if (shaping)
    items.push({
      id: 'activity',
      label: tabLabel(tx('priorities', 'priorityOverview.priorityActivity'), tx('priorities', 'priorityOverview.queues')),
    });
  if (hasMatches)
    items.push({
      id: 'matches',
      label: tabLabel(tx('priorities', 'priorityOverview.matchActivity'), tx('priorities', 'priorityOverview.matches')),
    });
  const current = items.some(({ id }) => id === view) ? view : 'map';
  return (
    <div id="priority-details" className="@container/overview">
      <div className="grid min-w-0 grid-cols-1 items-start gap-4 @min-[55rem]/overview:grid-cols-[minmax(0,1fr)_minmax(17rem,28%)]">
        <Card className="@container/monitor gap-0 pt-4">
          <Tabs<PriorityView>
            label={tx('priorities', 'priorityOverview.priorityDetails')}
            prefix="priority"
            value={current}
            onChange={changeView}
            items={items}
            className="gap-5 px-4 @min-[27rem]/monitor:gap-6 @min-[27rem]/monitor:px-5 [&>button]:pt-1"
          />
          <CardContent className="@container px-3 pt-4 text-sm @min-[27rem]/monitor:px-5">
            <TabPanel prefix="priority" id="map" value={current}>
              <div className="grid min-w-0 grid-cols-1 gap-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <h2 className="font-semibold">{tx('priorities', 'priorityOverview.whatGetsPriority')}</h2>
                    <p className="text-xs text-muted-foreground">
                      {diffserv
                        ? tx('priorities', 'priorityOverview.selectATrafficTypeToCompareQueues')
                        : shaping
                          ? tx('priorities', 'priorityOverview.previewHowTrafficWouldQueueWithPriorities')
                          : tx('priorities', 'priorityOverview.selectATrafficTypeToSeeIts')}
                    </p>
                  </div>
                  <Select
                    value={ethernet ? 'ethernet' : network ? 'ap-' + network.iface : 'compare'}
                    onValueChange={(v) => {
                      pick(v === 'compare' ? '' : v === 'ethernet' ? v : v.slice(3));
                    }}
                  >
                    <SelectTrigger
                      id="priority-network"
                      aria-label={tx('priorities', 'priorityOverview.deliveryToDevice')}
                      className="w-full max-w-full @min-[27rem]:w-auto @min-[27rem]:max-w-[54%]"
                    >
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="compare">
                        {aps.length > 1
                          ? tx('priorities', 'priorityOverview.compareNetworks')
                          : aps.length === 1
                            ? tx('priorities', 'priorityOverview.wiFiNetwork')
                            : tx('priorities', 'priorityOrder.wiFiDefault')}
                      </SelectItem>
                      <SelectItem value="ethernet">{tx('priorities', 'priorityCheck.ethernet')}</SelectItem>
                      {aps.map((ap) => (
                        <SelectItem key={ap.iface} value={'ap-' + ap.iface}>
                          {apName(ap)}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </div>
                <OrderTable priority={priority} select={select} maps={maps} ethernet={ethernet} />
                <Explanation priority={priority} data={data} />
                <div className="flex flex-wrap items-center gap-x-5 [&_button]:h-auto [&_button]:min-h-8 [&_button]:gap-1 [&_button]:px-0 [&_button]:text-xs">
                  {values.custom && (
                    <Button
                      type="button"
                      variant="link"
                      onClick={() => {
                        filter(priority);
                      }}
                    >
                      {tx('priorities', 'priorityOverview.showRulesOf', { name: priorityLabel(priority) })} <ChevronRightIcon />
                    </Button>
                  )}
                  {shaping && (
                    <Button
                      type="button"
                      variant="link"
                      className="text-left whitespace-normal"
                      onClick={() => {
                        activity(output.tin);
                      }}
                    >
                      {directions.every((side) => readings.queues.lines[side]?.mode === 'besteffort') ? (
                        tx('priorities', 'priorityOverview.viewQueueActivity')
                      ) : (
                        <>
                          <T ns="priorities" k="priorityOverview.viewActivity" values={{ value: classNames[output.tin] }} />
                        </>
                      )}{' '}
                      <ChevronRightIcon />
                    </Button>
                  )}
                  <Button
                    type="button"
                    variant="link"
                    aria-haspopup="dialog"
                    className="@min-[34rem]:ml-auto"
                    onClick={() => {
                      show('guide');
                    }}
                  >
                    <CircleHelpIcon aria-hidden /> {tx('priorities', 'priorityOverview.dSCPGuideAndLookup')}
                  </Button>
                </div>
              </div>
            </TabPanel>
            {shaping && (
              <TabPanel prefix="priority" id="activity" value={current}>
                {dashboard}
              </TabPanel>
            )}
            {hasMatches && (
              <TabPanel prefix="priority" id="matches" value={current}>
                {current === 'matches' && matches}
              </TabPanel>
            )}
          </CardContent>
        </Card>
        <RunningNow
          {...props}
          eligible={() => {
            show('lan');
          }}
          networks={() => {
            show('wifi');
          }}
        />
      </div>
      {sheet !== undefined && (
        <PrioritySheet
          close={() => {
            show(undefined);
          }}
        >
          {sheet === 'lan' ? (
            <EligibleNetworks shaping={shaping} />
          ) : sheet === 'guide' ? (
            <PriorityGuide priority={priority} data={data} readings={readings} />
          ) : (
            <Networks
              priority={priority}
              aps={aps}
              pick={(id) => {
                pick(id);
                changeView('map');
                show(undefined);
                focusAfterRender(() => document.getElementById('priority-network'));
              }}
            />
          )}
        </PrioritySheet>
      )}
    </div>
  );
}
