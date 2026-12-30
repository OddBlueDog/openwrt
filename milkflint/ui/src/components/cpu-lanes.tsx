import { ArrowDownIcon, ArrowUpIcon, EthernetPortIcon, type LucideIcon, SendIcon, ShuffleIcon, WifiIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import type { NetworkLive, QueueNow } from '@/hooks/use-network-live';
import { tx, useT } from '@/i18n';
import { formatBitrate, formatNumber, formatPercent } from '@/lib/format';
import { perSecond, ringSummary, worker } from '@/lib/network-lanes';
import { cpuText } from '@/lib/network-text';
import { cn } from '@/lib/utils';

// One lane per CPU with what runs on it: the Ethernet's receive rings, its
// send side, the Wi-Fi interrupt and Smart Queue's queues, then a lane for
// what may run on several CPUs (the Wi-Fi threads, queues no ring feeds).

type Tone = 'ring' | 'download' | 'upload' | 'wifi' | 'muted';

const toneClass: Record<Tone, string> = {
  ring: 'border-chart-3/35 bg-chart-3/10 [&_svg]:text-chart-3',
  download: 'border-chart-2/35 bg-chart-2/10 [&_svg]:text-chart-2',
  upload: 'border-chart-1/35 bg-chart-1/10 [&_svg]:text-chart-1',
  wifi: 'border-chart-4/35 bg-chart-4/10 [&_svg]:text-chart-4',
  muted: 'border-border bg-muted/40 [&_svg]:text-muted-foreground',
};

interface Chip {
  key: string;
  icon: LucideIcon;
  tone: Tone;
  title: string;
  detail: string;
  /** nothing flows through it right now */
  idle?: boolean;
  hint?: string;
}

function queueTitle(q: QueueNow): string {
  const number = String(q.number);
  if (q.download)
    return q.number === 0
      ? tx('components', 'cpuLanes.queue.download')
      : tx('components', 'cpuLanes.queue.downloadN', { number });
  return q.number === 0 ? tx('components', 'cpuLanes.queue.upload') : tx('components', 'cpuLanes.queue.uploadN', { number });
}

function queueChip(q: QueueNow): Chip {
  return {
    key: q.key,
    icon: q.download ? ArrowDownIcon : ArrowUpIcon,
    tone: q.download ? 'download' : 'upload',
    title: queueTitle(q),
    detail: `${q.bits === undefined ? '—' : formatBitrate(q.bits)} · ${q.avgDelayUs === undefined ? '—' : tx('components', 'cpuLanes.ms', { value: formatNumber(q.avgDelayUs / 1000, 1) })}`,
    idle: q.bits !== undefined && q.bits < 8_000,
    hint: tx('components', 'cpuLanes.queue.hint', { dev: q.dev }),
  };
}

/** Queues of one direction no ring feeds: one chip for them all. */
function sharedQueues(queues: QueueNow[], download: boolean): Chip | undefined {
  const qs = queues.filter((q) => q.download === download);
  const only = qs[0];
  if (only === undefined) return undefined;
  if (qs.length === 1) return queueChip(only);
  const busy = qs.filter((q) => q.bits !== undefined && q.bits >= 8_000);
  const bits = qs.some((q) => q.bits !== undefined) ? qs.reduce((n, q) => n + (q.bits ?? 0), 0) : undefined;
  return {
    key: tx('components', 'cpu.shared', { device: only.dev }),
    icon: download ? ArrowDownIcon : ArrowUpIcon,
    tone: download ? 'download' : 'upload',
    title: tx('components', download ? 'cpuLanes.shared.download' : 'cpuLanes.shared.upload', {
      busy: busy.length,
      total: qs.length,
    }),
    detail: bits === undefined ? '—' : formatBitrate(bits),
    idle: busy.length === 0 && bits !== undefined,
    hint: tx('components', 'cpuLanes.shared.hint', { dev: only.dev }),
  };
}

function lanes(live: NetworkLive): { perCpu: Chip[][]; shared: Chip[]; sharedCpus: number[] } {
  const perCpu: Chip[][] = live.cpus.map(() => []);
  const at = (cpu: number | undefined): Chip[] | undefined => (cpu === undefined ? undefined : perCpu[cpu]);
  const shared: Chip[] = [];

  for (const r of live.rings) {
    const chip: Chip = {
      key: tx('components', 'cpu.ring', { ring: r.ring }),
      icon: EthernetPortIcon,
      tone: 'ring',
      title: tx('components', 'cpuLanes.ring.title', { ring: String(r.ring) }),
      ...ringSummary(r),
      hint: tx('components', 'cpuLanes.ring.hint'),
    };
    (at(r.cpu) ?? shared).push(chip);
  }
  if (live.send !== undefined) {
    (at(live.send.cpu) ?? shared).push({
      key: 'send',
      icon: SendIcon,
      tone: 'muted',
      title: tx('components', 'cpuLanes.send.title'),
      detail: `${perSecond(live.send.irqRate)} · ${worker(live.send)}`,
      hint: tx('components', 'cpuLanes.send.hint'),
    });
  }
  for (const w of live.wifi.irqs) {
    (at(w.cpu) ?? shared).push({
      key: `wifi irq ${w.name}`,
      icon: WifiIcon,
      tone: 'wifi',
      title: tx('components', 'cpuLanes.wifiIrq.title'),
      detail: perSecond(w.irqRate),
      hint: tx('components', 'cpuLanes.wifiIrq.hint', { name: w.name }),
    });
  }
  for (const q of live.queues.filter((x) => x.cpu !== undefined)) at(q.cpu)?.push(queueChip(q));

  if (live.wifi.threads > 0) {
    shared.push({
      key: 'wifi threads',
      icon: WifiIcon,
      tone: 'wifi',
      title: tx('components', 'cpuLanes.wifiThreads.title', { count: String(live.wifi.threads) }),
      detail:
        live.wifi.load === undefined
          ? tx('components', 'cpuLanes.noLoad')
          : tx('components', 'cpuLanes.cpusLoad', { value: formatNumber(live.wifi.load, 2) }),
      hint: tx('components', 'cpuLanes.wifiThreads.hint', { cpus: cpuText(live.wifi.cpus) }),
    });
  }
  const unpinned = live.queues.filter((q) => q.cpu === undefined);
  for (const download of [true, false]) {
    const chip = sharedQueues(unpinned, download);
    if (chip !== undefined) shared.push(chip);
  }
  if (live.rps.length > 0) {
    shared.push({
      key: 'rps',
      icon: ShuffleIcon,
      tone: 'muted',
      title: tx('components', 'cpuLanes.rps.title'),
      detail: tx('components', 'cpuLanes.rps.detail', { cpus: cpuText(live.rps) }),
      hint: tx('components', 'cpuLanes.rps.hint'),
    });
  }
  const sharedCpus = [...new Set([...live.wifi.cpus, ...live.rps])].sort((a, b) => a - b);
  return { perCpu, shared, sharedCpus };
}

function ChipView({ chip }: { chip: Chip }): ReactElement {
  const Icon = chip.icon;
  return (
    <div
      title={chip.hint}
      className={cn(
        'flex min-w-0 items-center gap-2 rounded-md border px-2 py-1 text-xs',
        toneClass[chip.tone],
        chip.idle === true && 'opacity-55',
      )}
    >
      <Icon className="size-3.5 shrink-0" />
      <span className="font-medium whitespace-nowrap">{chip.title}</span>
      <span className="truncate text-muted-foreground tabular">{chip.detail}</span>
    </div>
  );
}

function LoadBar({ busy, network }: { busy: number | undefined; network: number | undefined }): ReactElement {
  return (
    <div className="flex h-2 overflow-hidden rounded-full bg-muted">
      <div className="h-full bg-chart-2 transition-all duration-500" style={{ width: `${String((network ?? 0) * 100)}%` }} />
      <div
        className="h-full bg-chart-1/70 transition-all duration-500"
        style={{ width: `${String(((busy ?? 0) - (network ?? 0)) * 100)}%` }}
      />
    </div>
  );
}

/** The RSS table as a bar: each ring's share of the flows. */
export function RssTable({ live }: { live: NetworkLive }): ReactElement | null {
  const t = useT('components');
  if (live.rss === undefined) return null;
  const total = live.rss.table.reduce((n, x) => n + x, 0);
  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex justify-between gap-2 text-xs text-muted-foreground">
        <span>{t('cpuLanes.rss.title')}</span>
        <span className="tabular">
          {t('cpuLanes.rss.entries', { count: total })}
          {live.rss.hash === undefined ? '' : ` · ${live.rss.hash}`}
        </span>
      </div>
      <div className="flex h-6 gap-0.5 overflow-hidden rounded-md">
        {live.rss.table.map((n, ring) =>
          n === 0 ? null : (
            <div
              key={ring}
              className={cn(
                'flex min-w-0 items-center justify-center text-xs font-medium tabular',
                ring === 0 ? 'bg-muted text-muted-foreground' : 'bg-chart-3/20 text-chart-3',
              )}
              style={{ flexGrow: n }}
              title={t('cpuLanes.rss.cellTitle', { ring: String(ring), n: String(n), total })}
            >
              <span className="truncate px-1">
                {t('cpuLanes.rss.cell', { ring: String(ring), share: formatPercent(n / total) })}
              </span>
            </div>
          ),
        )}
      </div>
    </div>
  );
}

