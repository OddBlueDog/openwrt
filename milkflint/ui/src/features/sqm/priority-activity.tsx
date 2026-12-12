import { ChevronDownIcon } from 'lucide-react';
import { type ReactElement, useMemo, useState } from 'react';
import { niceCeil } from '@/components/charts/scale';
import { clockText } from '@/components/charts/time-axis';
import { TimeChart } from '@/components/charts/time-chart';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select';
import { formatBitrate, formatNumber, formatBytes } from '@/lib/format';
import { ruleSummary } from './priority-match';
import type { PriorityDevice } from './priority-devices';
import { historySeconds, matchActivity, recordMatches, type MatchHistory } from './priority-history';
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

export function MatchActivity({
  at,
  hits,
  bytes,
  rules,
  devices,
  stale,
}: {
  at: number;
  hits: Record<string, number>;
  bytes: Record<string, number> | undefined;
  rules: PriorityRule[];
  devices: PriorityDevice[];
  stale: boolean;
}): ReactElement {
  const [shown, show] = useState(false);
  const [filter, choose] = useState('all');
  const [history, record] = useState<MatchHistory>(() => recordMatches(undefined, at, hits, bytes));
  const current = recordMatches(history, at, hits, bytes);
  if (current !== history) record(current);
  const labels = useMemo(
    () => new Map(Object.keys(hits).map((key) => [key, matchLabel(key, rules, devices)])),
    [hits, rules, devices],
  );
  const selected = labels.has(filter) ? filter : 'all';
  const { end, points, rate, recent, bandwidth, bps } = useMemo(() => matchActivity(current, selected), [current, selected]);
  const from = Math.max(end - historySeconds, Math.min(end - 10, points[0]?.[0] ?? end));
  const summary = stale
    ? 'Updates paused'
    : rate === undefined
      ? 'Waiting for samples'
      : (bps === undefined ? '' : formatBitrate(bps) + ' · ') + formatNumber(rate, 1) + ' packets/s';
  return (
    <details
      className="min-w-0 border-y"
      onToggle={(event) => {
        show(event.currentTarget.open);
      }}
    >
      <summary className="group flex min-h-11 cursor-pointer list-none items-center gap-2 text-sm font-medium hover:text-primary">
        <ChevronDownIcon aria-hidden className="size-4 shrink-0 text-muted-foreground group-open:rotate-180" />
        <span className="min-w-0 truncate">
          Match activity{selected === 'all' ? '' : ' · ' + (labels.get(selected)?.split(' · ')[0] ?? '')}
        </span>
        <span className="ml-auto text-right text-xs font-normal text-muted-foreground tabular">{summary}</span>
      </summary>
      {shown && (
        <div className="grid min-w-0 grid-cols-1 gap-3 pb-4 text-sm">
          <div className="flex min-w-0 flex-wrap items-center justify-between gap-2">
            <h4 className="font-medium">Outgoing LAN traffic</h4>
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
                <span>Bandwidth · {stale || bps === undefined ? '—' : formatBitrate(bps)}</span>
                {selected !== 'all' && <span>{formatBytes(bytes[selected] ?? 0)} since rules loaded</span>}
              </div>
              <TimeChart
                lines={[{ label: 'Bandwidth', color: 'var(--chart-2)', points: bandwidth }]}
                from={from}
                to={end}
                max={niceCeil(Math.max(1, ...bandwidth.map(([, v]) => v)) * 1.05)}
                step={2}
                format={formatBitrate}
                label="Outgoing bandwidth by rule"
                className="h-36 w-full"
                empty={bandwidth.length === 0 ? 'Waiting for the next reading' : undefined}
                xLabels={[from, (from + end) / 2, end].map((t) => ({ t, label: clockText(t, true) }))}
              />
            </>
          )}
          <h4 className="text-xs text-muted-foreground">Packets per second</h4>
          <TimeChart
            lines={[{ label: 'Packets/s', color: 'var(--chart-1)', points, area: true }]}
            from={from}
            to={end}
            max={niceCeil(Math.max(2, ...points.map(([, v]) => v)) * 1.05)}
            step={2}
            format={(v) => formatNumber(v, 1)}
            label="Matched packets per second"
            className="h-36 w-full"
            empty={points.length === 0 ? 'Waiting for the next reading' : undefined}
            xLabels={[from, (from + end) / 2, end].map((t) => ({ t, label: clockText(t, true) }))}
          />
          <h4 className="font-medium">Recent matches</h4>
          {recent.length === 0 ? (
            <p className="text-xs text-muted-foreground">No new matches recorded in this view.</p>
          ) : (
            <ol aria-label="Recent matches" className="max-h-48 divide-y overflow-y-auto text-xs">
              {recent.map(({ time, key, count }) => (
                <li className="flex items-baseline gap-3 py-2" key={String(time) + key}>
                  <span className="shrink-0 text-muted-foreground tabular">{clockText(time, true)}</span>
                  <span className="min-w-0 flex-1 wrap-anywhere">{labels.get(key)}</span>
                  <span className="shrink-0 font-medium tabular">
                    {formatNumber(count)} {count === 1 ? 'packet' : 'packets'}
                  </span>
                </li>
              ))}
            </ol>
          )}
          <p className="text-xs text-muted-foreground">
            Saved rules over the last two minutes. Reply bytes are excluded. Ignored device markings are shown separately to avoid
            counting packets twice. History stays in this tab and clears when you leave the page.
          </p>
        </div>
      )}
    </details>
  );
}
