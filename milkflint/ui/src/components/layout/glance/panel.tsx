import { Link } from '@tanstack/react-router';
import {
  ActivityIcon,
  ArrowDownIcon,
  ArrowLeftIcon,
  ArrowUpIcon,
  ChevronRightIcon,
  CircleAlertIcon,
  CircleCheckIcon,
  CircleHelpIcon,
  CircleMinusIcon,
  CircleXIcon,
  GlobeLockIcon,
  RadioIcon,
  TrendingDownIcon,
  CpuIcon,
  GlobeIcon,
  type LucideIcon,
  MemoryStickIcon,
  MonitorSmartphoneIcon,
  NetworkIcon,
  RefreshCwIcon,
  RouterIcon,
  SettingsIcon,
  ShieldCheckIcon,
  ThermometerIcon,
  WifiIcon,
  WifiOffIcon,
  XIcon,
} from 'lucide-react';
import { Fragment, type ReactElement, type ReactNode, useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import { DialogClose } from '@/components/ui/dialog';
import { ms } from '@/features/dashboard/model';
import { useRouterMode } from '@/lib/router-mode';
import { CoreRings } from '@/features/dashboard/core-rings';
import { TrafficPlot } from '@/features/dashboard/traffic-card';
import { type Dashboard, useDashboard } from '@/features/dashboard/use-dashboard';
import { WINDOW_SECONDS } from '@/features/network-quality/live';
import { qualityQueries } from '@/features/network-quality/queries';
import { summarize } from '@/features/network-quality/score';
import { tx, useT } from '@/i18n';
import { formatBitratePair, formatDurationShort, formatNumber, formatPercent } from '@/lib/format';
import { memoryInUse } from '@/lib/api/system';
import { useLive } from '@/lib/query/use-live';
import { pageLink, type Route } from '@/lib/router';
import { cn } from '@/lib/utils';
import { Devices } from './devices';
import { Internet, Lines } from './internet';
import { Mark } from './mark';
import { cpuTemperature, type Health, type Overview, vpnFault, vpnSummary } from './model';
import { GlassSettings } from './glass-settings';
import { Pane } from './pane';
import { isCard, type PaneId, type Panes, useBeside } from './use-panes';
import { Memory, Processor, Responsiveness, Temperatures } from './vitals';
import { Vpns } from './vpn';
import { Wifi } from './wifi';
import './style.css';

const colors = {
  good: 'text-success',
  warning: 'text-warning',
  bad: 'text-destructive',
  unknown: 'text-muted-foreground',
  off: 'text-muted-foreground',
};
const icons = {
  good: CircleCheckIcon,
  warning: CircleAlertIcon,
  bad: CircleXIcon,
  unknown: CircleHelpIcon,
  off: CircleMinusIcon,
};
const blank = '—';

function Reading({
  icon: Icon,
  label,
  value,
  tone,
}: {
  icon: LucideIcon;
  label: string;
  value: string;
  tone: Health | 'off';
}): ReactElement {
  const Status = icons[tone];
  return (
    <>
      <Icon aria-hidden className="size-4.5 shrink-0 text-muted-foreground" />
      <span className="min-w-0 flex-1 text-left font-medium">{label}</span>
      <span
        className={cn(
          'max-w-[50%] text-right text-xs',
          tone === 'bad' || tone === 'warning' ? colors[tone] : 'text-muted-foreground',
        )}
      >
        {value}
      </span>
      <Status aria-hidden className={cn('size-4 shrink-0', colors[tone])} />
      <ChevronRightIcon aria-hidden className="-ml-1 size-3.5 shrink-0 text-muted-foreground" />
    </>
  );
}

/** What it opens. `controls`: where there's room beside it, the pane it has open, or null. */
interface Opens {
  id: PaneId;
  controls: string | null | undefined;
  onToggle: (id: PaneId, at: HTMLElement) => void;
}

/** A row, or a figure, that opens a pane. */
function Row({
  id,
  controls,
  onToggle,
  className = 'mf-glance-row flex w-full items-center gap-2.5 rounded-md text-sm',
  children,
}: Opens & { className?: string; children: ReactNode }): ReactElement {
  return (
    <button
      type="button"
      data-pane={id}
      className={className}
      aria-expanded={controls === undefined ? undefined : controls !== null}
      aria-controls={controls ?? undefined}
      onClick={(e) => {
        onToggle(id, e.currentTarget);
      }}
    >
      {children}
    </button>
  );
}

function Traffic({ d, ap, live }: { d: Dashboard | undefined; ap: boolean; live: boolean }): ReactElement {
  // History is still useful after a disconnect. Its last sample is no longer a live rate.
  const sample = live ? d?.history.at(-1) : undefined;
  const down = ap ? sample?.wifiDown : sample?.wanDown;
  const up = ap ? sample?.wifiUp : sample?.wanUp;
  const rates = formatBitratePair(down ?? 0, up ?? 0);
  const rate = (download: boolean) => {
    const Icon = download ? ArrowDownIcon : ArrowUpIcon;
    const value = download ? down : up;
    return (
      <div className="min-w-0">
        <dt className="flex items-center gap-1 text-xs text-muted-foreground">
          <Icon className={cn('size-4', download ? 'text-chart-2' : 'text-chart-1')} strokeWidth={2.3} />
          {tx('dashboard', download ? 'tile.internet.spark' : 'sqm.upload')}
        </dt>
        <dd className="mf-glance-rate flex flex-wrap items-baseline gap-x-1.5 font-semibold tracking-tight tabular">
          {value === undefined ? (
            blank
          ) : (
            <>
              {download ? rates.down : rates.up}
              <span className="text-xs font-normal tracking-normal text-muted-foreground">{rates.unit}</span>
            </>
          )}
        </dd>
      </div>
    );
  };
  return (
    <div className="mf-glance-traffic">
      <dl className="grid grid-cols-2 gap-3">
        {rate(true)}
        {rate(false)}
      </dl>
      <div className="mf-glance-plot">
        {d && <TrafficPlot compact view={ap ? 'wifi' : 'internet'} d={d} className="h-full" />}
      </div>
      <div className="flex items-baseline justify-between text-xs text-muted-foreground">
        <span>{tx('dashboard', 'model.ago', { spanText: tx('dashboard', 'time.minutes', { minutes: 2 }) })}</span>
        {ap && <span>Wi-Fi</span>}
        <span>{tx('dashboard', 'chart.now')}</span>
      </div>
    </div>
  );
}

/** A figure that opens its details, or else leads to its page. */
function Figure({
  icon: Icon,
  label,
  children,
  to,
}: {
  icon: LucideIcon;
  label: string;
  children: ReactNode;
  to: Opens | { path: Route; navigate: () => void };
}): ReactElement {
  const content = (
    <>
      <span className="flex items-center gap-1 text-xs text-muted-foreground">
        <Icon aria-hidden className="size-3.5 shrink-0" />
        {label}
      </span>
      <span className="mt-0.5 block text-xl font-semibold tracking-tight tabular">{children}</span>
    </>
  );
  return 'id' in to ? (
    <Row {...to} className="mf-glance-figure">
      {content}
    </Row>
  ) : (
    <Link {...pageLink(to.path)} onClick={to.navigate} className="mf-glance-figure">
      {content}
    </Link>
  );
}

interface Props {
  summary: Overview;
  headline: string;
  refresh: () => void;
  navigate: () => void;
  panes: Panes;
  /** The title's line is the glass's settings for now. */
  tuning: boolean;
  tune: (on: boolean) => void;
}

export default function Panel({ summary, headline, refresh, navigate, panes, tuning, tune }: Props): ReactElement {
  const t = useT('shell');
  const beside = useBeside();
  const { open, pin, close } = panes;
  const [height, setHeight] = useState<number>();
  const body = useRef<HTMLDivElement>(null);
  const pane = useRef<HTMLElement>(null);
  const backButton = useRef<HTMLButtonElement>(null);
  const last = useRef<PaneId>(undefined);
  const wasPinned = useRef(false);
  const paneName = useId();
  const { links, vpns } = summary;
  const online = links?.internet.up;
  const ap = useRouterMode() === 'ap';
  const dashboard = useDashboard();
  const d = dashboard.error === undefined ? dashboard.data : undefined;
  const unavailable = dashboard.error !== undefined && summary.health === 'good';
  const health = unavailable ? 'unknown' : summary.health;
  const watchQuality = !ap && online === true;
  const probe = useLive({ ...qualityQueries.live(10_000), enabled: watchQuality });
  const quality = watchQuality && probe.error === undefined && probe.data?.status.enabled === true ? probe.data : undefined;
  const recent =
    quality &&
    summarize(
      quality.samples.filter((s) => s.t > quality.status.now - WINDOW_SECONDS),
      quality.status.gateway_answers,
    );
  const wifi = links?.wifi;
  const net = links?.internet;
  const temp = d && cpuTemperature(d.stats.temperatures);
  const memory = d?.info.memory;
  const used = memory && memoryInUse(memory);
  const deviceCount = d?.history.at(-1)?.devices;
  const uptime = d && formatDurationShort(d.info.uptime);
  const Status = icons[health];
  const title: Record<PaneId, string> = {
    internet: tx('dashboard', ap ? 'glance.mainRouter' : 'glance.internet'),
    wifi: 'Wi-Fi',
    lines: tx('menu', 'page.multi-wan.title'),
    devices: tx('dashboard', 'glance.devices'),
    vpn: 'VPN',
    cpu: 'CPU',
    responsiveness: tx('dashboard', 'glance.responsiveness'),
    memory: tx('dashboard', 'widget.memory.title'),
    temperatures: tx('system-overview', 'temps.title'),
  };
  const shown = open?.id;
  const pinned = open?.pinned === true;
  // Clicked open, the details take the focus. Closed with it in them, the row they came from has it back.
  useEffect(() => {
    if (shown !== undefined) {
      last.current = shown;
      wasPinned.current = pinned;
      if (pinned) (beside ? pane : backButton).current?.focus({ preventScroll: true });
      return;
    }
    const restore = wasPinned.current;
    wasPinned.current = false;
    const row = body.current?.querySelector<HTMLElement>(`[data-pane="${last.current ?? ''}"]`);
    if (restore && row && document.activeElement?.contains(row) === true) row.focus({ preventScroll: true });
  }, [shown, pinned, beside]);
  // a card points at its figure; at the processor's, beside it, there's nothing under it to point at
  useLayoutEffect(() => {
    const card = pane.current;
    if (card === null) return;
    const from = isCard(shown) ? body.current?.querySelector(`.mf-glance-stats [data-pane="${shown}"]`) : undefined;
    card.toggleAttribute('data-tip', Boolean(from));
    if (!from) return;
    const at = from.getBoundingClientRect();
    card.style.setProperty('--tip-at', `${String(at.left + at.width / 2 - card.getBoundingClientRect().left)}px`);
  });
  // a pane lies over the figures: moving on to one of them puts it away
  useEffect(() => {
    const panel = body.current;
    if (panel === null || open === undefined) return;
    const moved = (e: FocusEvent): void => {
      const stays = isCard(open.id) ? '.mf-glance-pane, .mf-glance-vitals' : '.mf-glance-pane, .mf-glance-links';
      if (e.target instanceof Element && !e.target.closest(stays)) close();
    };
    panel.addEventListener('focusin', moved);
    return () => {
      panel.removeEventListener('focusin', moved);
    };
  });
  const toggle = (id: PaneId, at: HTMLElement): void => {
    // the details are as tall as the panel they stand in for, so the way back stays put
    setHeight(at.closest<HTMLElement>('.mf-glance-body')?.offsetHeight);
    if (shown === id && pinned) close();
    else pin(id);
  };
  const opens = (id: PaneId): Opens => ({
    id,
    controls: beside ? (shown === id ? paneName : null) : undefined,
    onToggle: toggle,
  });
  const row = (id: PaneId, icon: LucideIcon, value: string, tone: Health | 'off') => (
    <Row {...opens(id)}>
      <Reading icon={icon} label={title[id]} value={value} tone={tone} />
    </Row>
  );
  const contents: Record<PaneId, () => ReactElement> = {
    internet: () => <Internet d={d} ap={ap} navigate={navigate} />,
    wifi: () => <Wifi d={d} navigate={navigate} />,
    lines: () => <Lines lines={links?.internet.lines ?? []} navigate={navigate} />,
    devices: () => <Devices d={d} navigate={navigate} />,
    vpn: () => <Vpns summary={summary} navigate={navigate} />,
    cpu: () => <Processor d={d} navigate={navigate} />,
    responsiveness: () => (
      <Responsiveness
        live={quality}
        score={recent?.score}
        offline={!ap && online === false}
        checking={watchQuality && probe.loading}
        unavailable={watchQuality && probe.error !== undefined}
        navigate={navigate}
      />
    ),
    memory: () => <Memory d={d} navigate={navigate} />,
    temperatures: () => <Temperatures d={d} navigate={navigate} />,
  };
  const details = shown !== undefined && <Fragment key={shown}>{contents[shown]()}</Fragment>;
  const viewing = !beside && open !== undefined;
  const vpnTone = vpns.some(vpnFault)
    ? 'warning'
    : summary.vpnUnknown
      ? 'unknown'
      : vpns.some((r) => r.state === 'connected' || r.state === 'ready')
        ? 'good'
        : vpns.some((r) => r.state === 'connecting')
          ? 'unknown'
          : 'off';
  return (
    <>
      <header className="mf-glance-head sticky top-0 z-10 flex min-h-12 flex-wrap items-center gap-2.5 border-b px-4">
        {viewing && (
          <button
            ref={backButton}
            onClick={close}
            className="-ml-2 grid size-11 cursor-pointer place-items-center rounded-lg hover:bg-accent"
            type="button"
            aria-label={t('glance.back')}
          >
            <ArrowLeftIcon className="size-5" />
          </button>
        )}
        {tuning ? (
          <GlassSettings />
        ) : (
          <>
            <span className="shrink-0 text-base font-semibold tracking-tight">
              {viewing ? title[open.id] : t('glance.title')}
            </span>
            <span className="min-w-0 flex-1 truncate text-xs text-muted-foreground">
              {d?.board.hostname.toLowerCase() === 'milkflint' ? d.board.model : d?.board.hostname}
            </span>
          </>
        )}
        <button
          type="button"
          onClick={() => {
            tune(!tuning);
          }}
          aria-label={t('glance.settings')}
          aria-expanded={tuning}
          className="mf-glance-settings -mr-2 grid size-11 shrink-0 cursor-pointer place-items-center rounded-full text-muted-foreground hover:bg-accent aria-expanded:text-foreground"
        >
          <SettingsIcon aria-hidden className="size-8 rounded-full bg-muted p-1.5" />
        </button>
        <DialogClose
          className="-mr-2 grid size-11 shrink-0 cursor-pointer place-items-center rounded-full text-muted-foreground hover:bg-accent"
          aria-label={tx('common', 'close')}
        >
          <XIcon className="size-8 rounded-full bg-muted p-1.5" />
        </DialogClose>
      </header>
      {viewing ? (
        <div className="mf-glance-view flex flex-col pt-3" style={{ minHeight: height }}>
          {details}
        </div>
      ) : (
        <div ref={body} className="mf-glance-body" data-settled={height !== undefined || undefined}>
          <div className="mf-glance-hero flex min-w-0 items-center gap-3">
            <Mark className="mf-glance-mark" />
            <div className="min-w-0">
              <p role="status" className="text-xl leading-tight font-semibold tracking-tight text-balance sm:text-2xl">
                {unavailable ? t('glance.unavailable') : headline}
              </p>
              <div className="mt-1 flex items-center gap-1.5 text-xs text-muted-foreground">
                <Status className={cn('size-4 shrink-0', colors[health])} />
                {summary.headline === 'unavailable' || dashboard.error !== undefined ? (
                  <button
                    type="button"
                    onClick={() => {
                      refresh();
                      dashboard.refresh();
                      if (!ap) probe.refresh();
                    }}
                    className="flex cursor-pointer items-center gap-1 underline underline-offset-2"
                  >
                    <RefreshCwIcon className="size-3.5" />
                    {tx('common', 'tryAgain')}
                  </button>
                ) : uptime !== undefined ? (
                  <span>
                    {tx('dashboard', 'system.upFor')} {uptime}
                  </span>
                ) : (
                  t('glance.checking')
                )}
              </div>
            </div>
          </div>
          <Traffic d={d} ap={ap} live={ap || online === true} />
          <div className="mf-glance-links">
            {row(
              'internet',
              ap ? RouterIcon : GlobeIcon,
              online === undefined ? blank : tx('dashboard', online ? 'state.connected' : 'state.offline'),
              online === undefined ? 'unknown' : online ? 'good' : 'bad',
            )}
            {row(
              'wifi',
              wifi?.on === 0 ? WifiOffIcon : WifiIcon,
              !wifi
                ? blank
                : wifi.down > 0
                  ? tx('dashboard', 'glance.bandDown', { count: wifi.down })
                  : wifi.on === 0
                    ? tx('dashboard', 'state.off')
                    : wifi.pending > 0
                      ? t('glance.checking')
                      : d && d.wifiIncomplete !== true
                        ? tx('dashboard', 'guest.devices', { count: d.clients.length })
                        : tx('dashboard', 'state.on'),
              !wifi ? 'unknown' : wifi.down > 0 ? 'warning' : wifi.on === 0 ? 'off' : wifi.pending > 0 ? 'unknown' : 'good',
            )}
            {net &&
              net.total > 0 &&
              row(
                'lines',
                NetworkIcon,
                net.backup
                  ? t('glance.backup')
                  : net.unknown
                    ? tx('dashboard', 'state.unknown')
                    : tx('dashboard', 'portsCard.ofConnected', { linked: String(net.online), length: String(net.total) }),
                net.online === net.total ? 'good' : net.unknown ? 'unknown' : net.online > 0 ? 'warning' : 'bad',
              )}
            {row(
              'devices',
              MonitorSmartphoneIcon,
              deviceCount === undefined ? blank : formatNumber(deviceCount),
              deviceCount === undefined || d?.wifiIncomplete === true || d?.wiredClients === undefined ? 'unknown' : 'good',
            )}
            {!ap && row('vpn', ShieldCheckIcon, vpnSummary(summary), vpnTone)}
          </div>
          {open !== undefined && (
            <Pane ref={pane} id={paneName} title={title[open.id]} card={isCard(open.id)} onClose={close}>
              {details}
            </Pane>
          )}
          <div className="mf-glance-vitals">
            <div className="mf-glance-cpu flex items-center justify-between gap-3" data-pane-of="cpu">
              <Figure icon={CpuIcon} label="CPU" to={opens('cpu')}>
                {d?.cpu === undefined ? blank : formatPercent(d.cpu)}
              </Figure>
              {d && d.cores.length > 0 && <CoreRings cores={d.cores} className="min-w-0 justify-end" />}
              {d && (
                <p className="flex w-full justify-between gap-3 text-xs text-muted-foreground">
                  {tx('dashboard', 'cpu.loadLabel')}
                  <span className="font-medium text-foreground tabular">
                    {d.info.load.map((l) => (l / 65536).toFixed(2)).join(' · ')}
                  </span>
                </p>
              )}
            </div>
            <div className="mf-glance-stats">
              {!ap && (
                <Figure icon={ActivityIcon} label={title.responsiveness} to={opens('responsiveness')}>
                  {recent?.score === undefined ? (
                    blank
                  ) : (
                    <>
                      {formatNumber(recent.score)}
                      <small className="ml-0.5 text-xs font-normal text-muted-foreground">/100</small>
                    </>
                  )}
                </Figure>
              )}
              <Figure icon={MemoryStickIcon} label={title.memory} to={opens('memory')}>
                {memory && memory.total > 0 && used !== undefined ? formatPercent(used / memory.total) : blank}
              </Figure>
              <Figure icon={ThermometerIcon} label={t('glance.cpuTemp')} to={opens('temperatures')}>
                {temp === undefined ? (
                  blank
                ) : (
                  <>
                    {formatNumber(temp)}
                    <small className="ml-0.5 text-sm font-normal text-muted-foreground">
                      {tx('dashboard', 'unit.celsius.symbol')}
                    </small>
                  </>
                )}
              </Figure>
            </div>
          </div>
          {recent !== undefined && recent.probes.internet.asked > 0 && (
            <div className="mf-glance-extra hidden">
              {(
                [
                  [ActivityIcon, tx('network-quality', 'latency.title'), recent.probes.internet.typical],
                  [RadioIcon, tx('dashboard', 'resp.jitter'), recent.jitter],
                  [TrendingDownIcon, tx('network-quality', 'stat.loss.label'), recent.probes.internet.loss],
                  [GlobeLockIcon, tx('dashboard', 'resp.dns'), recent.probes.dns.typical],
                ] as const
              ).map(([icon, label, value]) => (
                <Figure key={label} icon={icon} label={label} to={{ path: 'network-quality', navigate }}>
                  {value === undefined ? blank : icon === TrendingDownIcon ? formatPercent(value) : ms(value)}
                </Figure>
              ))}
            </div>
          )}
        </div>
      )}
    </>
  );
}
