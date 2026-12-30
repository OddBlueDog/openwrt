import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
// How Smart Queue runs, below its settings: each direction's CAKE queues
// (one, or multi-queue CAKE's one per network-card queue, each with its
// rate, CPU and delay), each priority tin's delay, and what every CPU does
// for the network (the lanes Performance Tuning shows too). Every 2 s.
import { ChevronDownIcon, TriangleAlertIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { CpuLanes } from '@/components/cpu-lanes';
import { Note } from '@/components/note';
import { Button } from '@/components/ui/button';
import { Card, CardContent } from '@/components/ui/card';
import { queueKey } from '@/hooks/use-network-live';
import { formatBitrate, formatBytes, formatNumber } from '@/lib/format';
import { pathSentence } from '@/lib/network-text';
import { cn } from '@/lib/utils';
import { delayMs } from './cake';
import type { LiveDirection, SqmLive } from './live';
import { classNames } from './priority-classes';
import { classDelays, queueNumber } from './surface';

const tinNames = (): Record<string, string[]> => ({
  besteffort: [tx('sqm', 'queues.tin.all')],
  diffserv3: [tx('sqm', 'priorityClasses.background'), tx('sqm', 'priorityClasses.normal'), tx('sqm', 'queues.tin.voice')],
  diffserv4: [classNames[0], classNames[1], classNames[2], classNames[3]],
  diffserv8: [
    tx('sqm', 'queues.tin0'),
    tx('sqm', 'queues.tin1'),
    tx('sqm', 'queues.tin2'),
    tx('sqm', 'queues.tin3'),
    tx('sqm', 'queues.tin4'),
    tx('sqm', 'queues.tin5'),
    tx('sqm', 'queues.tin6'),
    tx('sqm', 'queues.tin7'),
  ],
});

function DirectionQueues({ d }: { d: LiveDirection }): ReactElement {
  const multi = d.root.kind === 'cake_mq';
  const known = d.rates.length > 0 && d.rates.every((r) => r !== undefined);
  const inUse = d.rates.filter((r) => r !== undefined && r > 0).length;
  const fill = d.download ? 'bg-chart-2' : 'bg-chart-1';
  const share = (rate: number | undefined): number =>
    rate === undefined || d.rate === undefined || d.rate <= 0 ? 0 : (rate / d.rate) * 100;
  const tins = classDelays(d.queues);
  const names = tinNames()[d.history.mode ?? ''] ?? [];
  const stats = d.summary;
  return (
    <section
      id={d.download ? 'queues-Download' : 'queues-Upload'}
      tabIndex={-1}
      className="flex min-w-0 flex-col gap-3"
      aria-label={d.download ? tx('sqm', 'queues.downloadLabel') : tx('sqm', 'queues.uploadLabel')}
    >
      <div className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1 text-sm">
        <h3 className="font-medium">
          {d.download ? tx('sqm', 'direction.download') : tx('sqm', 'direction.upload')}{' '}
          <span className="font-mono text-xs text-muted-foreground">{d.dev}</span>
        </h3>
        <span className="text-xs text-muted-foreground tabular">
          {multi
            ? tx('sqm', 'queues.queuesCakeMqCarryingTraffic', {
                length: String(d.queues.length),
                value: known ? String(inUse) : '—',
              })
            : tx('sqm', 'queues.single')}{' '}
          · {d.rate === undefined ? '—' : formatBitrate(d.rate)}
        </span>
      </div>
      {multi ? (
        <div className="flex max-h-80 flex-col gap-1.5 overflow-y-auto">
          {d.queues.map((q, i) => {
            const rate = d.rates[i];
            const cpu = d.cpus[i];
            const child = d.history.children[i];
            return (
              <div
                key={queueKey(q)}
                id={'queues-' + (d.download ? 'Download' : 'Upload') + '-' + String(queueNumber(q))}
                tabIndex={-1}
                className="grid grid-cols-[5.5rem_minmax(0,1fr)_5.5rem] items-center gap-x-3 text-xs"
              >
                <span className="flex flex-col leading-tight">
                  <span>
                    <T ns="sqm" k="queues.queue2" values={{ value: queueNumber(q) }} />
                  </span>
                  <span className="text-muted-foreground">
                    {cpu === undefined ? tx('sqm', 'queues.anyCpu') : `CPU ${String(cpu)}`}
                  </span>
                </span>
                <div className="h-2 overflow-hidden rounded-full bg-muted">
                  <div
                    className={cn('h-full rounded-full transition-all duration-slow', fill)}
                    style={{ width: `${String(share(rate))}%` }}
                  />
                </div>
                <span className="flex flex-col text-right leading-tight tabular">
                  <span>{rate === undefined ? '—' : formatBitrate(rate)}</span>
                  <span className="text-muted-foreground">
                    <T ns="sqm" k="queues.wait" values={{ value: delayMs(child?.avg) }} />
                  </span>
                </span>
                {child?.backlog !== undefined && child.backlog > 0 && (
                  <span className="col-span-3 text-xs text-muted-foreground">
                    <T ns="sqm" k="queues.backlog" values={{ value: formatBytes(child.backlog) }} />
                  </span>
                )}
              </div>
            );
          })}
        </div>
      ) : null}
      {tins.length > 1 && (
        <table className="w-full table-fixed text-right text-xs wrap-anywhere tabular">
          <caption className="sr-only">
            <T
              ns="sqm"
              k="queues.bytesAndQueueDelayByPriority"
              values={{ value: d.download ? tx('sqm', 'direction.download') : tx('sqm', 'direction.upload') }}
            />
          </caption>
          <thead className="text-muted-foreground">
            <tr className="border-b [&>th]:pb-1.5 [&>th]:font-normal">
              <th scope="col" className="text-left">
                {tx('sqm', 'queues.priority')}
              </th>
              <th scope="col">{tx('sqm', 'queues.arrived')}</th>
              <th scope="col">{tx('sqm', 'queues.lastAvg')}</th>
              <th scope="col">{tx('sqm', 'queues.lastPeak')}</th>
            </tr>
          </thead>
          <tbody className="divide-y">
            {tins.map((t, i) => (
              <tr key={i} className="[&>*]:py-1.5 [&>td]:pl-2">
                <th scope="row" className="text-left font-medium">
                  {names[i] ?? tx('sqm', 'queues.tin') + String(i)}
                </th>
                <td>{d.queues.every((q) => q.tins?.[i]?.sent_bytes !== undefined) ? formatBytes(t.bytes) : '—'}</td>
                <td>{delayMs(t.avg)}</td>
                <td>
                  {delayMs(t.peak)}
                  {t.queue !== undefined && (
                    <span className="ml-1 text-muted-foreground">
                      <T ns="sqm" k="queues.q" values={{ queue: t.queue }} />
                    </span>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      <dl className="grid grid-cols-3 gap-2 border-t pt-3 text-xs tabular">
        <div>
          <dt className="text-muted-foreground">{tx('sqm', 'now.dropped')}</dt>
          <dd>{formatNumber(stats.drops)}</dd>
        </div>
        <div>
          <dt className="text-muted-foreground">{tx('sqm', 'now.ecnMarked')}</dt>
          <dd>{formatNumber(stats.ecnMarks)}</dd>
        </div>
        <div>
          <dt className="text-muted-foreground">{tx('sqm', 'now.activeFlows')}</dt>
          <dd>{formatNumber(stats.flows)}</dd>
        </div>
      </dl>
    </section>
  );
}

export function QueuesCard({
  live,
  multiQueue,
  spread,
  rssNote,
  advanced,
}: {
  live: SqmLive;
  /** Multi-queue as set, in words */
  multiQueue: string;
  /** the download's queues each have their CPU (RSS, or packet steering): queue 1 then carries little */
  spread: boolean;
  /** why the download's queues don't spread over the CPUs now, when they don't */
  rssNote: string | undefined;
  /** the way to Multi-queue in the advanced sheet; why it can't open now */
  advanced: { why: string | undefined; open: () => void };
}): ReactElement {
  const net = live.net;
  const working = net.cpus.filter((c) => c.network !== undefined && c.network >= 0.05).length;
  const download = live.directions.find((d) => d.download);
  const mqDownload = download?.root.kind === 'cake_mq';
  return (
    <Card className="py-0">
      <details id="sqm-queues" className="group/queues">
        <summary className="flex min-h-14 cursor-pointer list-none flex-wrap items-center gap-x-2 gap-y-1 px-5 py-3 text-sm font-medium [&::-webkit-details-marker]:hidden">
          <ChevronDownIcon
            aria-hidden
            className="size-4 text-muted-foreground transition-transform group-open/queues:rotate-180"
          />
          {tx('sqm', 'queues.title')}
          <span className="ml-auto text-xs font-normal text-muted-foreground">
            {live.directions.length === 0
              ? tx('sqm', 'queues.queueReadingsUnavailable')
              : download === undefined
                ? tx('sqm', 'queues.uploadOnly')
                : mqDownload
                  ? tx('sqm', 'queues.multiQueueDownload')
                  : tx('sqm', 'queues.oneDownloadQueue')}
            {net.cpus.some((c) => c.network !== undefined) && (
              <>
                <T ns="sqm" k="queues.ofCPUsActive" values={{ working, length: net.cpus.length }} />
              </>
            )}
          </span>
        </summary>
        <CardContent className="flex flex-col gap-5 border-t py-5">
          <div className="grid items-start gap-6 xl:grid-cols-2 xl:gap-10">
            {live.directions.map((d) => (
              <DirectionQueues key={d.dev} d={d} />
            ))}
          </div>
          {live.directions.some((d) => d.queues.some((q) => (q.tins?.length ?? 0) > 1)) && (
            <p className="text-xs text-muted-foreground">{tx('sqm', 'queues.arrivedCountsBytesEnteringEachPrioritySince')}</p>
          )}
          <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-2 border-t pt-4 text-sm">
            <span>
              <span className="text-muted-foreground">{tx('sqm', 'queues.multiQueue')}</span> {multiQueue}
            </span>
            {advanced.why === undefined ? (
              <Button variant="outline" size="sm" onClick={advanced.open}>
                {tx('sqm', 'queues.changeInAdvanced')}
              </Button>
            ) : (
              <span className="text-xs text-muted-foreground">{advanced.why}</span>
            )}
          </div>
          {spread && mqDownload && (
            <p className="text-xs text-muted-foreground">{tx('sqm', 'queues.downloadsUseQueues24OnCPUs')}</p>
          )}
          {rssNote !== undefined && mqDownload && (
            <Note tone="warning" icon={<TriangleAlertIcon />}>
              {rssNote}
            </Note>
          )}
          <div className="flex flex-col gap-3 border-t pt-4">
            <p className="text-sm text-muted-foreground">{pathSentence(net)}</p>
            <CpuLanes live={net} />
          </div>
        </CardContent>
      </details>
    </Card>
  );
}
