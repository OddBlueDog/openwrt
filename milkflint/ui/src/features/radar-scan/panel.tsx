import { dateTimeFormat, listFormat } from '@/i18n/intl';
import { T, tx, useT } from '@/i18n';
// The radar scan, the second tab of Nearby networks: listen for radar on the
// 5 GHz radar channels for as long as you like, block by block, and see what
// the chip makes of what it hears. The router only listens (a monitor
// interface, which sends nothing), so it breaks no radar rule; but the radio
// can only listen where it's tuned, so the 5 GHz network is off for the whole
// scan. The scan runs on the router (radar-scan, with a watchdog that brings
// 5 GHz back), so a browser on 5 GHz losing the router meanwhile doesn't
// matter: the page catches up.
import { pageLink } from '@/lib/router';
import { Link } from '@tanstack/react-router';
import {
  ChevronRightIcon,
  CircleStopIcon,
  LoaderCircleIcon,
  SatelliteDishIcon,
  TriangleAlertIcon,
  WifiOffIcon,
} from 'lucide-react';
import { type ReactElement, type ReactNode, useMemo, useState } from 'react';
import { CardHeading } from '@/components/card-heading';
import { type Column, DataTable } from '@/components/data-table';
import { Field } from '@/components/field';
import { Note } from '@/components/note';
import { LoadError } from '@/components/page-states';
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';
import { Progress } from '@/components/ui/progress';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { Skeleton } from '@/components/ui/skeleton';
import { Switch } from '@/components/ui/switch';
import { useLive } from '@/lib/query/use-live';
import { cn, errorMessage } from '@/lib/utils';
import { describeChannels } from '../wifi/channels';
import type { ChipReport, ScanBlock } from './api';
import { radarQueries, useStartRadarScan, useStopRadarScan } from './queries';
import {
  blockLabel,
  blocksOf,
  capitalize,
  type ChannelState,
  channelState,
  durations,
  MAX_S,
  MIN_S,
  minutes,
  radarSummary,
  scanPlan,
} from './model';

function time(unixS: number): string {
  return dateTimeFormat({
    day: 'numeric',
    month: 'short',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
  }).format(unixS * 1000);
}

function StateBadge({ state }: { state: ChannelState }): ReactElement {
  const t = useT('radar-scan');
  switch (state.kind) {
    case 'off-limits':
      return <Badge variant="warning">{t('state.offLimits', { minutes: state.minutesLeft })}</Badge>;
    case 'checked':
      return <Badge variant="success">{t('state.clear')}</Badge>;
    case 'unchecked':
      return <Badge variant="secondary">{t('state.unchecked')}</Badge>;
  }
}

type Pulse = ChipReport['pulses'][number] & { key: string };
const pulseCell = 'py-1 text-xs tabular';
/** The chip's pulses in its own order, in its own units. */
const pulseColumns: readonly Column<Pulse>[] = [
  {
    get label(): string {
      return tx('radar-scan', 'report.table.list');
    },
    cell: (p) => p.kind,
    className: pulseCell,
  },
  {
    get label(): string {
      return tx('radar-scan', 'report.table.start');
    },
    cell: (p) => String(p.start),
    className: pulseCell,
  },
  {
    get label(): string {
      return tx('radar-scan', 'report.table.width');
    },
    cell: (p) => String(p.width),
    className: pulseCell,
  },
  {
    get label(): string {
      return tx('radar-scan', 'report.table.power');
    },
    cell: (p) => String(p.power),
    className: pulseCell,
  },
];

