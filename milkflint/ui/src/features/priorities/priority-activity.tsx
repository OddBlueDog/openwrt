import { modeLabel } from './priority-labels';
import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { type ReactElement, useMemo } from 'react';
import { niceCeil } from '@/components/charts/scale';
import { clockText } from '@/components/charts/time-axis';
import { TimeChart } from './priority-charts';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { formatBitrate, formatNumber, formatBytes } from '@/lib/format';
import { Button } from '@/components/ui/button';
import type { PriorityStatus } from './api';
import type { PriorityForm } from './model';
import { backgroundCount } from './priority-diagnostics';
import { ruleSummary } from './priority-match';
import { deviceFor, type PriorityDevice } from './priority-devices';
import { historySeconds, matchActivity, type MatchHistory } from './priority-history';
import { epochSeconds } from '../sqm/priority-samples';
import type { PriorityRule } from './priority-presets';

const automaticLabels: Record<string, string> = {
  get teams_audio(): string {
    return tx('priorities', 'priorityActivity.teamsAudio');
  },
  get teams_video(): string {
    return tx('priorities', 'priorityActivity.teamsVideo');
  },
  get zoom_media(): string {
    return tx('priorities', 'priorityActivity.zoomMedia');
  },
  get transfers(): string {
    return tx('priorities', 'priorityActivity.automaticBackground');
  },
  get reset_client(): string {
    return tx('priorities', 'priorityActivity.clientMarkReset');
  },
  get ignored_client(): string {
    return tx('priorities', 'priorityActivity.ignoredDeviceMarkings');
  },
};

function matchLabel(key: string, rules: PriorityRule[], devices: PriorityDevice[]): string {
  const match = /^rule_(\d+)$/.exec(key);
  if (match === null) return automaticLabels[key] ?? key;
  const index = Number(match[1]);
  const rule = rules[index];
  const title = tx('priorities', 'priorityRuleRow.ruleNumber', { number: index + 1 });
  if (rule === undefined) return title;
  return [title, rule.name, ruleSummary(rule, devices)].filter(Boolean).join(' · ');
}

const clock = (t: number) => clockText(epochSeconds(t * 1000), true);

