// A small filled line of recent values, e.g. CPU use over the last minutes:
// TimeChart at a glance (no scale or times), its values right-aligned in
// `slots`. With `format` (and `label`), hovering it shows the value there,
// in a card above it.
import type { ReactElement } from 'react';
import { clockText, sparklineAxis } from './time-axis';
import { TimeChart } from './time-chart';

export function Sparkline({
  values,
  max,
  slots,
  step: explicitStep,
  color = 'var(--chart-1)',
  className,
  label,
  format,
  timeOf,
}: {
  values: readonly (number | undefined)[];
  max: number;
  slots: number;
  /** Seconds between adjacent slots, used to extrapolate leading empty slots cleanly. */
  step?: number | undefined;
  color?: string | undefined;
  className?: string | undefined;
  label?: string | undefined;
  /** A drawn value as shown when hovering. */
  format?: ((value: number) => string) | undefined;
  /** Epoch seconds of a slot, shown when hovering it. */
  timeOf?: ((slot: number) => number | undefined) | undefined;
}): ReactElement {
  const { points, from, to, step } = sparklineAxis(values, slots, timeOf, explicitStep);
  return (
    <TimeChart
      lines={[{ label: label ?? '', color, points, area: true }]}
      from={from}
      to={to}
      max={max}
      step={step}
      format={format ?? String}
      timeText={timeOf === undefined ? () => '' : (t) => clockText(t, step < 60)}
      label={label ?? ''}
      className={className ?? 'h-10 w-full'}
      bare
      hover={format !== undefined}
    />
  );
}