/** One of the chip's radar reports: the pattern it matched and the pulses it measured, in its own units. */
function ReportDetails({ report }: { report: ChipReport }): ReactElement {
  const t = useT('radar-scan');
  const [open, setOpen] = useState(false);
  const pattern = listFormat({ type: 'unit', style: 'short' }).format(
    [
      report.long === 1 && t('report.long'),
      report.constant === 1 && t('report.constant'),
      report.staggered === 1 && t('report.staggered'),
    ].filter((p): p is string => typeof p === 'string'),
  );
  const pulses = (report.periodic_pulses ?? 0) + (report.long_pulses ?? 0);
  const powers = report.pulses.map((p) => p.power);
  const widths = report.pulses.map((p) => p.width);
  return (
    <div className="flex flex-col gap-2 text-sm">
      <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
        <span className="font-medium">{t('report.title', { type: String(report.type ?? '?') })}</span>
        {report.time !== undefined && <span className="text-xs text-muted-foreground tabular">{time(report.time)}</span>}
        {report.freq !== undefined && report.width !== undefined && report.center !== undefined && (
          <span className="text-muted-foreground">
            {t('report.on', { channel: String((report.freq - 5000) / 5), width: String(report.width) })}
          </span>
        )}
      </div>
      <dl className="grid gap-x-6 gap-y-1 sm:grid-cols-[auto_1fr]">
        <dt className="text-muted-foreground">{t('report.pulses')}</dt>
        <dd>
          {t('report.counted', {
            n: String(pulses),
            hasPattern: pattern === '' ? 'no' : 'yes',
            pattern,
            hasRaw: (report.hw_pulses ?? 0) > 0 ? 'yes' : 'no',
            raw: String(report.hw_pulses ?? 0),
          })}
        </dd>
        {(report.pri_const ?? 0) > 0 && (
          <>
            <dt className="text-muted-foreground">{t('report.interval')}</dt>
            <dd>{t('report.chipUnits', { value: String(report.pri_const) })}</dd>
          </>
        )}
        {powers.length > 0 && (
          <>
            <dt className="text-muted-foreground">{t('report.power')}</dt>
            <dd>{t('report.powerRange', { min: String(Math.min(...powers)), max: String(Math.max(...powers)) })}</dd>
            <dt className="text-muted-foreground">{t('report.width')}</dt>
            <dd>{t('report.widthRange', { min: String(Math.min(...widths)), max: String(Math.max(...widths)) })}</dd>
          </>
        )}
      </dl>
      {report.pulses.length > 0 && (
        <Button
          variant="link"
          size="sm"
          className="self-start px-0"
          aria-expanded={open}
          onClick={() => {
            setOpen((o) => !o);
          }}
        >
          {open ? t('report.hide') : t('report.show', { n: report.pulses.length })}
        </Button>
      )}
      {open && (
        <DataTable
          label={tx('radar-scan', 'report.pulses')}
          columns={pulseColumns}
          rows={report.pulses.map((p, i) => ({ ...p, key: String(i) }))}
          rowKey={(p) => p.key}
          empty={tx('radar-scan', 'empty.NoPulses')}
          framed={false}
          cards={false}
          className="max-w-md"
        />
      )}
    </div>
  );
}

const statusVariant: Record<ScanBlock['status'], 'secondary' | 'outline' | 'info' | 'success' | 'warning' | 'destructive'> = {
  waiting: 'outline',
  listening: 'info',
  clear: 'success',
  radar: 'warning',
  stopped: 'outline',
  skipped: 'outline',
  failed: 'destructive',
};

function statusLabel(status: ScanBlock['status']): string {
  switch (status) {
    case 'waiting':
      return tx('radar-scan', 'status.waiting');
    case 'listening':
      return tx('radar-scan', 'status.listening');
    case 'clear':
      return tx('radar-scan', 'state.clear');
    case 'radar':
      return tx('radar-scan', 'status.radar');
    case 'stopped':
      return tx('radar-scan', 'status.stopped');
    case 'skipped':
      return tx('radar-scan', 'status.skipped');
    case 'failed':
      return tx('radar-scan', 'status.failed');
  }
}

