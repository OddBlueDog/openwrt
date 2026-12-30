// What milkflint-autorate is doing with one direction of a varying line: the
// speed it's shaped to now, between what, and the delay it sees, each with
// how it went over the last two minutes.
import type { ReactElement } from 'react';
import { Sparkline } from '@/components/charts/sparkline';
import { tx } from '@/i18n/core';
import { formatBitrate } from '@/lib/format';
import { delayMs } from './cake';
import { VARYING_SLOTS, VARYING_STEP, type VaryingReading } from './use-varying';
import { varyingLine, varyingState, varyingTrail } from './varying-status';

/** Added delay fills its graph from here up, so a few milliseconds don't look like a spike. */
const LEAST_DELAY_SCALE_MS = 30;

export function VaryingNow({
  dev,
  download,
  readings,
}: {
  dev: string;
  download: boolean;
  readings: readonly VaryingReading[];
}): ReactElement | null {
  const line = varyingLine(readings.at(-1)?.lines ?? [], dev, download);
  if (line === undefined) return null;
  const rate = download ? line.download : line.upload;
  const trail = varyingTrail(readings, dev, download);
  const graph = {
    slots: VARYING_SLOTS,
    step: VARYING_STEP,
    className: 'h-6 w-full',
    timeOf: (slot: number): number | undefined => {
      const at = readings[slot + readings.length - VARYING_SLOTS]?.at;
      return at === undefined ? undefined : at / 1000;
    },
  };
  return (
    <div className="flex flex-col gap-1 text-xs text-muted-foreground tabular">
      {rate !== null && (
        <>
          <span>
            <strong className="font-medium text-foreground">
              {tx('sqm', 'varying.shapedNow', { value: formatBitrate(rate.shaped * 1000) })}
            </strong>{' '}
            {tx('sqm', 'varying.between', { min: formatBitrate(rate.min * 1000), max: formatBitrate(rate.max * 1000) })}
          </span>
          <Sparkline
            {...graph}
            values={trail.map((t) => t.shaped)}
            max={rate.max}
            color={download ? 'var(--chart-2)' : 'var(--chart-1)'}
            label={tx('sqm', 'varying.trail.speed')}
            format={(kbit) => formatBitrate(kbit * 1000)}
          />
        </>
      )}
      <span>{varyingState(line)}</span>
      {trail.some((t) => t.delay !== undefined) && (
        <Sparkline
          {...graph}
          values={trail.map((t) => t.delay)}
          max={Math.max(LEAST_DELAY_SCALE_MS, ...trail.map((t) => t.delay ?? 0))}
          color="var(--chart-3)"
          label={tx('sqm', 'varying.trail.delay')}
          format={(ms) => delayMs(ms * 1000)}
        />
      )}
    </div>
  );
}