export function MatchActivity({
  current,
  rules,
  devices,
  filter,
  choose,
}: {
  current: MatchHistory;
  rules: PriorityRule[];
  devices: PriorityDevice[];
  filter: string;
  choose: (v: string) => void;
}): ReactElement {
  const { hits, bytes } = current;
  const labels = useMemo(
    () => new Map(Object.keys(hits).map((key) => [key, matchLabel(key, rules, devices)])),
    [hits, rules, devices],
  );
  const selected = labels.has(filter) ? filter : 'all';
  const { end, points, rate, recent, bandwidth, bps } = useMemo(() => matchActivity(current, selected), [current, selected]);
  // Missing byte fields must break the bandwidth line even when adjacent
  // packet intervals are closer together than the chart's normal gap.
  const amounts = new Map(bandwidth);
  const from = Math.max(end - historySeconds, Math.min(end - 10, points[0]?.[0] ?? end));
  const summary =
    rate === undefined
      ? tx('priorities', 'priorityActivity.waitingForReadings')
      : tx('priorities', 'priorityWatch.packetRate', { rate: formatNumber(rate, 1) });
  return (
    <div id="priority-matches" className="grid min-w-0 grid-cols-1 gap-4 text-sm">
      <div className="flex min-w-0 flex-wrap items-center justify-between gap-2">
        <div>
          <h3 className="font-semibold">{tx('priorities', 'priorityActivity.outgoingLANTraffic')}</h3>
          <p className="text-xs text-muted-foreground tabular">{summary}</p>
        </div>
        <Select value={selected} onValueChange={choose}>
          <SelectTrigger aria-label={tx('priorities', 'priorityActivity.filterMatches')} className="w-full max-w-sm">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="all">{tx('priorities', 'priorityActivity.allMatches')}</SelectItem>
            {Array.from(labels, ([key, label]) => (
              <SelectItem key={key} value={key}>
                {label}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </div>
      {bytes !== undefined && (
        <>
          <div className="flex flex-wrap justify-between gap-1 text-xs text-muted-foreground tabular">
            <span>
              <T
                ns="priorities"
                k="priorityActivity.bandwidth"
                values={{ value: bps === undefined ? '—' : formatBitrate(bps) }}
              />
            </span>
            {selected !== 'all' && bytes[selected] !== undefined && (
              <span>
                <T ns="priorities" k="priorityActivity.sinceRulesLoaded" values={{ value: formatBytes(bytes[selected]) }} />
              </span>
            )}
          </div>
          <TimeChart
            lines={[
              {
                label: tx('priorities', 'priorityActivity.bandwidth2'),
                color: 'var(--chart-2)',
                points: points.map(([t]) => [t, amounts.get(t) ?? null] as const),
              },
            ]}
            from={from}
            to={end}
            max={niceCeil(Math.max(1, ...bandwidth.map(([, v]) => v)) * 1.05)}
            timeText={clock}
            step={2}
            format={formatBitrate}
            label={tx('priorities', 'priorityActivity.outgoingBandwidthByRule')}
            className="h-36 w-full"
            empty={bandwidth.length === 0 ? tx('priorities', 'priorityActivity.waitingForTheNextReading') : undefined}
            xLabels={[from, (from + end) / 2, end].map((t) => ({ t, label: clock(t) }))}
          />
        </>
      )}
      <h4 className="text-xs text-muted-foreground">{tx('priorities', 'priorityActivity.packetsPerSecond')}</h4>
      <TimeChart
        lines={[{ label: tx('priorities', 'priorityActivity.packetsS'), color: 'var(--chart-1)', points, area: true }]}
        from={from}
        to={end}
        max={niceCeil(Math.max(2, ...points.map(([, v]) => v)) * 1.05)}
        timeText={clock}
        step={2}
        format={(v) => formatNumber(v, 1)}
        label={tx('priorities', 'priorityActivity.matchedPacketsPerSecond')}
        className="h-36 w-full"
        empty={points.length === 0 ? tx('priorities', 'priorityActivity.waitingForTheNextReading') : undefined}
        xLabels={[from, (from + end) / 2, end].map((t) => ({ t, label: clock(t) }))}
      />
      <h4 className="font-medium">{tx('priorities', 'priorityActivity.recentMatches')}</h4>
      {recent.length === 0 ? (
        <p className="text-xs text-muted-foreground">{tx('priorities', 'priorityActivity.noNewMatchesRecordedInThisView')}</p>
      ) : (
        <ol aria-label={tx('priorities', 'priorityActivity.recentMatches')} className="max-h-48 divide-y overflow-y-auto text-xs">
          {recent.map(({ time, key, count }) => (
            <li className="flex items-baseline gap-3 py-2" key={String(time) + key}>
              <span className="shrink-0 text-muted-foreground tabular">{clock(time)}</span>
              <span className="min-w-0 flex-1 wrap-anywhere">{labels.get(key)}</span>
              <span className="shrink-0 font-medium tabular">
                {formatNumber(count)} {tx('priorities', 'priorityActivity.packetWord', { count })}
              </span>
            </li>
          ))}
        </ol>
      )}
      <p className="text-xs text-muted-foreground">{tx('priorities', 'priorityActivity.fiveMinutesOfSavedRuleMatchesTotals')}</p>
    </div>
  );
}

export function TransferActivity({
  live,
  custom,
  full,
  saved,
  devices,
  keep,
}: {
  live: PriorityStatus | undefined;
  custom: boolean;
  full: boolean;
  saved: PriorityForm;
  devices: PriorityDevice[];
  keep: (ip: string) => void;
}): ReactElement {
  if (live === undefined)
    return <p className="text-sm text-muted-foreground">{tx('priorities', 'priorityActivity.waitingForTheRoutersCounters')}</p>;
  return (
    <div className="grid min-w-0 gap-2 text-sm">
      <h4 className="font-medium">
        <T
          ns="priorities"
          k="priorityActivity.likelyTransfers"
          values={{
            value:
              live.detector_state === 'unavailable'
                ? tx('priorities', 'priorityActivity.unavailable')
                : live.detector_state === 'waiting'
                  ? tx('priorities', 'priorityActivity.waitingForReadings')
                  : live.detector_state === 'off'
                    ? tx('priorities', 'priorityActivity.off')
                    : String(live.total) +
                      (live.total === 1
                        ? tx('priorities', 'priorityActivity.connection')
                        : tx('priorities', 'priorityActivity.connections')),
          }}
        />
      </h4>
      {live.devices.length > 0 && (
        <p className="text-xs text-muted-foreground">
          {custom && full
            ? tx('priorities', 'priorityActivity.removeARuleBeforeAddingAnotherException')
            : custom
              ? tx('priorities', 'priorityActivity.keepNormalOverridesAllMarksForThis')
              : tx('priorities', 'priorityActivity.turnOnCustomRulesAndPresetsTo')}
        </p>
      )}
      {live.devices.length > 0 && (
        <ul className="max-h-72 divide-y overflow-y-auto pr-1">
          {live.devices.map((d) => (
            <li key={d.device} className="flex flex-wrap items-center justify-between gap-2 py-3">
              <div className="grid min-w-0 gap-1">
                <p className="font-medium wrap-anywhere">
                  {[deviceFor(devices, d.device)?.name, d.device].filter(Boolean).join(' · ')}
                </p>
                <p className="text-xs tabular">
                  <T
                    ns="priorities"
                    k="priorityActivity.lastSample"
                    values={{
                      count: d.count,
                      value:
                        d.count === 1
                          ? tx('priorities', 'priorityActivity.connection')
                          : tx('priorities', 'priorityActivity.connections'),
                      value2: formatBytes(d.bytes),
                      value3:
                        backgroundCount(d, saved) !== undefined
                          ? String(d.background) + tx('priorities', 'priorityActivity.inBackground')
                          : tx('priorities', 'priorityActivity.noBackgroundTreatmentReported'),
                    }}
                  />
                </p>
                <p className="text-xs text-muted-foreground tabular">
                  {[
                    d.p2p > 0 && String(d.p2p) + ' P2P (' + modeLabel(saved.p2p) + ')',
                    d.downloads > 0 &&
                      String(d.downloads) +
                        (d.downloads === 1
                          ? tx('priorities', 'priorityActivity.largeDownload')
                          : tx('priorities', 'priorityActivity.largeDownloads')) +
                        ' (' +
                        modeLabel(saved.downloads) +
                        tx('priorities', 'priorityActivity.forTCP'),
                  ]
                    .filter(Boolean)
                    .join(' · ')}
                </p>
              </div>
              <Button
                type="button"
                size="sm"
                disabled={!custom || full}
                variant="outline"
                onClick={() => {
                  keep(d.device);
                }}
              >
                {tx('priorities', 'priorityActivity.keepNormal')}
              </Button>
            </li>
          ))}
        </ul>
      )}
      {live.more > 0 && (
        <p>
          <T ns="priorities" k="priorityActivity.andMoreDevices" values={{ more: live.more }} />
        </p>
      )}
      <h4 className="mt-2 font-medium">{tx('priorities', 'priorityActivity.outgoingPacketsSinceTheLastRuleLoad')}</h4>
      <dl className="grid grid-cols-2 gap-3 text-xs @min-[32rem]:grid-cols-4">
        {(
          [
            ['teams_audio', tx('priorities', 'priorityActivity.teamsAudio')],
            ['teams_video', tx('priorities', 'priorityActivity.teamsVideo')],
            ['zoom_media', tx('priorities', 'priorityActivity.zoom')],
            ['transfers', tx('priorities', 'priorityActivity.automaticBackground')],
          ] as const
        ).map(([key, label]) => {
          const count = live.hits[key];
          return (
            <div key={key}>
              <dt className="text-muted-foreground">{label}</dt>
              <dd className="mt-1 text-sm font-medium tabular">
                {live.counters_ok === false || count === undefined ? '—' : formatNumber(count)}
              </dd>
            </div>
          );
        })}
      </dl>
    </div>
  );
}