function BlockRow({ block, seconds }: { block: ScanBlock; seconds: number }): ReactElement {
  const t = useT('radar-scan');
  const elapsed = block.elapsed ?? 0;
  const offLimits = block.off_limits ?? [];
  const text =
    block.status === 'clear'
      ? t('block.clear', { time: minutes(elapsed) })
      : block.heard_after !== undefined
        ? offLimits.length > 0
          ? t('block.radarOffLimits', {
              after: String(block.heard_after),
              channels: describeChannels(offLimits),
              time: minutes(elapsed),
            })
          : t('block.radar', { after: String(block.heard_after), time: minutes(elapsed) })
        : block.status === 'stopped'
          ? t('block.stopped', { time: minutes(elapsed) })
          : block.status === 'skipped'
            ? t('block.skipped')
            : block.status === 'failed'
              ? t('block.failed', { error: block.error ?? t('block.unknownError') })
              : undefined;
  return (
    <li className="flex flex-col gap-2 px-5 py-3.5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="text-sm font-medium">{blockLabel(block)}</span>
        <Badge variant={statusVariant[block.status]}>{statusLabel(block.status)}</Badge>
      </div>
      {block.status === 'listening' && (
        <div className="flex items-center gap-3">
          <Progress
            value={(100 * elapsed) / seconds}
            className="flex-1"
            aria-label={t('block.progressLabel', { block: blockLabel(block) })}
          />
          <span className="text-xs text-muted-foreground tabular">
            {t('block.progress', { elapsed: String(elapsed), seconds: String(seconds) })}
          </span>
        </div>
      )}
      {text !== undefined && <p className="text-sm text-muted-foreground">{text}</p>}
      {(block.reports ?? []).length > 0 && (
        <div className="flex flex-col gap-3 border-l-2 pl-3">
          {(block.reports ?? []).map((r) => (
            <ReportDetails key={r.seq} report={r} />
          ))}
        </div>
      )}
    </li>
  );
}

function LinkOn({ children }: { children: ReactNode }): ReactElement {
  return (
    <Link {...pageLink('wifi')} className="inline-flex items-center gap-0.5 font-medium link underline-offset-4">
      {children}
      <ChevronRightIcon className="size-4" aria-hidden />
    </Link>
  );
}

