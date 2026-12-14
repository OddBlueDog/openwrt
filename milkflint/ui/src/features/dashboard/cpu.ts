import type { ChartLine } from '@/components/charts/time-chart';
import { CHART_SERIES } from '@/theme/contract';
import type { Dashboard } from './readings';

export const AVERAGE_COLOR = 'var(--foreground)';

/** The rings, bars and chart share the same key, including in monochrome themes. */
export function coreColor(i: number): string {
  return `var(--chart-${String(CHART_SERIES[i % CHART_SERIES.length])})`;
}

/** Draw the overall reading last so it stays visible where the lines meet. */
export function cpuLines({ history, cores }: Pick<Dashboard, 'history' | 'cores'>): ChartLine[] {
  const average = history.map((s) => [s.t, s.cpu ?? null] as const);
  if (cores.length < 2) return [{ label: 'CPU', color: 'var(--chart-1)', points: average, area: true }];
  return [
    ...cores.map((_, i) => ({
      label: `Core ${String(i + 1)}`,
      color: coreColor(i),
      points: history.map((s) => [s.t, s.cores?.[i] ?? null] as const),
    })),
    { label: 'Average', color: AVERAGE_COLOR, points: average, primary: true },
  ];
}

/** Make small differences legible at idle. A peak sets the scale for the whole two minutes. */
export function cpuScale(lines: readonly ChartLine[]): number {
  let peak = 0;
  for (const line of lines) {
    for (const [, v] of line.points) if (v !== null && v > peak) peak = v;
  }
  return [0.1, 0.2, 0.4, 0.6, 0.8].find((top) => peak <= top) ?? 1;
}
