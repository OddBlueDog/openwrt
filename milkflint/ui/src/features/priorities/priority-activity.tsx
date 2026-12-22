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
  teams_audio: 'Teams audio',
  teams_video: 'Teams video',
  zoom_media: 'Zoom media',
  transfers: 'Automatic Background',
  reset_client: 'Client mark reset',
  ignored_client: 'Ignored device markings',
};

function matchLabel(key: string, rules: PriorityRule[], devices: PriorityDevice[]): string {
  const match = /^rule_(\d+)$/.exec(key);
  if (match === null) return automaticLabels[key] ?? key;
  const index = Number(match[1]);
  const rule = rules[index];
  const title = 'Rule ' + String(index + 1);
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
  const summary = rate === undefined ? 'Waiting for readings' : formatNumber(rate, 1) + ' packets/s';
  return (
    <div id="priority-matches" className="grid min-w-0 grid-cols-1 gap-4 text-sm">
      <div className="flex min-w-0 flex-wrap items-center justify-between gap-2">
        <div>
          <h3 className="font-semibold">Outgoing LAN traffic</h3>
          <p className="text-xs text-muted-foreground tabular">{summary}</p>
        </div>
        <Select value={selected} onValueChange={choose}>
          <SelectTrigger aria-label="Filter matches" className="w-full max-w-sm">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="all">All matches</SelectItem>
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
            <span>Bandwidth · {bps === undefined ? '—' : formatBitrate(bps)}</span>
            {selected !== 'all' && bytes[selected] !== undefined && (
              <span>{formatBytes(bytes[selected])} since rules loaded</span>
            )}
          </div>
          <TimeChart
            lines={[
              {
                label: 'Bandwidth',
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
            label="Outgoing bandwidth by rule"
            className="h-36 w-full"
            empty={bandwidth.length === 0 ? 'Waiting for the next reading' : undefined}
            xLabels={[from, (from + end) / 2, end].map((t) => ({ t, label: clock(t) }))}
          />
        </>
      )}
      <h4 className="text-xs text-muted-foreground">Packets per second</h4>
      <TimeChart
        lines={[{ label: 'Packets/s', color: 'var(--chart-1)', points, area: true }]}
        from={from}
        to={end}
        max={niceCeil(Math.max(2, ...points.map(([, v]) => v)) * 1.05)}
        timeText={clock}
        step={2}
        format={(v) => formatNumber(v, 1)}
        label="Matched packets per second"
        className="h-36 w-full"
        empty={points.length === 0 ? 'Waiting for the next reading' : undefined}
        xLabels={[from, (from + end) / 2, end].map((t) => ({ t, label: clock(t) }))}
      />
      <h4 className="font-medium">Recent matches</h4>
      {recent.length === 0 ? (
        <p className="text-xs text-muted-foreground">No new matches recorded in this view.</p>
      ) : (
        <ol aria-label="Recent matches" className="max-h-48 divide-y overflow-y-auto text-xs">
          {recent.map(({ time, key, count }) => (
            <li className="flex items-baseline gap-3 py-2" key={String(time) + key}>
              <span className="shrink-0 text-muted-foreground tabular">{clock(time)}</span>
              <span className="min-w-0 flex-1 wrap-anywhere">{labels.get(key)}</span>
              <span className="shrink-0 font-medium tabular">
                {formatNumber(count)} {count === 1 ? 'packet' : 'packets'}
              </span>
            </li>
          ))}
        </ol>
      )}
      <p className="text-xs text-muted-foreground">
        Five minutes of saved rule matches. Totals exclude replies and ignored marks. History clears when you leave this page.
      </p>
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
  if (live === undefined) return <p className="text-sm text-muted-foreground">Waiting for the router’s counters.</p>;
  return (
    <div className="grid min-w-0 gap-2 text-sm">
      <h4 className="font-medium">
        Likely transfers ·{' '}
        {live.detector_state === 'unavailable'
          ? 'Unavailable'
          : live.detector_state === 'waiting'
            ? 'Waiting for readings'
            : live.detector_state === 'off'
              ? 'Off'
              : String(live.total) + (live.total === 1 ? ' connection' : ' connections')}
      </h4>
      {live.devices.length > 0 && (
        <p className="text-xs text-muted-foreground">
          {custom && full
            ? 'Remove a rule before adding another exception.'
            : custom
              ? 'Keep Normal overrides all marks for this address. Narrow the new rule before saving.'
              : 'Turn on Custom rules and presets to add an exception.'}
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
                  {d.count} {d.count === 1 ? 'connection' : 'connections'} · {formatBytes(d.bytes)} last sample ·{' '}
                  {backgroundCount(d, saved) !== undefined
                    ? String(d.background) + ' in Background'
                    : 'No Background treatment reported'}
                </p>
                <p className="text-xs text-muted-foreground tabular">
                  {[
                    d.p2p > 0 && String(d.p2p) + ' P2P (' + saved.p2p + ')',
                    d.downloads > 0 &&
                      String(d.downloads) +
                        (d.downloads === 1 ? ' large download' : ' large downloads') +
                        ' (' +
                        saved.downloads +
                        ' for TCP)',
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
                Keep Normal
              </Button>
            </li>
          ))}
        </ul>
      )}
      {live.more > 0 && <p>And {live.more} more devices</p>}
      <h4 className="mt-2 font-medium">Outgoing packets since the last rule load</h4>
      <dl className="grid grid-cols-2 gap-3 text-xs @min-[32rem]:grid-cols-4">
        {(
          [
            ['teams_audio', 'Teams audio'],
            ['teams_video', 'Teams video'],
            ['zoom_media', 'Zoom'],
            ['transfers', 'Automatic Background'],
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
