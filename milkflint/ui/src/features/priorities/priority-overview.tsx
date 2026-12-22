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
import { formatBitrate } from '@/lib/format';
import { pageLink } from '@/lib/router';
import { focusAfterRender } from '@/lib/focus';
import { useOpenWifiMap } from '../priority-entry';
import { qosMapChoice } from '../wifi/qos-map';
import type { PriorityAp } from './api';
import { isOn, type PriorityData, type PriorityForm } from './model';
import { classNames, directions, type ClassIndex } from '../sqm/priority-classes';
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
const title = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);
const wifiBand = (band: string) => ({ '2g': '2.4 GHz', '5g': '5 GHz', '6g': '6 GHz' })[band] ?? band;
const apName = (ap: PriorityAp) =>
  [ap.ssid === '' ? 'Unnamed' : ap.ssid, wifiBand(ap.band), ap.iface].filter(Boolean).join(' · ');

function lookup(dscp: number, map: string): string {
  const up = userPriority(dscp, map);
  return up === undefined ? 'Unknown' : (categories[up] ?? 'Unknown') + ' · UP ' + String(up);
}

export function MarkLookup({ apply }: { apply?: (mark: number) => void }): ReactElement {
  const id = useId();
  const [text, edit] = useState('');
  const { maps, ethernet } = use(MapContext);
  const number = parseMark(text);
  const fields = (
    <div className="grid justify-items-start gap-2">
      <label htmlFor={id} className="grid gap-1">
        DSCP name or number
        <Input
          id={id}
          placeholder="EF or 0–63"
          value={text}
          onChange={(e) => {
            edit(e.target.value);
          }}
        />
      </label>
      {number === undefined ? (
        text !== '' && <p role="status">Enter a DSCP name or a number from 0 to 63.</p>
      ) : (
        <>
          <p role="status">
            {markingLabel(number)} if unchanged · Diffserv4 · {classNames[diffserv4(number)]} ·{' '}
            {ethernet
              ? 'Ethernet has no Wi-Fi category'
              : ((maps?.length ?? 0) > 0 ? 'Wi-Fi · ' : 'Wi-Fi default · ') +
                [...new Set((maps && maps.length > 0 ? maps : ['']).map((map) => lookup(number, map)))].join(' / ')}
          </p>
          {(number === 48 || number === 56) && (
            <p>Automatic priorities reset remaining CS6 and CS7 marks to Normal on the main LAN.</p>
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
              Use as incoming filter
            </Button>
          )}
        </>
      )}
    </div>
  );
  return apply ? (
    <details className="text-xs">
      <summary className="cursor-pointer py-2 font-medium hover:text-primary">Look up a mark</summary>
      {fields}
    </details>
  ) : (
    fields
  );
}