/** One lane per CPU, then the shared lane, then a legend. */
export function CpuLanes({ live }: { live: NetworkLive }): ReactElement {
  const t = useT('components');
  const { perCpu, shared, sharedCpus } = lanes(live);
  return (
    // a lane per CPU as hairline-divided rows: no boxes inside the card that holds them
    <div className="flex flex-col divide-y">
      {live.cpus.map((c, i) => (
        <div key={c.cpu} className="grid gap-2 py-2.5 first:pt-0 sm:grid-cols-[7.5rem_1fr] sm:items-center">
          <div className="flex flex-col gap-1">
            <div className="flex items-baseline justify-between gap-2 text-sm">
              <span className="font-medium">{t('cpuLanes.cpu', { cpu: String(c.cpu) })}</span>
              <span className="text-xs text-muted-foreground tabular">{c.busy === undefined ? '—' : formatPercent(c.busy)}</span>
            </div>
            <LoadBar busy={c.busy} network={c.network} />
          </div>
          <div className="flex min-w-0 flex-wrap gap-1.5">
            {(perCpu[i] ?? []).length === 0 ? (
              <span className="text-xs text-muted-foreground">{t('cpuLanes.nothingPinned')}</span>
            ) : (
              (perCpu[i] ?? []).map((chip) => <ChipView key={chip.key} chip={chip} />)
            )}
          </div>
        </div>
      ))}
      {shared.length > 0 && (
        <div className="grid gap-2 py-2.5 sm:grid-cols-[7.5rem_1fr] sm:items-center">
          <div className="flex flex-col text-sm">
            <span className="font-medium">{t('cpuLanes.shared.title')}</span>
            <span className="text-xs text-muted-foreground">
              {sharedCpus.length > 0 ? cpuText(sharedCpus) : t('cpuLanes.shared.anyCpu')}
            </span>
          </div>
          <div className="flex min-w-0 flex-wrap gap-1.5">
            {shared.map((chip) => (
              <ChipView key={chip.key} chip={chip} />
            ))}
          </div>
        </div>
      )}
      <div className="flex flex-wrap gap-x-4 gap-y-1 pt-2.5 text-xs text-muted-foreground">
        <span className="flex items-center gap-1.5">
          <span className="size-2 rounded-full bg-chart-2" /> {t('cpuLanes.legend.network')}
        </span>
        <span className="flex items-center gap-1.5">
          <span className="size-2 rounded-full bg-chart-1/70" /> {t('cpuLanes.legend.other')}
        </span>
      </div>
    </div>
  );
}
