import { tx } from '@/i18n/core';
import { T } from '@/i18n/react';
import { CircleXIcon, InfoIcon, TriangleAlertIcon } from 'lucide-react';
import type { ReactElement } from 'react';
import { niceCeil } from '@/components/charts/scale';
import { formatNumber } from '@/lib/format';
import { cn } from '@/lib/utils';
import type { RunMember } from './api';
import { grade, type Thresholds } from './checks';
import type { LatencyRow, LatencyTarget } from './latency';

const ms = (v: number | undefined): string => (v === undefined ? '—' : formatNumber(v, v < 10 ? 1 : 0));

const targetName: Record<LatencyTarget, string> = {
  get router(): string {
    return tx('test-bench', 'latency.target.router');
  },
  get internet(): string {
    return tx('test-bench', 'latency.target.internet');
  },
  get peers(): string {
    return tx('test-bench', 'latency.target.peers');
  },
  get ping(): string {
    return tx('test-bench', 'latency.target.ping');
  },
  get wan(): string {
    return tx('test-bench', 'latency.target.wan');
  },
  get far(): string {
    return tx('test-bench', 'latency.target.internet');
  },
};

const tones = {
  pass: 'bg-success',
  warn: 'bg-warning',
  fail: 'bg-destructive',
  info: 'bg-info',
  skip: 'bg-muted-foreground/40',
} as const;
const texts = {
  pass: 'text-success',
  warn: 'text-warning',
  fail: 'text-destructive',
  info: 'text-info',
  skip: 'text-muted-foreground',
} as const;
// what the colour says, in an icon and a word too: nothing for a pass
const marks = {
  warn: {
    icon: TriangleAlertIcon,
    get word(): string {
      return tx('test-bench', 'verdict.status.warn');
    },
  },
  fail: {
    icon: CircleXIcon,
    get word(): string {
      return tx('test-bench', 'verdict.status.fail');
    },
  },
  info: {
    icon: InfoIcon,
    get word(): string {
      return tx('test-bench', 'verdict.status.info');
    },
  },
} as const;

function Row({ r, name, scale, t }: { r: LatencyRow; name: string; scale: number; t: Thresholds }): ReactElement {
  const pos = (v: number | undefined): number => (v === undefined ? 0 : Math.min(100, (v / scale) * 100));
  const status =
    r.added === undefined
      ? 'skip'
      : grade(r.target === 'internet' || r.target === 'wan' || r.target === 'far' ? 'wanAdded' : 'lanAdded', r.added, t);
  const lo = pos(r.loaded.median);
  const hi = pos(r.loaded.p95);
  return (
    <div className="grid grid-cols-[minmax(0,6.5rem)_minmax(0,1fr)_5.25rem] items-center gap-x-3 gap-y-1 py-2 sm:grid-cols-[minmax(0,12rem)_minmax(0,1fr)_6.5rem] sm:gap-x-4">
      <div className="min-w-0">
        <div className="truncate text-sm font-medium">{name}</div>
        <div className="truncate text-xs text-muted-foreground">{targetName[r.target]}</div>
      </div>
      {r.silent ? (
        <span className="col-span-2 text-sm text-muted-foreground">{tx('test-bench', 'latency.silent')}</span>
      ) : (
        <>
          <div className="relative h-2.5 rounded-full bg-muted" aria-hidden="true">
            {r.idle.median !== undefined && (
              <div
                className="absolute inset-y-0 left-0 rounded-full bg-muted-foreground/35"
                style={{ width: `${String(Math.max(pos(r.idle.median), 1))}%` }}
              />
            )}
            {r.loaded.median !== undefined && (
              <div
                className={cn('absolute inset-y-0 rounded-full', tones[status])}
                style={{ left: `${String(lo)}%`, width: `${String(Math.max(hi - lo, 1))}%` }}
              />
            )}
            {r.loaded.p99 !== undefined && (
              <div
                className="absolute -inset-y-1 w-0.5 rounded-full bg-foreground/60"
                style={{ left: `${String(pos(r.loaded.p99))}%` }}
              />
            )}
          </div>
          <div className={cn('flex items-center justify-end gap-1 text-right text-sm font-medium tabular', texts[status])}>
            {status !== 'pass' &&
              status !== 'skip' &&
              (() => {
                const Mark = marks[status].icon;
                return (
                  <>
                    <Mark className="size-3.5 shrink-0" aria-hidden="true" />
                    <span className="sr-only">{marks[status].word}:</span>
                  </>
                );
              })()}
            {r.added === undefined ? '—' : `${r.added >= 0 ? '+' : '−'}${ms(Math.abs(r.added))} ms`}
          </div>
          <div className="col-span-3 text-xs text-muted-foreground tabular sm:col-span-2 sm:col-start-2">
            {tx('test-bench', 'latencyReport.idle')} {ms(r.idle.median)} {tx('test-bench', 'latencyReport.underLoad')}{' '}
            {ms(r.loaded.median)} / {ms(r.loaded.p95)} / {ms(r.loaded.p99)} {tx('test-bench', 'latencyReport.atMost')}{' '}
            {ms(r.loaded.max)} ms
            {r.loaded.jitter !== undefined && tx('test-bench', 'latencyReport.jitterMs', { value: ms(r.loaded.jitter) })}
            {r.loaded.lost > 0 && (
              <span className="text-warning">
                <T ns="test-bench" k="latencyReport.unanswered" values={{ value: formatNumber(r.loaded.lost) }} />
              </span>
            )}
          </div>
        </>
      )}
    </div>
  );
}

/** Each device's latency idle against under load, per target, then the router's own; bars on one scale. */
export function LatencyReport({
  rows,
  members,
  thresholds,
}: {
  rows: readonly LatencyRow[];
  members: readonly RunMember[];
  thresholds: Thresholds;
}): ReactElement | null {
  // a plan with nothing that loads the network: the phase table has its idle figures
  const shown = rows.filter((r) => r.loaded.sent > 0);
  if (shown.length === 0) return null;
  const names = new Map(members.map((m) => [m.id, m.name]));
  const scale = niceCeil(
    Math.max(10, ...shown.flatMap((r) => (r.silent ? [] : [r.loaded.p99 ?? r.loaded.p95 ?? 0, r.idle.p95 ?? 0]))),
  );
  return (
    <section className="flex flex-col gap-3">
      <h3 className="text-sm font-semibold">{tx('test-bench', 'latency.title')}</h3>
      <div className="flex flex-col divide-y">
        {shown.map((r) => (
          <Row
            key={`${r.member ?? 'router'}-${r.target}`}
            r={r}
            name={r.member === null ? tx('test-bench', 'check.theRouter') : (names.get(r.member) ?? r.member)}
            scale={scale}
            t={thresholds}
          />
        ))}
      </div>
      <p className="max-w-prose text-xs text-muted-foreground">
        <T ns="test-bench" k="latencyReport.theGreyBarIsTheIdleMedian" values={{ value: formatNumber(scale) }} />
      </p>
    </section>
  );
}