export function RadarScanPanel(): ReactElement {
  const radioPoll = useLive(radarQueries.radio());
  const radio = radioPoll.data;
  const [fast, setFast] = useState(false);
  const status = useLive(radarQueries.status(fast ? 1000 : 15_000));
  const reports = useLive(radarQueries.reports(radio?.phy));
  const startMutation = useStartRadarScan();
  const stopMutation = useStopRadarScan();
  const options = useMemo(() => blocksOf(radio?.radar), [radio]);
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  const [duration, setDuration] = useState('60');
  const [custom, setCustom] = useState('90');
  const [confirming, setConfirming] = useState(false);
  const busy = startMutation.isPending;
  const startError = startMutation.error === null ? undefined : errorMessage(startMutation.error);

  const s = status.data;
  const active = s?.state === 'starting' || s?.state === 'running';
  // poll quickly while a scan runs (or the router can't be reached, which a scan can cause)
  const wantFast = active || busy || (status.error !== undefined && s !== undefined && s.state !== 'done');
  if (wantFast !== fast) setFast(wantFast);

  const seconds = duration === 'custom' ? Math.round(Number(custom)) : Number(duration);
  const chosen = options.filter((o) => picked.has(o.key));
  const plan = scanPlan(chosen.length, seconds);
  const canStart = radio !== null && radio !== undefined && plan.ok && !active;

  const start = (): void => {
    if (startMutation.isPending || radio === null || radio === undefined) return;
    setConfirming(false);
    startMutation.mutate({
      radio: radio.radio,
      phy: radio.phy,
      blocks: chosen.map((o) => ({ freq: o.freq, width: o.width, center: o.center })),
      seconds,
    });
  };

  const unreachable = status.error !== undefined && s !== undefined && s.state !== 'done';
  const blocks = s !== undefined && s.state !== 'none' ? (s.blocks ?? []) : [];

  const scanCard = blocks.length > 0 && s !== undefined && (
    <Card className="gap-0 pb-0">
      <CardHeading
        title={active ? tx('radar-scan', 'scan.scanning') : tx('radar-scan', 'scan.last')}
        status={tx('radar-scan', 'scan.status', {
          started: s.started === undefined ? 'none' : time(s.started),
          perBlock: s.seconds === undefined ? 'none' : minutes(s.seconds),
          ended: s.ended === undefined ? 'none' : time(s.ended),
          active: active ? 'yes' : 'no',
        })}
        {...(active
          ? {
              action: (
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => {
                    stopMutation.mutate();
                  }}
                >
                  <CircleStopIcon />
                  {tx('radar-scan', 'scan.stop')}
                </Button>
              ),
            }
          : {})}
      />
      {stopMutation.error !== null && (
        <div className="px-5 pt-3">
          <Note tone="destructive" icon={<TriangleAlertIcon />} title={tx('radar-scan', 'panel.theScanDidntStop')}>
            {errorMessage(stopMutation.error)}
          </Note>
        </div>
      )}
      {s.error !== undefined && s.error !== null && (
        <div className="px-5 pt-3">
          <Note tone="warning" icon={<TriangleAlertIcon />}>
            {capitalize(s.error)}.
          </Note>
        </div>
      )}
      <ul className="mt-4 divide-y border-t">
        {blocks.map((b) => (
          <BlockRow key={`${String(b.freq)}-${String(b.width)}`} block={b} seconds={s.seconds ?? 60} />
        ))}
      </ul>
    </Card>
  );

  return (
    <div className="flex flex-col gap-4">
      {radioPoll.error !== undefined && radio === undefined && <LoadError error={radioPoll.error} retry={radioPoll.refresh} />}
      {radio === null && (
        <Alert>
          <WifiOffIcon />
          <AlertTitle>{tx('radar-scan', 'noRadio.title')}</AlertTitle>
          <AlertDescription>
            <p>
              <T ns="radar-scan" k="noRadio.body" values={{ link: (c) => <LinkOn>{c}</LinkOn> }} />
            </p>
          </AlertDescription>
        </Alert>
      )}
      {unreachable && (
        <Alert variant="warning" role="status">
          <WifiOffIcon />
          <AlertTitle>{tx('radar-scan', 'unreachable.title')}</AlertTitle>
          <AlertDescription>{tx('radar-scan', 'unreachable.body')}</AlertDescription>
        </Alert>
      )}

      {/* while it runs, the scan is the answer */}
      {active && scanCard}

      {radio !== null && !active && (
        <Card className="gap-0">
          <CardHeading
            title={tx('radar-scan', 'channels.title')}
            status={radio === undefined ? tx('radar-scan', 'channels.reading') : radarSummary(radio.radar, options)}
          />
          {radio === undefined ? (
            <div className="px-5 pt-4">
              <Skeleton className="h-40 rounded-lg" />
            </div>
          ) : (
            <>
              {options.length > 0 && (
                <ul className="mt-4 divide-y border-y" aria-label={tx('radar-scan', 'channels.blocks')}>
                  {options.map((o) => (
                    <li key={o.key} className="flex items-center gap-3 px-5 py-3">
                      <Switch
                        id={`block-${o.key}`}
                        aria-label={tx('radar-scan', 'channels.listenOn', { block: blockLabel(o) })}
                        checked={picked.has(o.key)}
                        onCheckedChange={(on) => {
                          setPicked((p) => {
                            const next = new Set(p);
                            if (on) next.add(o.key);
                            else next.delete(o.key);
                            return next;
                          });
                        }}
                      />
                      <label
                        htmlFor={`block-${o.key}`}
                        className="flex min-w-0 flex-1 cursor-pointer flex-wrap items-center justify-between gap-x-3 gap-y-1.5 sm:justify-start"
                      >
                        <span className="text-sm font-medium sm:w-56">{blockLabel(o)}</span>
                        <StateBadge state={channelState(radio.radar, o.channels)} />
                      </label>
                    </li>
                  ))}
                </ul>
              )}
              <CardContent className="flex flex-col">
                <div className="divide-y">
                  <Field id="scan-duration" label={tx('radar-scan', 'duration.label')}>
                    <Select value={duration} onValueChange={setDuration}>
                      <SelectTrigger id="scan-duration">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {durations.map((d) => (
                          <SelectItem key={d.value} value={d.value}>
                            {d.label}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </Field>
                  {duration === 'custom' && (
                    <Field
                      id="scan-seconds"
                      label={tx('radar-scan', 'duration.secondsLabel')}
                      hint={tx('radar-scan', 'duration.secondsHint', { min: String(MIN_S), max: String(MAX_S) })}
                    >
                      <Input
                        id="scan-seconds"
                        type="number"
                        inputMode="numeric"
                        min={MIN_S}
                        max={MAX_S}
                        className="w-32"
                        value={custom}
                        onChange={(e) => {
                          setCustom(e.target.value);
                        }}
                      />
                    </Field>
                  )}
                </div>
                <div className="flex flex-col gap-3 border-t pt-4">
                  {plan.ok ? (
                    <Note tone="warning" icon={<WifiOffIcon />} title={plan.text}>
                      {tx('radar-scan', 'plan.note')}
                    </Note>
                  ) : (
                    <p className={cn('text-sm', chosen.length > 0 ? 'text-destructive' : 'text-muted-foreground')}>{plan.text}</p>
                  )}
                  {startError !== undefined && (
                    <Note tone="destructive" icon={<TriangleAlertIcon />} title={tx('radar-scan', 'start.failed')}>
                      {startError}
                    </Note>
                  )}
                  <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
                    <Button
                      disabled={!canStart || busy}
                      onClick={() => {
                        setConfirming(true);
                      }}
                    >
                      {busy ? <LoaderCircleIcon className="motion-safe:animate-spin" /> : <SatelliteDishIcon />}
                      {tx('radar-scan', 'start.button')}
                    </Button>
                    <p className="text-xs text-muted-foreground">{tx('radar-scan', 'start.note')}</p>
                  </div>
                </div>
              </CardContent>
            </>
          )}
        </Card>
      )}

      {!active && scanCard}

      <Card className="gap-0">
        <CardHeading title={tx('radar-scan', 'reports.title')} description={tx('radar-scan', 'reports.description')} />
        <CardContent className="flex flex-col gap-3 pt-4">
          {reports.data === undefined ? (
            <p className="text-sm text-muted-foreground">{tx('radar-scan', 'reports.reading')}</p>
          ) : reports.data === null ? (
            <p className="text-sm text-muted-foreground">{tx('radar-scan', 'reports.unsupported')}</p>
          ) : reports.data.length === 0 ? (
            <p className="text-sm text-muted-foreground">{tx('radar-scan', 'reports.none')}</p>
          ) : (
            <ul className="flex flex-col divide-y">
              {[...reports.data].reverse().map((r) => (
                <li key={r.seq} className="py-3 first:pt-0 last:pb-0">
                  <ReportDetails report={r} />
                </li>
              ))}
            </ul>
          )}
          <p className="text-sm text-muted-foreground">
            <T ns="radar-scan" k="reports.log" values={{ link: (c) => <LinkOn>{c}</LinkOn> }} />
          </p>
        </CardContent>
      </Card>

      <Dialog open={confirming} onOpenChange={setConfirming}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{tx('radar-scan', 'confirm.title', { time: minutes(plan.total) })}</DialogTitle>
            <DialogDescription>
              {tx('radar-scan', 'confirm.description', { blocks: chosen.length, each: minutes(plan.ok ? seconds : 0) })}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter>
            <Button
              variant="ghost"
              onClick={() => {
                setConfirming(false);
              }}
            >
              {tx('common', 'cancel')}
            </Button>
            <Button onClick={start}>{tx('radar-scan', 'start.button')}</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