function EligibleNetworks({ shaping }: { shaping: boolean }): ReactElement {
  return (
    <div className="grid gap-4">
      <SheetTitle>Eligible networks</SheetTitle>
      <SheetDescription>
        Rules apply to outgoing internet traffic from devices on your LAN, guest networks and routed VLANs.
      </SheetDescription>
      <section className="grid gap-2">
        <h3 className="font-semibold">Which devices qualify?</h3>
        <p>
          The router needs a main LAN. It checks active local networks with static addresses. Devices must use an address in their
          network’s range.
        </p>
        <p>Local transfers, traffic from the router and masquerading zones are excluded.</p>
      </section>
      <section className="grid gap-2 border-t pt-4">
        <h3 className="font-semibold">Main LAN</h3>
        <p>Networks on the same interface follow these rules in order.</p>
        <ol className="grid list-decimal gap-2 pl-5">
          <li>
            <strong>Explicit rules.</strong> The first match wins. Unmarked means DSCP 0 on arrival.
          </li>
          <li>
            <strong>Device trust.</strong> Ignored marks become Normal. Automatic priorities reset remaining CS6 and CS7 to Normal
            and stop. Other marks stay.
          </li>
          <li>
            <strong>Gaming presets.</strong> These check unmarked packets even with Automatic off.
          </li>
          <li>
            <strong>Automatic priorities.</strong> Teams audio requests Voice. Teams video and Zoom request Video. Transfer
            detection runs last. The router checks addresses, ports and counters without reading packet contents.
          </li>
        </ol>
      </section>
      <section className="grid gap-2 border-t pt-4">
        <h3 className="font-semibold">Separate guests and VLANs</h3>
        <p>
          Explicit rules run first. Automatic priorities then keep only CS0, LE and CS1. With Automatic off, marks stay as they
          are.
        </p>
      </section>
      <p className="border-t pt-4">
        {shaping ? (
          <>
            While Smart Queue is on, a device that a routing policy sends another way is skipped, even for sites it reaches
            directly. Check{' '}
            <Link className="link" {...pageLink('vpn-client')}>
              Send through a VPN
            </Link>{' '}
            and{' '}
            <Link className="link" {...pageLink('tailscale')}>
              Tailscale
            </Link>
            .
          </>
        ) : (
          'Devices that go through a VPN, or through a second internet connection, are included. A VPN hides the mark of the traffic inside it from the internet.'
        )}{' '}
        The{' '}
        <Link className="link" {...pageLink('firewall')}>
          Firewall
        </Link>{' '}
        can still block or re-mark a match. Speed limits still apply.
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
      <SheetTitle>Wi-Fi to devices</SheetTitle>
      <SheetDescription>
        Enabled access points in your settings. Choosing one previews its map. Your rules still cover all eligible networks.
      </SheetDescription>
      {aps.length === 0 && <p>No enabled access points confirmed. The comparison uses the image default.</p>}
      {[...groups].map(([map, group]) => (
        <section key={map} className="grid gap-3 border-t pt-3">
          <h3 className="font-semibold">
            {map === 'unknown'
              ? 'Radio unavailable'
              : { edge: 'MilkFlint default', openwrt: 'OpenWrt', custom: 'Custom map' }[qosMapChoice(map)]}{' '}
            · {title(priority)} → {lookup(priorityMap[priority].dscp, map)}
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
                  aria-label={'Preview ' + apName(ap)}
                  onClick={() => {
                    pick(ap.iface);
                  }}
                >
                  Preview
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
                    Wi-Fi driver <ChevronRightIcon />
                  </Button>
                ) : (
                  <span className="text-xs">Manage in LuCI · Wireless</span>
                )}
              </div>
            </div>
          ))}
          {map !== '' && map !== 'unknown' && (
            <details>
              <summary className="cursor-pointer">QoS map</summary>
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
        Compare networks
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
        ['Restore replies in settings', data.sqm.form.restoreDscp],
        ['Kernel learning', lan.status?.dscp_learn],
        ['Kernel restoration', lan.status?.dscp_restore],
        ['Running wash', runningWash(queues.lines.Download?.source)],
      ] as const)
    : ([['Restored on the way to your devices', byWorker ? restored === 'router' : undefined]] as const);
  return (
    <div className="grid gap-5">
      <header className="grid gap-1">
        <SheetTitle>How priorities work</SheetTitle>
        <SheetDescription>
          DSCP is a priority label on a packet. More bars mean higher priority when the line is busy. No bandwidth is reserved.
        </SheetDescription>
      </header>
      <section className="grid gap-2">
        <h3 className="font-semibold">Look up a mark</h3>
        <MarkLookup />
      </section>
      <section className="grid gap-2 border-t pt-4">
        <h3 className="font-semibold">{title(priority)} on the internet</h3>
        <p>
          Matching packets request {output.code} ({output.dscp}).{' '}
          {shaping
            ? 'CAKE calls this class ' +
              output.cake +
              '. A firewall rule, packet priority or CAKE mark mask can change the result.'
            : 'Smart Queue is off, so your router sends them in the order they come. Your provider may use the mark or ignore it.'}
        </p>
        {shaping && (
          <p>Traffic over a class’s priority limit gives way to other classes. Keep heavy transfers out of Voice and Gaming.</p>
        )}
      </section>
      <section className="grid gap-2 border-t pt-4">
        <h3 className="font-semibold">Replies to your device</h3>
        <p>
          {byQueue
            ? 'CAKE can restore the outgoing mark before choosing a download class. These readings can’t confirm a specific reply.'
            : restored === 'nowhere'
              ? 'This router’s kernel can’t put the outgoing mark back on replies without Smart Queue. They keep the mark they arrive with.'
              : restored === 'retrying'
                ? 'The router couldn’t set up putting the outgoing mark back on replies, and is trying again. Until then they keep the mark they arrive with.'
                : 'The router notes the mark each connection sends with and puts it back on the replies, for Wi-Fi to use. They reach your router in the order your provider sends them.'}
        </p>
        <dl className="divide-y">
          {flags.map(([label, value]) => (
            <div key={label} className="flex items-baseline justify-between gap-3 py-2">
              <dt className="text-muted-foreground">{label}</dt>
              <dd className="font-medium">{value === true ? 'On' : value === false ? 'Off' : 'Unknown'}</dd>
            </div>
          ))}
        </dl>
        <p>
          {ethernet
            ? 'Ethernet has no Wi-Fi category. Local transfers bypass the internet queues.'
            : 'If ' +
              output.code +
              ' reaches the access point unchanged, expect ' +
              [...new Set((maps && maps.length > 0 ? maps : ['']).map((map) => lookup(output.dscp, map)))].join(' / ') +
              '. Airtime and the device’s own transmissions can differ.'}
        </p>
      </section>
      <p className="text-xs text-muted-foreground">
        Previewing a network leaves your settings unchanged. Rules, alerts and transfer detection use router processing time when
        enabled.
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
  const others = priorities.filter((key) => key !== priority && wifiQueues(key, maps).join() === categories.join()).map(title);
  const share = classShare[tin];
  const speeds =
    share && shaping
      ? (['downloadMbit', 'uploadMbit'] as const).flatMap((key) => {
          const mbit = Number(line[key]);
          return Number.isFinite(mbit) && mbit > 0
            ? [formatBitrate(mbit * 1e6 * share.fraction) + (key === 'downloadMbit' ? ' down' : ' up')]
            : [];
        })
      : [];
  return (
    <div role="status" className="grid gap-1">
      <p className="font-medium">
        {shaping &&
          title(priority) +
            (peer !== undefined ? ' shares the top internet class with ' + title(peer) : ' has its own internet class') +
            '. '}
        {ethernet
          ? 'Ethernet has no Wi-Fi category.'
          : categories.length > 1
            ? 'Wi-Fi priority varies by network.'
            : categories[0] === 'Custom map'
              ? 'Wi-Fi priority is unknown.'
              : others.length > 0
                ? 'On Wi-Fi' + (shaping ? ' it' : ', ' + title(priority)) + ' shares a queue with ' + others.join(' and ') + '.'
                : 'Wi-Fi uses ' + String(categories[0]) + '.'}
      </p>
      <p className="text-xs text-muted-foreground tabular">
        {!shaping
          ? 'Your internet connection has no classes while Smart Queue is off. The bars show where Smart Queue would put this traffic.'
          : tin === 0
            ? 'Background waits behind everything else but keeps a small share of a busy line.'
            : !share
              ? 'Normal uses whatever the classes above it leave free.'
              : classNames[tin] +
                ' keeps priority up to ' +
                String(share.fraction * 100) +
                '% of the line' +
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
  const state = lan.changed ? 'Changed' : lan.status?.classifier_state;
  const count = saved.custom ? saved.rules.filter((r) => r.enabled).length : saved.rules.length;
  const apMaps = new Set(aps.map((ap) => ap.map)).size;
  const status = !active ? 'Paused' : state !== undefined ? title(state) : lan.state === 'Ready' ? 'Status unknown' : lan.state;
  return (
    <Card aria-labelledby="priority-now" className="@container/now gap-0 py-0">
      <CardTitle id="priority-now" className="border-b px-5 pt-4 pb-3">
        Running now
      </CardTitle>
      <CardContent className="grid grid-cols-1 divide-y px-4 text-sm @min-[40rem]/now:grid-cols-3 @min-[40rem]/now:divide-x @min-[40rem]/now:divide-y-0 @min-[40rem]/now:px-0 [&_button]:h-auto [&_button]:min-h-8 [&_button]:justify-start [&_button]:gap-0.5 [&_button]:px-0 [&_button]:text-xs [&>section]:flex [&>section]:min-w-0 [&>section]:flex-col [&>section]:gap-2 [&>section]:py-3 @min-[40rem]/now:[&>section]:px-4 @min-[55rem]/overview:[&>section]:py-4">
        <section>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h3 className="flex items-center gap-2 font-medium">
              <NetworkIcon className="size-4 text-muted-foreground" aria-hidden /> LAN rules
            </h3>
            <Badge variant={status === 'Active' ? 'success' : lan.changed || state === 'uncertain' ? 'warning' : 'secondary'}>
              {status}
            </Badge>
          </div>
          <p className="text-xs text-muted-foreground">
            {saved.automatic && 'Automatic on · '}
            {count} {count === 1 ? 'rule' : 'rules'} {saved.custom ? 'enabled' : 'saved'}
            {!saved.custom && saved.rules.length > 0 && ' · Custom rules paused'}
          </p>
          <div className="mt-auto flex flex-wrap gap-x-4">
            <Button type="button" variant="link" aria-haspopup="dialog" onClick={eligible}>
              Eligible networks <ChevronRightIcon />
            </Button>
            {(values.automatic || values.custom) && (
              <Button type="button" variant="link" aria-haspopup="dialog" onClick={trust}>
                Device trust and alerts <ChevronRightIcon />
              </Button>
            )}
          </div>
        </section>
        <section aria-label="Internet queues">
          <h3 className="flex min-h-6 items-center gap-2 font-medium">
            <GlobeIcon className="size-4 text-muted-foreground" aria-hidden /> Internet queues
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
                      {side}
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
            <p className="text-xs text-muted-foreground">Smart Queue is off. Nothing sorts by mark here.</p>
          )}
          <Button variant="link" type="button" className="mt-auto" onClick={shaping ? settings : setup}>
            {shaping ? 'Queue settings' : 'Set up Smart Queue'} <ChevronRightIcon />
          </Button>
        </section>
        <section>
          <h3 className="flex min-h-6 items-center gap-2 font-medium">
            <WifiIcon className="size-4 text-muted-foreground" aria-hidden /> Wi-Fi to devices
          </h3>
          <p className="flex flex-wrap gap-x-2 text-xs text-muted-foreground">
            <span>{mapIssue ?? String(aps.length) + (aps.length === 1 ? ' network' : ' networks')}</span>
            <span aria-hidden>·</span>
            <span>
              {mapIssue !== undefined || aps.length === 0
                ? 'Default map shown'
                : apMaps > 1
                  ? String(apMaps) + ' configured maps'
                  : aps[0]?.map === 'unknown'
                    ? 'Unknown map'
                    : aps.length === 1
                      ? 'Configured access point'
                      : 'Same map'}
            </span>
          </p>
          {restored !== undefined && restored !== null && (
            <p className="text-xs text-muted-foreground">
              {restored === 'nowhere'
                ? 'Downloads don’t get their mark back.'
                : restored === 'retrying'
                  ? 'Downloads don’t get their mark back yet.'
                  : 'Downloads get their connection’s mark back.'}
            </p>
          )}
          <Button type="button" variant="link" className="mt-auto" aria-haspopup="dialog" onClick={networks}>
            View networks <ChevronRightIcon />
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
  const items: TabItem<PriorityView>[] = [{ id: 'map', label: tabLabel('Priority map', 'Map') }];
  if (shaping) items.push({ id: 'activity', label: tabLabel('Priority activity', 'Queues') });
  if (hasMatches) items.push({ id: 'matches', label: tabLabel('Match activity', 'Matches') });
  const current = items.some(({ id }) => id === view) ? view : 'map';
  return (
    <div id="priority-details" className="@container/overview">
      <div className="grid min-w-0 grid-cols-1 items-start gap-4 @min-[55rem]/overview:grid-cols-[minmax(0,1fr)_minmax(17rem,28%)]">
        <Card className="@container/monitor gap-0 pt-4">
          <Tabs<PriorityView>
            label="Priority details"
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
                    <h2 className="font-semibold">What gets priority</h2>
                    <p className="text-xs text-muted-foreground">
                      {diffserv
                        ? 'Select a traffic type to compare queues.'
                        : shaping
                          ? 'Preview how traffic would queue with priorities on.'
                          : 'Select a traffic type to see its mark and Wi-Fi queue.'}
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
                      aria-label="Delivery to device"
                      className="w-full max-w-full @min-[27rem]:w-auto @min-[27rem]:max-w-[54%]"
                    >
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="compare">
                        {aps.length > 1 ? 'Compare networks' : aps.length === 1 ? 'Wi-Fi network' : 'Wi-Fi default'}
                      </SelectItem>
                      <SelectItem value="ethernet">Ethernet</SelectItem>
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
                      Show {title(priority)} rules <ChevronRightIcon />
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
                        'View queue activity'
                      ) : (
                        <>View {classNames[output.tin]} activity</>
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
                    <CircleHelpIcon aria-hidden /> DSCP guide and lookup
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
